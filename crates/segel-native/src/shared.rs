//! Plan and emit native objects from one shared module.

use cranelift_codegen::{
    Context,
    ir::{AbiParam, Function, UserFuncName, types},
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use segel_core::Stream;
use segel_ir::{Instruction, Module as IrModule};
use std::collections::HashSet;

use crate::{
    Backend, BuildOptions, Optimization, Result, ir_lower, lower::ir_type, make_isa, symbol,
};

pub(crate) fn stream_symbol(stream: Stream) -> &'static str {
    match stream {
        Stream::Stdin => "__segel_read",
        Stream::Stdout => "__segel_write",
    }
}

pub(crate) fn declare_streams(
    module: &mut ObjectModule,
    grants: &[Stream],
) -> Result<[Option<cranelift_module::FuncId>; 2]> {
    let mut streams = [None; 2];
    for &stream in grants {
        let mut signature = module.make_signature();
        signature.params.extend([AbiParam::new(types::I64); 2]);
        signature.returns.extend([AbiParam::new(types::I64); 2]);
        streams[stream as usize] =
            Some(module.declare_function(stream_symbol(stream), Linkage::Import, &signature)?);
    }
    Ok(streams)
}

pub(crate) fn declare_allocator(module: &mut ObjectModule) -> Result<[FuncId; 2]> {
    let mut signature = module.make_signature();
    signature.params.push(AbiParam::new(types::I64));
    signature.returns.push(AbiParam::new(types::I64));
    let allocate = module.declare_function("__segel_alloc", Linkage::Import, &signature)?;
    signature.params.push(AbiParam::new(types::I64));
    signature.returns.clear();
    let release = module.declare_function("__segel_release", Linkage::Import, &signature)?;
    Ok([allocate, release])
}

pub(crate) fn direct_imports(ir: &IrModule, included: impl Fn(usize) -> bool) -> HashSet<usize> {
    ir.functions
        .iter()
        .enumerate()
        .filter(|(index, _)| included(*index))
        .flat_map(|(_, function)| &function.blocks)
        .flat_map(|block| &block.instructions)
        .filter_map(|instruction| match instruction {
            Instruction::Call { function, .. } => {
                let callee = function.0 as usize;
                (!included(callee)).then_some(callee)
            }
            _ => None,
        })
        .collect()
}

pub(crate) fn objects(ir: &IrModule, options: &BuildOptions) -> Result<Vec<Vec<u8>>> {
    let mut objects = Vec::new();
    for backend in [Backend::Cranelift, Backend::Llvm] {
        for optimization in [Optimization::None, Optimization::Speed] {
            let included: Vec<_> = ir
                .functions
                .iter()
                .map(|function| {
                    options.backend_for(&function.name) == backend
                        && options.optimization_for(&function.name) == optimization
                })
                .collect();
            let count = included.iter().filter(|&&include| include).count();
            if count == 0 {
                continue;
            }
            objects.push(match backend {
                Backend::Cranelift => cranelift(ir, &included, count, optimization)?,
                Backend::Llvm => {
                    #[cfg(feature = "llvm")]
                    {
                        let selected = (count != included.len()).then(|| {
                            included
                                .iter()
                                .enumerate()
                                .filter_map(|(index, &yes)| yes.then_some(index))
                                .collect()
                        });
                        crate::llvm_backend::emit_verified(ir, selected.as_ref(), optimization)?
                    }
                    #[cfg(not(feature = "llvm"))]
                    return Err("LLVM backend requires the `llvm` feature".into());
                }
            });
        }
    }
    Ok(objects)
}

fn cranelift(
    ir: &IrModule,
    included: &[bool],
    count: usize,
    optimization: Optimization,
) -> Result<Vec<u8>> {
    let mut module = ObjectModule::new(ObjectBuilder::new(
        make_isa(optimization)?,
        b"segel_shared".to_vec(),
        cranelift_module::default_libcall_names(),
    )?);
    let entry = ir.entry.map(|entry| entry.0 as usize);
    let mut trap_signature = module.make_signature();
    trap_signature.params.extend([AbiParam::new(types::I32); 3]);
    let trap = module.declare_function("__segel_trap", Linkage::Import, &trap_signature)?;
    let mut compare_signature = module.make_signature();
    compare_signature
        .params
        .extend([AbiParam::new(types::I64); 3]);
    compare_signature.returns.push(AbiParam::new(types::I32));
    let compare = module.declare_function("memcmp", Linkage::Import, &compare_signature)?;
    let streams = declare_streams(&mut module, &ir.streams)?;
    let allocator = declare_allocator(&mut module)?;
    let imports = if count == included.len() {
        HashSet::new()
    } else {
        direct_imports(ir, |index| included[index])
    };
    let mut ids = vec![None; ir.functions.len()];
    let mut signatures = Vec::with_capacity(count);
    for (index, function) in ir.functions.iter().enumerate() {
        if !included[index] && !imports.contains(&index) {
            continue;
        }
        let mut signature = module.make_signature();
        let indirect_result = ir.indirect_struct(function.result).is_some();
        if indirect_result {
            signature.params.push(AbiParam::new(types::I64));
        }
        for &param in &function.parameters {
            match param {
                segel_core::Parameter::Scalar(segel_core::Type::Enum(_)) => {
                    signature.params.extend([AbiParam::new(types::I64); 2]);
                }
                segel_core::Parameter::Scalar(ty) => {
                    signature.params.push(AbiParam::new(ir_type(ty)))
                }
                segel_core::Parameter::View(_) => {
                    signature.params.extend([AbiParam::new(types::I64); 2])
                }
                segel_core::Parameter::Stream(_) => {}
            }
        }
        if matches!(function.result, segel_core::Type::Enum(_)) {
            signature.returns.extend([AbiParam::new(types::I64); 2]);
        } else if !indirect_result {
            signature
                .returns
                .push(AbiParam::new(ir_type(function.result)));
        }
        let linkage = if !included[index] {
            Linkage::Import
        } else if Some(index) == entry || count != included.len() {
            Linkage::Export
        } else {
            Linkage::Local
        };
        ids[index] = Some(module.declare_function(&symbol(index, entry), linkage, &signature)?);
        if included[index] {
            signatures.push((index, signature));
        }
    }
    let mut builder_context = FunctionBuilderContext::new();
    let mut context = Context::new();
    for (index, signature) in signatures {
        context.func =
            Function::with_name_signature(UserFuncName::user(0, index as u32), signature);
        let builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
        let trap = module.declare_func_in_func(trap, builder.func);
        let compare = module.declare_func_in_func(compare, builder.func);
        ir_lower::lower(
            builder,
            &mut module,
            &ids,
            [trap, compare],
            ir_lower::Runtime { streams, allocator },
            &ir.functions[index],
            ir,
        );
        module.define_function(ids[index].expect("declared definition"), &mut context)?;
        module.clear_context(&mut context);
    }
    Ok(module.finish().emit()?)
}
