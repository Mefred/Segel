//! x86-64 Linux native lowering for checked Segel modules.

mod application;
mod float;
pub mod interpreter;
mod ir_lower;
#[cfg(feature = "llvm")]
pub mod llvm_backend;
mod lower;
mod shared;

use std::{error::Error, fs, path::Path, process::Command};

use cranelift_codegen::{
    Context,
    ir::{AbiParam, Function, UserFuncName, types},
    isa,
    settings::{self, Configurable},
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use segel_core::{Parameter, Stream, Type};
use segel_frontend::Module as CheckedModule;

use lower::{Imports, Lower, ir_type};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Optimization {
    None,
    #[default]
    Speed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Backend {
    #[default]
    Cranelift,
    Llvm,
}

#[derive(Clone, Debug, Default)]
pub struct BuildOptions {
    pub optimization: Optimization,
    pub backend: Backend,
    /// Per-function optimization overrides (function name -> opt level).
    /// Selection hook for optimization islands / selective hybrid compilation.
    pub function_optimization: std::collections::BTreeMap<String, Optimization>,
    /// Per-function backend overrides (function name -> backend).
    /// Selection hook for selective hybrid compilation: Cranelift (default) or
    /// LLVM for individual functions.
    pub function_backend: std::collections::BTreeMap<String, Backend>,
    /// Opt in to bounded LLVM selection around this direct-call root.
    pub llvm_island: Option<String>,
    /// Use IR-based lowering for Cranelift (shared IR pipeline) instead of
    /// direct Checked-Core lowering. Enables the unified IR architecture.
    pub use_ir_lowering: bool,
}

impl BuildOptions {
    pub fn new(optimization: Optimization) -> Self {
        Self {
            optimization,
            backend: Backend::Cranelift,
            function_optimization: std::collections::BTreeMap::new(),
            function_backend: std::collections::BTreeMap::new(),
            llvm_island: None,
            use_ir_lowering: false,
        }
    }

    pub fn optimization_for(&self, function_name: &str) -> Optimization {
        self.function_optimization
            .get(function_name)
            .copied()
            .unwrap_or(self.optimization)
    }

    pub fn backend_for(&self, function_name: &str) -> Backend {
        self.function_backend
            .get(function_name)
            .copied()
            .unwrap_or(self.backend)
    }
}

/// Lower and verify a checked module for shared-IR consumers.
pub fn lower_to_ir(checked: &CheckedModule) -> Result<segel_ir::Module> {
    let module = segel_ir::lower::lower_module(checked)?;
    module.verify()?;
    Ok(module)
}

fn symbol(index: usize, entry: Option<usize>) -> String {
    if entry == Some(index) {
        "segel_entry".into()
    } else {
        format!("segel_fn_{index}")
    }
}

fn make_isa(opt: Optimization) -> Result<std::sync::Arc<dyn cranelift_codegen::isa::TargetIsa>> {
    let target: target_lexicon::Triple = "x86_64-unknown-linux-gnu"
        .parse()
        .map_err(|error| format!("invalid native target: {error}"))?;
    let mut settings = settings::builder();
    settings.set(
        "opt_level",
        match opt {
            Optimization::None => "none",
            Optimization::Speed => "speed",
        },
    )?;
    settings.set("enable_verifier", "true")?;
    Ok(isa::lookup(target)?.finish(settings::Flags::new(settings))?)
}

pub fn object(checked: &CheckedModule, optimization: Optimization) -> Result<Vec<u8>> {
    object_with_options(checked, BuildOptions::new(optimization))
}

pub fn object_with_options(checked: &CheckedModule, options: BuildOptions) -> Result<Vec<u8>> {
    let mut objects = objects_with_options(checked, options)?;
    if objects.len() == 1 {
        Ok(objects.pop().unwrap())
    } else {
        Err("multiple objects require linking via executable_with_options".into())
    }
}

pub fn objects_with_options(
    checked: &CheckedModule,
    options: BuildOptions,
) -> Result<Vec<Vec<u8>>> {
    build_objects(checked, options, None)
}

/// Process-local reuse of LLVM partition objects. Linking runs for each build.
#[derive(Default)]
pub struct NativeCache {
    #[cfg(feature = "llvm")]
    llvm: llvm_backend::ObjectCache,
}

impl NativeCache {
    /// Compile and link with the current cache. Returns the LLVM partition hits.
    pub fn executable(
        &mut self,
        checked: &CheckedModule,
        options: BuildOptions,
        output: &Path,
    ) -> Result<usize> {
        #[cfg(feature = "llvm")]
        let previous = self.llvm.hits();
        link_executable(checked, options, output, Some(self))?;
        #[cfg(feature = "llvm")]
        return Ok(self.llvm.hits().wrapping_sub(previous));
        #[cfg(not(feature = "llvm"))]
        Ok(0)
    }
}

fn build_objects(
    checked: &CheckedModule,
    mut options: BuildOptions,
    cache: Option<&mut NativeCache>,
) -> Result<Vec<Vec<u8>>> {
    let entry = checked
        .entry()
        .ok_or("native build requires a root `main` entry")?;
    let program = checked.program();
    for name in options
        .function_backend
        .keys()
        .chain(options.function_optimization.keys())
    {
        if !program
            .functions
            .iter()
            .any(|function| function.name == *name)
        {
            return Err(format!("unknown function override `{name}`").into());
        }
    }
    if checked.symbols().iter().any(|s| s.requires_shared_ir)
        || !checked.capabilities().is_empty()
        || !checked.wide_enums().is_empty()
        || program.functions.iter().any(|function| {
            program.needs_drop(function.result)
                || function.locals.iter().any(|&ty| program.needs_drop(ty))
        })
        || (!program.enums.is_empty()
            && (program.structs.iter().any(|ty| {
                ty.fields
                    .iter()
                    .any(|field| matches!(field.ty, Type::Enum(_)))
            }) || program.functions.iter().any(|function| {
                function
                    .arrays
                    .iter()
                    .any(|array| matches!(array.element, Type::Enum(_)))
                    || function.parameters.iter().any(|parameter| {
                        matches!(parameter,
                Parameter::View(view) if matches!(view.element, Type::Enum(_)))
                    })
            })))
        || options.use_ir_lowering
        || options.llvm_island.is_some()
        || options.backend == Backend::Llvm
        || options
            .function_backend
            .values()
            .any(|&backend| backend == Backend::Llvm)
    {
        if !cfg!(feature = "llvm")
            && (options.llvm_island.is_some()
                || program
                    .functions
                    .iter()
                    .any(|func| options.backend_for(&func.name) == Backend::Llvm))
        {
            return Err("LLVM backend requires the `llvm` feature".into());
        }
        let mut ir = lower_to_ir(checked)?;
        if let Some(root) = options.llvm_island.take() {
            shared::select_llvm_island(&ir, &mut options, &root)?;
        }
        segel_ir::optimize::functions(&mut ir, |name| {
            options.optimization_for(name) == Optimization::Speed
        });
        return shared::objects(&ir, &options, cache);
    }
    legacy_objects(checked, options, entry)
}

fn legacy_objects(
    checked: &CheckedModule,
    options: BuildOptions,
    entry: usize,
) -> Result<Vec<Vec<u8>>> {
    let program = checked.program();
    let layouts = lower::Layouts::new(program);
    for definition in &program.enums {
        for variant in &definition.variants {
            if let Some(segel_core::Type::Struct(id)) = variant.payload
                && !layouts.packed(id)
            {
                return Err(format!("native enum payload for `{}::{}` requires a struct that fits in one packed register", definition.name, variant.name).into());
            }
        }
    }

    let default_opt = options.optimization;
    let alt_opt = if default_opt == Optimization::Speed {
        Optimization::None
    } else {
        Optimization::Speed
    };
    let mut is_alt_fn = vec![false; program.functions.len()];
    let mut has_alt = false;
    for (i, function) in program.functions.iter().enumerate() {
        let alt = options.optimization_for(&function.name) != default_opt;
        is_alt_fn[i] = alt;
        has_alt |= alt;
    }
    let mut module = ObjectModule::new(ObjectBuilder::new(
        make_isa(default_opt)?,
        b"segel".to_vec(),
        cranelift_module::default_libcall_names(),
    )?);
    let mut alt_module = if has_alt {
        Some(ObjectModule::new(ObjectBuilder::new(
            make_isa(alt_opt)?,
            b"segel_opt_island".to_vec(),
            cranelift_module::default_libcall_names(),
        )?))
    } else {
        None
    };

    #[derive(Clone, Copy)]
    struct ModImports {
        trap: cranelift_module::FuncId,
        allocate: cranelift_module::FuncId,
        release: cranelift_module::FuncId,
        streams: [Option<cranelift_module::FuncId>; 2],
    }
    fn declare_imports(module: &mut ObjectModule, checked: &CheckedModule) -> Result<ModImports> {
        let mut trap_signature = module.make_signature();
        trap_signature.params.extend([AbiParam::new(types::I32); 3]);
        let trap = module.declare_function("__segel_trap", Linkage::Import, &trap_signature)?;
        let [allocate, release] = shared::declare_allocator(module)?;
        let streams = shared::declare_streams(module, checked.streams())?;
        Ok(ModImports {
            trap,
            allocate,
            release,
            streams,
        })
    }

    let imports = declare_imports(&mut module, checked)?;
    let alt_imports = if let Some(m) = alt_module.as_mut() {
        Some(declare_imports(m, checked)?)
    } else {
        None
    };

    let mut signatures = Vec::with_capacity(program.functions.len());
    let mut ids = Vec::with_capacity(program.functions.len());
    let mut alt_ids: Vec<cranelift_module::FuncId> = Vec::with_capacity(program.functions.len());
    for (index, function) in program.functions.iter().enumerate() {
        let mut sig = module.make_signature();
        if matches!(function.result, segel_core::Type::Struct(_)) {
            let struct_id = match function.result {
                segel_core::Type::Struct(id) => id,
                _ => unreachable!("non-struct result matched as struct"),
            };
            if layouts.packed(struct_id) {
                sig.returns.push(AbiParam::new(types::I64));
            } else {
                sig.params.push(AbiParam::new(types::I64));
            }
        }
        for parameter in &function.parameters {
            match *parameter {
                segel_core::Parameter::Scalar(segel_core::Type::Enum(_)) => {
                    sig.params.extend([AbiParam::new(types::I64); 2])
                }
                segel_core::Parameter::Scalar(ty) => sig.params.push(AbiParam::new(ir_type(ty))),
                segel_core::Parameter::View(_) => sig.params.extend([AbiParam::new(types::I64); 2]),
                segel_core::Parameter::Stream(_) => {}
            }
        }
        if matches!(function.result, segel_core::Type::Enum(_)) {
            sig.returns.extend([AbiParam::new(types::I64); 2]);
        } else if !matches!(function.result, segel_core::Type::Struct(_)) {
            sig.returns.push(AbiParam::new(ir_type(function.result)));
        }
        let name = symbol(index, Some(entry));
        let exported = if index == entry || has_alt {
            Linkage::Export
        } else {
            Linkage::Local
        };
        let alt = is_alt_fn[index];
        if alt {
            // Default module imports the overridden function.
            ids.push(module.declare_function(&name, Linkage::Import, &sig)?);
            let m = alt_module.as_mut().expect("alt module exists");
            alt_ids.push(m.declare_function(&name, exported, &sig)?);
        } else {
            ids.push(module.declare_function(&name, exported, &sig)?);
            if let Some(m) = alt_module.as_mut() {
                alt_ids.push(m.declare_function(&name, Linkage::Import, &sig)?);
            } else {
                alt_ids.push(ids[index]);
            }
        }
        signatures.push(sig);
    }

    let mut builder_context = FunctionBuilderContext::new();
    let mut context = Context::new();

    for (index, function) in program.functions.iter().enumerate() {
        let alt = is_alt_fn[index];
        let target_module: &mut ObjectModule = if alt {
            alt_module.as_mut().expect("alt module")
        } else {
            &mut module
        };
        let target_ids: &[cranelift_module::FuncId] = if alt { &alt_ids } else { &ids };
        let target_imports: &ModImports = if alt {
            alt_imports.as_ref().expect("alt imports")
        } else {
            &imports
        };
        let target_id = if alt { alt_ids[index] } else { ids[index] };
        let signature = signatures[index].clone();
        context.func =
            Function::with_name_signature(UserFuncName::user(0, index as u32), signature);
        let builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
        let trap = target_module.declare_func_in_func(target_imports.trap, builder.func);
        Lower::function(
            builder,
            target_module,
            &layouts,
            target_ids,
            Imports {
                trap,
                allocate: target_imports.allocate,
                release: target_imports.release,
                streams: target_imports.streams,
            },
            function,
            options.optimization_for(&function.name),
        );
        target_module.define_function(target_id, &mut context)?;
        target_module.clear_context(&mut context);
    }

    let mut objects = Vec::new();
    objects.push(module.finish().emit()?);
    if has_alt {
        objects.push(alt_module.expect("alt module").finish().emit()?);
    }
    Ok(objects)
}
pub fn executable(
    checked: &CheckedModule,
    optimization: Optimization,
    output: &Path,
) -> Result<()> {
    executable_with_options(checked, BuildOptions::new(optimization), output)
}

pub fn executable_with_options(
    checked: &CheckedModule,
    options: BuildOptions,
    output: &Path,
) -> Result<()> {
    link_executable(checked, options, output, None)
}

fn link_executable(
    checked: &CheckedModule,
    options: BuildOptions,
    output: &Path,
    cache: Option<&mut NativeCache>,
) -> Result<()> {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return Err("native executable linking requires an x86-64 Linux host".into());
    }
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staging = tempfile::Builder::new()
        .prefix(".segel-link-")
        .tempdir_in(parent)?;
    let startup = staging.path().join("startup.S");
    let executable = staging.path().join("program");
    let objects = build_objects(checked, options, cache)?;
    let mut object_paths = Vec::new();
    for (i, bytes) in objects.iter().enumerate() {
        let object_path = staging.path().join(format!("program{i}.o"));
        fs::write(&object_path, bytes)?;
        object_paths.push(object_path);
    }
    fs::write(startup.as_path(), include_bytes!("startup.S"))?;
    let mut link = Command::new("cc");
    if checked.capabilities().is_empty() {
        link.args(["-nostdlib", "-static"]);
    } else {
        link.args(["-no-pie", "-DSEGEL_APPLICATION"]);
    }
    if let Some(heap_budget) = checked.program().heap_budget {
        link.arg(format!("-DSEGEL_HEAP_BUDGET={heap_budget}"));
    }
    link.args(["-Wl,--build-id=none", "-o"]).arg(&executable);
    for object_path in &object_paths {
        link.arg(object_path);
    }
    link.arg(&startup);
    if !checked.streams().is_empty() {
        let stdio = staging.path().join("stdio.S");
        fs::write(&stdio, include_bytes!("stdio.S"))?;
        link.arg(&stdio);
        if checked.streams().contains(&Stream::Stdin) {
            link.arg("-DSEGEL_STDIN");
        }
        if checked.streams().contains(&Stream::Stdout) {
            link.arg("-DSEGEL_STDOUT");
        }
    }
    if !checked.capabilities().is_empty() {
        application::link(&mut link, staging.path(), checked.capabilities())?;
    }
    let result = link.output()?;
    if !result.status.success() {
        return Err(format!(
            "linker exited with {}: {}",
            result.status,
            String::from_utf8_lossy(&result.stderr).trim()
        )
        .into());
    }
    fs::rename(executable, output)?;
    Ok(())
}
