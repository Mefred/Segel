//! x86-64 Linux native lowering for checked Segel modules.

pub mod interpreter;
mod ir_lower;
#[cfg(feature = "llvm")]
pub mod llvm_backend;
mod lower;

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
use segel_core::Stream;
use segel_frontend::Module as CheckedModule;

use lower::{Imports, Lower, ir_type};

/// Determine if a struct can be returned in registers instead of via a hidden pointer.
/// Returns the register type if the struct is small enough and all fields are scalar.
fn struct_register_return_type(
    program: &segel_core::Program,
    struct_id: u32,
) -> Option<types::Type> {
    let structure = &program.structs[struct_id as usize];
    let mut packed_end = 0u32;
    for field in &structure.fields {
        match field.ty {
            segel_core::Type::Struct(_) | segel_core::Type::Enum(_) => return None,
            ty if ty.width().is_some() || matches!(ty, segel_core::Type::Bool) => {
                let size = (ty.width().unwrap_or(8) / 8).max(1);
                if field.offset != packed_end {
                    return None;
                }
                packed_end += size;
            }
            _ => return None,
        }
    }
    if packed_end <= structure.size
        && structure.size <= 8
        && matches!(structure.size, 1 | 2 | 4 | 8)
    {
        Some(types::I64)
    } else {
        None
    }
}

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
    /// Reserved for selective/hybrid compilation. Not implemented yet.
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

/// Lower a checked module into Segel IR using the shared lowering pipeline.
///
/// This is the single entry point for converting `CheckedModule` into the
/// backend-independent `segel_ir::Module`. All backends (Cranelift, LLVM,
/// interpreter) consume the same IR.
pub fn lower_to_ir(checked: &CheckedModule) -> Result<segel_ir::Module> {
    segel_ir::lower::lower_module(checked).map_err(|e| e.to_string().into())
}

pub fn object(checked: &CheckedModule, optimization: Optimization) -> Result<Vec<u8>> {
    object_with_options(checked, BuildOptions::new(optimization))
}

pub fn object_with_options(checked: &CheckedModule, options: BuildOptions) -> Result<Vec<u8>> {
    let objects = objects_with_options(checked, options)?;
    match objects.as_slice() {
        [one] => Ok(one.clone()),
        _ => Err(
            "multiple object modules require linking via executable_with_options (optimization islands)".into(),
        ),
    }
}

