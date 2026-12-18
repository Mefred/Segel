//! Plan and emit native objects from one shared module.

use cranelift_codegen::{
    Context,
    ir::{AbiParam, Function, UserFuncName, types},
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use segel_core::Stream;
use segel_ir::{Instruction, IrFunction, Module as IrModule};
use std::collections::{BTreeSet, HashSet};

use crate::{
    Backend, BuildOptions, Optimization, Result, ir_lower, ir_lower::abi_type, make_isa, symbol,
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

fn callees(function: &IrFunction) -> impl Iterator<Item = usize> {
    function
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .filter_map(Instruction::called_function)
        .map(|callee| callee.0 as usize)
}

pub(crate) fn select_llvm_island(
    ir: &IrModule,
    options: &mut BuildOptions,
    name: &str,
) -> Result<()> {
    const MAX_FUNCTIONS: usize = 4;
    const MAX_INSTRUCTIONS: usize = 256;
    const MAX_NEIGHBOR: usize = 96;

    let root = ir
        .functions
        .iter()
        .position(|function| function.name == name)
        .ok_or_else(|| format!("unknown LLVM island root `{name}`"))?;
    if options.function_backend.get(name) == Some(&Backend::Cranelift) {
        return Err(format!("LLVM island root `{name}` explicitly selects Cranelift").into());
    }
    let size = |index: usize| {
        ir.functions[index]
            .blocks
            .iter()
            .map(|block| block.instructions.len())
            .sum::<usize>()
    };
    let mut remaining = MAX_INSTRUCTIONS
        .checked_sub(size(root))
        .ok_or("LLVM island root exceeds the instruction budget")?;

    let mut callers = ir
        .functions
        .iter()
        .enumerate()
        .filter(|&(index, function)| {
            index != root && callees(function).any(|callee| callee == root)
        })
        .map(|(index, _)| index);
    let mut neighbors: BTreeSet<_> = callees(&ir.functions[root]).collect();
    neighbors.remove(&root);
    if let (Some(caller), None) = (callers.next(), callers.next()) {
        neighbors.insert(caller);
    }

    let mut selected = 1;
    options
        .function_backend
        .insert(name.to_owned(), Backend::Llvm);
    for index in neighbors {
        if selected == MAX_FUNCTIONS {
            break;
        }
        let neighbor = &ir.functions[index].name;
        let instructions = size(index);
        if options.function_backend.get(neighbor) != Some(&Backend::Cranelift)
            && options.optimization_for(neighbor) == options.optimization_for(name)
            && instructions <= remaining.min(MAX_NEIGHBOR)
        {
            selected += 1;
            remaining -= instructions;
            options
                .function_backend
                .insert(neighbor.clone(), Backend::Llvm);
        }
    }
    Ok(())
}

#[cfg(feature = "llvm")]
pub(crate) fn direct_imports(ir: &IrModule, included: impl Fn(usize) -> bool) -> HashSet<usize> {
    ir.functions
        .iter()
        .enumerate()
        .filter(|(index, _)| included(*index))
        .flat_map(|(_, function)| callees(function))
        .filter(|&callee| !included(callee))
        .collect()
}

const PROFILES: [(Backend, Optimization); 4] = [
    (Backend::Cranelift, Optimization::None),
    (Backend::Cranelift, Optimization::Speed),
    (Backend::Llvm, Optimization::None),
    (Backend::Llvm, Optimization::Speed),
];

fn reachable_functions(ir: &IrModule) -> Vec<bool> {
    let Some(entry) = ir.entry else {
        return vec![true; ir.functions.len()];
    };
    let entry = entry.0 as usize;
    let mut reachable = vec![false; ir.functions.len()];
    reachable[entry] = true;
    let mut pending = vec![entry];
    while let Some(index) = pending.pop() {
        for callee in callees(&ir.functions[index]) {
            if !std::mem::replace(&mut reachable[callee], true) {
                pending.push(callee);
            }
        }
    }
    reachable
}

#[derive(Default)]
pub(crate) struct Partition {
    count: usize,
    pub imports: HashSet<usize>,
    pub exports: HashSet<usize>,
}

fn plan(ir: &IrModule, options: &BuildOptions) -> (Vec<Option<u8>>, [Partition; PROFILES.len()]) {
    let mut partitions: [_; PROFILES.len()] = std::array::from_fn(|_| Partition::default());
    let groups: Vec<_> = ir
        .functions
        .iter()
        .zip(reachable_functions(ir))
        .map(|(function, reachable)| {
            if !reachable {
                return None;
            }
            let backend = options.backend_for(&function.name);
            let optimization = options.optimization_for(&function.name);
            let index = PROFILES
                .iter()
                .position(|&profile| profile == (backend, optimization))
                .expect("all backend and optimization profiles");
            partitions[index].count += 1;
            Some(index as u8)
        })
        .collect();
    if partitions
        .iter()
        .filter(|partition| partition.count > 0)
        .count()
        > 1
    {
        for (caller, function) in ir.functions.iter().enumerate() {
            let Some(from) = groups[caller] else { continue };
            for callee in callees(function) {
                let to = groups[callee].expect("reachable caller's direct dependency");
                if from != to {
                    partitions[usize::from(from)].imports.insert(callee);
                    partitions[usize::from(to)].exports.insert(callee);
                }
            }
        }
    }
    if let Some(entry) = ir.entry {
        let index = entry.0 as usize;
        let group = groups[index].expect("entry is reachable");
        partitions[usize::from(group)].exports.insert(index);
    }
    (groups, partitions)
}

pub(crate) fn objects(
    ir: &IrModule,
    options: &BuildOptions,
    #[allow(unused_mut, unused_variables)] mut cache: Option<&mut crate::NativeCache>,
) -> Result<Vec<Vec<u8>>> {
    let (groups, partitions) = plan(ir, options);
    let mut objects = Vec::new();
    for (group, (&(backend, optimization), partition)) in
        PROFILES.iter().zip(&partitions).enumerate()
    {
        if partition.count == 0 {
            continue;
        }
        let included = |index: usize| groups[index] == Some(group as u8);
        objects.push(match backend {
            Backend::Cranelift => cranelift(ir, included, partition, optimization)?,
            Backend::Llvm => {
                #[cfg(feature = "llvm")]
                {
                    crate::llvm_backend::emit_partition(
                        ir,
                        included,
                        partition,
                        optimization,
                        cache.as_mut().map(|cache| &mut cache.llvm),
                    )?
                }
                #[cfg(not(feature = "llvm"))]
                return Err("LLVM backend requires the `llvm` feature".into());
            }
        });
    }
    Ok(objects)
}

fn cranelift(
    ir: &IrModule,
    included: impl Fn(usize) -> bool,
    partition: &Partition,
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
    let application = if ir.capabilities.is_empty() {
        None
    } else {
        let mut signature = module.make_signature();
        signature.params.push(AbiParam::new(types::I32));
        signature.params.extend([AbiParam::new(types::I64); 3]);
        signature.returns.push(AbiParam::new(types::I64));
        Some(module.declare_function("__segel_application", Linkage::Import, &signature)?)
    };
    let mut ids = vec![None; ir.functions.len()];
    let mut signatures = Vec::with_capacity(partition.count);
    for (index, function) in ir.functions.iter().enumerate() {
        let define = included(index);
        if !define && !partition.imports.contains(&index) {
            continue;
        }
        let mut signature = module.make_signature();
        let indirect_result = ir.indirect_layout(function.result).is_some();
        if indirect_result {
            signature.params.push(AbiParam::new(types::I64));
        }
        for &param in &function.parameters {
            match param {
                segel_core::Parameter::Scalar(ty) if ir.is_inline_enum(ty) => {
                    signature.params.extend([AbiParam::new(types::I64); 2]);
                }
                segel_core::Parameter::Scalar(ty) if ir.indirect_layout(ty).is_some() => {
                    signature.params.push(AbiParam::new(types::I64));
                }
                segel_core::Parameter::Scalar(ty) => {
                    signature.params.push(AbiParam::new(abi_type(ty)))
                }
                segel_core::Parameter::View(_) => {
                    signature.params.extend([AbiParam::new(types::I64); 2])
                }
                segel_core::Parameter::Stream(_) => {}
            }
        }
        if ir.is_inline_enum(function.result) {
            signature.returns.extend([AbiParam::new(types::I64); 2]);
        } else if !indirect_result {
            signature
                .returns
                .push(AbiParam::new(abi_type(function.result)));
        }
        let linkage = if !define {
            Linkage::Import
        } else if partition.exports.contains(&index) {
            Linkage::Export
        } else {
            Linkage::Local
        };
        ids[index] = Some(module.declare_function(&symbol(index, entry), linkage, &signature)?);
        if define {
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
            ir_lower::Runtime {
                streams,
                allocator,
                application,
            },
            &ir.functions[index],
            ir,
        );
        module.define_function(ids[index].expect("declared definition"), &mut context)?;
        module.clear_context(&mut context);
    }
    Ok(module.finish().emit()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn island_respects_direct_edges_and_explicit_profiles() {
        let checked = segel_frontend::check(
            r#"
                fn leaf(x: i32) -> i32 = x + 1;
                fn helper(x: i32) -> i32 = leaf(x) + 2;
                fn cold(x: i32) -> i32 = x + 3;
                fn debug(x: i32) -> i32 = x + 4;
                fn kernel(x: i32) -> i32 = helper(x) + cold(x) + debug(x);
                fn wrapper(x: i32) -> i32 = kernel(x);
                pub fn main() -> i32 = wrapper(1);
            "#,
        )
        .unwrap();
        let ir = crate::lower_to_ir(&checked).unwrap();
        let mut options = BuildOptions::default();
        options
            .function_backend
            .insert("cold".into(), Backend::Cranelift);
        options
            .function_optimization
            .insert("debug".into(), Optimization::None);
        select_llvm_island(&ir, &mut options, "kernel").unwrap();
        assert_eq!(
            options.function_backend,
            [
                ("cold".into(), Backend::Cranelift),
                ("helper".into(), Backend::Llvm),
                ("kernel".into(), Backend::Llvm),
                ("wrapper".into(), Backend::Llvm),
            ]
            .into_iter()
            .collect()
        );
        assert!(select_llvm_island(&ir, &mut options, "cold").is_err());
        assert!(select_llvm_island(&ir, &mut options, "unknown").is_err());

        let mut options = BuildOptions::default();
        select_llvm_island(&ir, &mut options, "leaf").unwrap();
        assert_eq!(options.function_backend.len(), 2);
        assert_eq!(options.backend_for("helper"), Backend::Llvm);
        assert_eq!(options.backend_for("kernel"), Backend::Cranelift);
    }

    #[test]
    fn partitions_include_only_direct_cross_object_symbols_and_entry() {
        let checked = segel_frontend::check(
            r#"
                fn leaf(x: i32) -> i32 = x + 1;
                fn private_helper(x: i32) -> i32 = leaf(x) * 3;
                fn kernel(x: i32) -> i32 = private_helper(x);
                pub fn unused() -> i32 = unused_cycle();
                pub fn main() -> i32 = kernel(13);
                fn unused_cycle() -> i32 = unused() + leaf(15);
            "#,
        )
        .unwrap();
        let ir = crate::lower_to_ir(&checked).unwrap();
        let mut options = BuildOptions::default();
        for selected in ["kernel", "private_helper"] {
            options
                .function_backend
                .insert(selected.into(), Backend::Llvm);
        }
        options
            .function_optimization
            .insert("leaf".into(), Optimization::None);
        let (groups, plans) = plan(&ir, &options);
        let partition = |function: usize| &plans[usize::from(groups[function].unwrap())];
        assert_eq!(groups[3], None);
        assert_eq!(groups[5], None);
        assert_eq!(partition(0).exports, HashSet::from([0]));
        assert!(partition(0).imports.is_empty());
        assert_eq!(partition(1).exports, HashSet::from([2]));
        assert_eq!(partition(1).imports, HashSet::from([0]));
        assert_eq!(partition(4).exports, HashSet::from([4]));
        assert_eq!(partition(4).imports, HashSet::from([2]));
    }
}
