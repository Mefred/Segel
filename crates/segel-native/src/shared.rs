//! Plan and emit native objects from one shared module.

use cranelift_codegen::{
    Context,
    ir::{AbiParam, Function, UserFuncName, types},
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use segel_ir::Module as IrModule;

use crate::{
    Backend, BuildOptions, Optimization, Result, ir_lower, lower::ir_type, make_isa, symbol,
};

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
    let mut ids = Vec::with_capacity(ir.functions.len());
    let mut signatures = Vec::with_capacity(ir.functions.len());
    for (index, function) in ir.functions.iter().enumerate() {
        let mut signature = module.make_signature();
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
                segel_core::Parameter::Stream(_) => unreachable!("verified signature"),
            }
        }
        if matches!(function.result, segel_core::Type::Enum(_)) {
            signature.returns.extend([AbiParam::new(types::I64); 2]);
        } else {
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
        ids.push(module.declare_function(&symbol(index, entry), linkage, &signature)?);
        signatures.push(signature);
    }
    let mut builder_context = FunctionBuilderContext::new();
    let mut context = Context::new();
    for (index, (function, signature)) in ir.functions.iter().zip(signatures).enumerate() {
        if !included[index] {
            continue;
        }
        context.func =
            Function::with_name_signature(UserFuncName::user(0, index as u32), signature);
        let builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
        let trap = module.declare_func_in_func(trap, builder.func);
        let compare = module.declare_func_in_func(compare, builder.func);
        ir_lower::lower(builder, &mut module, &ids, [trap, compare], function, ir);
        module.define_function(ids[index], &mut context)?;
        module.clear_context(&mut context);
    }
    Ok(module.finish().emit()?)
}