/// Lower every function into one object module per Cranelift opt level.
///
/// When `function_optimization` contains overrides, the default-opt functions go
/// into the `segel` module and the overridden functions go into a second
/// `segel_opt_island` module. Cross-module calls use `Export`/`Import` linkage so
/// the linker resolves them, keeping ABI/layout/trap/runtime identical across
/// both modules (Cranelift-only; LLVM reserved). No LLVM is touched.
pub fn objects_with_options(
    checked: &CheckedModule,
    options: BuildOptions,
) -> Result<Vec<Vec<u8>>> {
    let entry = checked
        .entry()
        .ok_or("native build requires a root `main` entry")?;
    let program = checked.program();
    let target: target_lexicon::Triple = "x86_64-unknown-linux-gnu"
        .parse()
        .map_err(|err| format!("invalid native target: {err}"))?;
    if options.backend == Backend::Llvm {
        #[cfg(feature = "llvm")]
        {
            let bytes = llvm_backend::emit_object(checked)?;
            return Ok(vec![bytes]);
        }
        #[cfg(not(feature = "llvm"))]
        {
            return Err(
                "LLVM backend requires the `llvm` feature; Cranelift is the default/fast path"
                    .into(),
            );
        }
    }
    if options.backend != Backend::Cranelift {
        return Err(
            "LLVM backend is not implemented yet; Cranelift is the default/fast path (selection is reserved for hybrid compilation)".into(),
        );
    }

    let make_isa =
        |opt: Optimization| -> Result<std::sync::Arc<dyn cranelift_codegen::isa::TargetIsa>> {
            let mut settings = settings::builder();
            settings.set(
                "opt_level",
                match opt {
                    Optimization::None => "none",
                    Optimization::Speed => "speed",
                },
            )?;
            settings.set("enable_verifier", "true")?;
            Ok(isa::lookup(target.clone())?.finish(settings::Flags::new(settings))?)
        };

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
    // Hybrid backend: functions selected for LLVM via function_backend.
    let mut is_llvm_fn = vec![false; program.functions.len()];
    let mut has_llvm = false;
    for (i, function) in program.functions.iter().enumerate() {
        let llvm = options.backend_for(&function.name) == Backend::Llvm;
        is_llvm_fn[i] = llvm;
        has_llvm |= llvm;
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
        malloc: cranelift_module::FuncId,
        free: cranelift_module::FuncId,
        streams: [Option<cranelift_module::FuncId>; 2],
    }
    fn declare_imports(module: &mut ObjectModule, checked: &CheckedModule) -> Result<ModImports> {
        let mut trap_signature = module.make_signature();
        trap_signature.params.extend([AbiParam::new(types::I32); 3]);
        let trap = module.declare_function("__segel_trap", Linkage::Import, &trap_signature)?;
        let mut malloc_signature = module.make_signature();
        malloc_signature.params.push(AbiParam::new(types::I64));
        malloc_signature.returns.push(AbiParam::new(types::I64));
        let malloc = module.declare_function("malloc", Linkage::Import, &malloc_signature)?;
        let mut free_signature = module.make_signature();
        free_signature.params.push(AbiParam::new(types::I64));
        let free = module.declare_function("free", Linkage::Import, &free_signature)?;
        let mut streams = [None; 2];
        for (stream, symbol) in [
            (Stream::Stdin, "__segel_read"),
            (Stream::Stdout, "__segel_write"),
        ] {
            if checked.streams().contains(&stream) {
                let mut signature = module.make_signature();
                signature.params.extend([AbiParam::new(types::I64); 2]);
                signature.returns.extend([AbiParam::new(types::I64); 2]);
                streams[stream as usize] =
                    Some(module.declare_function(symbol, Linkage::Import, &signature)?);
            }
        }
        Ok(ModImports {
            trap,
            malloc,
            free,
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
            if let Some(return_ty) = struct_register_return_type(program, struct_id) {
                sig.returns.push(AbiParam::new(return_ty));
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
        let (name, exported) = if is_llvm_fn[index] {
            if index == entry {
                // Entry function on LLVM: Cranelift does not declare it at all;
                // the LLVM module defines segel_entry as the entry point.
                continue;
            }
            // LLVM-selected function: import in Cranelift module (body defined in LLVM module).
            (format!("segel_fn_{index}"), Linkage::Import)
        } else if index == entry {
            ("segel_entry".to_owned(), Linkage::Export)
        } else {
            // Export when islands or LLVM hybrid are used so cross-object calls resolve.
            (
                format!("segel_fn_{index}"),
                if has_alt || has_llvm {
                    Linkage::Export
                } else {
                    Linkage::Local
                },
            )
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

    // IR-based lowering: lower the whole module to Segel IR once, then compile
    // each function from IR to Cranelift.
    let ir_module = if options.use_ir_lowering {
        Some(segel_ir::lower::lower_module(checked).map_err(|e| e.to_string())?)
    } else {
        None
    };

    for (index, function) in program.functions.iter().enumerate() {
        if is_llvm_fn[index] {
            // LLVM-selected function: body defined in LLVM module, skip Cranelift lowering.
            continue;
        }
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
        if options.use_ir_lowering {
            let ir_module = ir_module.as_ref().expect("IR module");
            let ir_func = &ir_module.functions[index];
            let ir_lower = ir_lower::IrLower::new(
                builder,
                target_module,
                target_ids,
                target_imports.trap, // FuncId, converted to FuncRef inside new()
                target_imports.malloc,
                target_imports.free,
                target_imports.streams,
                &ir_module.struct_layouts,
                options.optimization_for(&function.name) == Optimization::Speed,
            );
            ir_lower.lower_function(ir_func)?;
        } else {
            Lower::function(
                builder,
                target_module,
                program,
                target_ids,
                Imports {
                    trap,
                    malloc: target_imports.malloc,
                    free: target_imports.free,
                    streams: target_imports.streams,
                },
                function,
                options.optimization_for(&function.name),
            );
        }
        target_module.define_function(target_id, &mut context)?;
        target_module.clear_context(&mut context);
    }

    let mut objects = Vec::new();
    objects.push(module.finish().emit()?);
    if has_alt {
        objects.push(alt_module.expect("alt module").finish().emit()?);
    }
    // Hybrid backend: emit LLVM-selected functions into a separate object module.
    if has_llvm {
        #[cfg(feature = "llvm")]
        {
            let llvm_fn_set: std::collections::HashSet<usize> = is_llvm_fn
                .iter()
                .enumerate()
                .filter_map(|(i, is_llvm)| if *is_llvm { Some(i) } else { None })
                .collect();
            let llvm_ir = if options.use_ir_lowering {
                let ir_module = ir_module.as_ref().expect("IR module");
                llvm_backend::generate_ir_from_ir(ir_module, Some(&llvm_fn_set))?
            } else {
                let ir_module =
                    segel_ir::lower::lower_module(checked).map_err(|e| e.to_string())?;
                llvm_backend::generate_ir_from_ir(&ir_module, Some(&llvm_fn_set))?
            };
            let temp = tempfile::tempdir()?;
            let ll_path = temp.path().join("program_llvm.ll");
            let o_path = temp.path().join("program_llvm.o");
            fs::write(&ll_path, &llvm_ir)?;
            let output = Command::new("clang")
                .args([
                    "-O2",
                    "-c",
                    ll_path.to_str().ok_or("invalid path")?,
                    "-o",
                    o_path.to_str().ok_or("invalid path")?,
                ])
                .output()
                .map_err(|e| format!("failed to invoke clang: {e}"))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(format!(
                    "clang failed to compile LLVM IR:
{stderr}"
                )
                .into());
            }
            objects.push(fs::read(&o_path)?);
        }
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
    let objects = objects_with_options(checked, options)?;
    let mut object_paths = Vec::new();
    for (i, bytes) in objects.iter().enumerate() {
        let object_path = staging.path().join(format!("program{i}.o"));
        fs::write(&object_path, bytes)?;
        object_paths.push(object_path);
    }
    fs::write(startup.as_path(), include_bytes!("startup.S"))?;
    let mut link = Command::new("cc");
    link.args(["-nostdlib", "-static", "-Wl,--build-id=none", "-o"])
        .arg(&executable);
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
