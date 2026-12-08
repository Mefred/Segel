//! x86-64 Linux native lowering for checked Segel modules.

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
}

impl BuildOptions {
    pub fn new(optimization: Optimization) -> Self {
        Self {
            optimization,
            backend: Backend::Cranelift,
            function_optimization: std::collections::BTreeMap::new(),
        }
    }

    pub fn optimization_for(&self, function_name: &str) -> Optimization {
        self.function_optimization
            .get(function_name)
            .copied()
            .unwrap_or(self.optimization)
    }
}

pub fn object(checked: &CheckedModule, optimization: Optimization) -> Result<Vec<u8>> {
    object_with_options(checked, BuildOptions::new(optimization))
}

pub fn object_with_options(checked: &CheckedModule, options: BuildOptions) -> Result<Vec<u8>> {
    let entry = checked
        .entry()
        .ok_or("native build requires a root `main` entry")?;
    let program = checked.program();
    let target: target_lexicon::Triple = "x86_64-unknown-linux-gnu"
        .parse()
        .map_err(|err| format!("invalid native target: {err}"))?;
    if options.backend != Backend::Cranelift {
        return Err(
            "LLVM backend is not implemented yet; Cranelift is the default/fast path (selection is reserved for hybrid compilation)".into(),
        );
    }
    if options
        .function_optimization
        .values()
        .any(|opt| *opt != options.optimization)
    {
        return Err(
            "per-function optimization islands are not implemented yet (interface reserved; Cranelift module uses a single opt level)".into(),
        );
    }
    let mut settings = settings::builder();
    settings.set(
        "opt_level",
        match options.optimization {
            Optimization::None => "none",
            Optimization::Speed => "speed",
        },
    )?;
    settings.set("enable_verifier", "true")?;
    let isa = isa::lookup(target)?.finish(settings::Flags::new(settings))?;
    let mut module = ObjectModule::new(ObjectBuilder::new(
        isa,
        b"segel".to_vec(),
        cranelift_module::default_libcall_names(),
    )?);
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

    let mut signatures = Vec::with_capacity(program.functions.len());
    let mut ids = Vec::with_capacity(program.functions.len());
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
        let (name, linkage) = if index == entry {
            ("segel_entry".to_owned(), Linkage::Export)
        } else {
            (format!("segel_fn_{index}"), Linkage::Local)
        };
        ids.push(module.declare_function(&name, linkage, &sig)?);
        signatures.push(sig);
    }

    let mut builder_context = FunctionBuilderContext::new();
    let mut context = Context::new();
    for (index, ((function, signature), &id)) in program
        .functions
        .iter()
        .zip(signatures)
        .zip(&ids)
        .enumerate()
    {
        context.func =
            Function::with_name_signature(UserFuncName::user(0, index as u32), signature);
        let builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
        let trap = module.declare_func_in_func(trap, builder.func);
        Lower::function(
            builder,
            &mut module,
            program,
            &ids,
            Imports {
                trap,
                malloc,
                free,
                streams,
            },
            function,
            options.optimization_for(&function.name),
        );
        module.define_function(id, &mut context)?;
        module.clear_context(&mut context);
    }
    Ok(module.finish().emit()?)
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
    let object_path = staging.path().join("program.o");
    let startup = staging.path().join("startup.S");
    let executable = staging.path().join("program");
    fs::write(
        object_path.as_path(),
        object_with_options(checked, options)?,
    )?;
    fs::write(startup.as_path(), include_bytes!("startup.S"))?;
    let mut link = Command::new("cc");
    link.args(["-nostdlib", "-static", "-Wl,--build-id=none", "-o"])
        .arg(&executable)
        .arg(&object_path)
        .arg(&startup);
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
