mod construction;
mod ir;
mod project;
mod session;

use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

use segel_core::{Span, Value};
use segel_frontend::{Diagnostic, Module};
use segel_model::{Failure, Limits};
use segel_native::Optimization;

const USAGE: &str = "Usage: segel check [--json] <file.sg|project.sgproject>\n       segel eval <file.sg|project.sgproject>\n       segel build [--no-opt] [--backend=cranelift|llvm] [--shared-ir] [--llvm-island=name] [--backend-fn=name:llvm|cranelift] [--opt-fn=name:speed|none] <file.sg|project.sgproject> -o <executable>\n       segel emit-ir [--json] [--opt] [--function=name] <file.sg|project.sgproject>\n       segel test-ir <file.sg|project.sgproject>  (reads JSON from stdin)\n       segel session [project.sgproject [--native-output executable]]\n       segel construct\n       segel build-graph [--no-opt] [--backend=cranelift|llvm] [--shared-ir] [--llvm-island=name] [--backend-fn=name:llvm|cranelift] [--opt-fn=name:speed|none] <snapshot.json> -o <executable>";

fn main() -> ExitCode {
    match run(env::args_os().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => ExitCode::from(code),
    }
}

fn run(args: Vec<std::ffi::OsString>) -> Result<(), u8> {
    if let [command, path, tail @ ..] = args.as_slice()
        && command == "session"
    {
        let path = Path::new(path);
        let project = project::Project::read(path).map_err(|error| {
            eprintln!("{}: {error}", path.display());
            2
        })?;
        let native_output = match tail {
            [] => None,
            [flag, output] if flag == "--native-output" => {
                let output = PathBuf::from(output);
                if construction::conflicts_with_input(path, &output) || project.includes(&output) {
                    eprintln!("native output must differ from project sources");
                    return Err(2);
                }
                Some(output)
            }
            _ => {
                eprintln!("Usage: segel session project.sgproject [--native-output executable]");
                return Err(2);
            }
        };
        return session::serve_project(
            project,
            native_output,
            std::io::stdin().lock(),
            std::io::stdout().lock(),
        )
        .map_err(session_failure);
    }
    if let [command] = args.as_slice()
        && (command == "session" || command == "construct")
    {
        let input = std::io::stdin().lock();
        let output = std::io::stdout().lock();
        let result = if command == "session" {
            session::serve(input, output)
        } else {
            construction::serve(input, output)
        };
        return result.map_err(session_failure);
    }
    if let [command, arguments @ ..] = args.as_slice()
        && (command == "build" || command == "build-graph")
    {
        return build(arguments, command == "build-graph");
    }
    if let [command, arguments @ ..] = args.as_slice() {
        if command == "emit-ir" {
            return ir::emit(arguments);
        }
        if command == "test-ir" {
            return ir::test(arguments);
        }
    }
    let (command, path, json) = match args.as_slice() {
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{USAGE}");
            return Ok(());
        }
        [command, path] if command == "check" || command == "eval" => (command, path, false),
        [command, flag, path] if command == "check" && flag == "--json" => (command, path, true),
        _ => {
            eprintln!("{USAGE}");
            return Err(2);
        }
    };
    let path = Path::new(path);
    let source = Input::read(path)?;
    let module = source.check(json)?;
    if command == "check" {
        return Ok(());
    }
    if !module.capabilities().is_empty() {
        eprintln!(
            "{}: application projects use `test-ir` with a simulator or `build`",
            path.display()
        );
        return Err(1);
    }
    if !module.streams().is_empty() {
        eprintln!(
            "{}: hosted projects require `build` and OS streams",
            path.display()
        );
        return Err(1);
    }
    let entry = module.entry().ok_or_else(|| {
        eprintln!("{}: expected `fn main() -> i32`", path.display());
        1
    })?;
    match segel_model::evaluate(module.program(), entry, &[], Limits::default()) {
        Ok(Value::Int(_, bits)) => {
            println!("{}", bits as i32);
            Ok(())
        }
        Ok(_) => {
            eprintln!("entry returned an unexpected type");
            Err(2)
        }
        Err(Failure::Trap { kind, span }) => {
            let (file, text, span) = source.location(span);
            let (line, column) = coordinates(text, span.start);
            eprintln!("{}:{line}:{column}: {kind:?}", file.display());
            Err(1)
        }
        Err(failure) => {
            eprintln!("{}: {failure}", path.display());
            Err(1)
        }
    }
}

fn session_failure(error: std::io::Error) -> u8 {
    eprintln!("session transport failed: {error}");
    2
}

fn build(args: &[std::ffi::OsString], graph: bool) -> Result<(), u8> {
    let mut optimization = Optimization::Speed;
    let mut backend = segel_native::Backend::Cranelift;
    let mut use_ir_lowering = false;
    let mut function_optimization = BTreeMap::new();
    let mut function_backend = BTreeMap::new();
    let mut llvm_island = None;
    let mut rest = Vec::new();
    for arg in args {
        if arg == "--no-opt" {
            optimization = Optimization::None;
        } else if arg == "--backend=cranelift" {
            backend = segel_native::Backend::Cranelift;
        } else if arg == "--backend=llvm" {
            backend = segel_native::Backend::Llvm;
        } else if arg == "--shared-ir" {
            use_ir_lowering = true;
        } else if let Some(value) = arg.to_str().and_then(|s| s.strip_prefix("--backend=")) {
            eprintln!("unknown backend `{value}` (supported: cranelift, llvm)");
            return Err(2);
        } else if let Some(spec) = arg.to_str().and_then(|s| s.strip_prefix("--opt-fn=")) {
            // Selective optimization island: --opt-fn=name:speed|name:none
            let Some((name, level)) = spec.rsplit_once(':') else {
                eprintln!("invalid --opt-fn `{spec}` (expected name:speed|name:none)");
                return Err(2);
            };
            let level = match level {
                "speed" => Optimization::Speed,
                "none" => Optimization::None,
                _ => {
                    eprintln!(
                        "invalid optimization level `{level}` in --opt-fn (expected speed|none)"
                    );
                    return Err(2);
                }
            };
            function_optimization.insert(name.to_owned(), level);
        } else if let Some(root) = arg.to_str().and_then(|s| s.strip_prefix("--llvm-island=")) {
            if root.is_empty() || llvm_island.is_some() {
                eprintln!("--llvm-island requires one nonempty function name");
                return Err(2);
            }
            llvm_island = Some(root.to_owned());
        } else if let Some(spec) = arg.to_str().and_then(|s| s.strip_prefix("--backend-fn=")) {
            // Selective hybrid backend: --backend-fn=name:llvm|name:cranelift
            let Some((name, backend_name)) = spec.rsplit_once(':') else {
                eprintln!("invalid --backend-fn `{spec}` (expected name:llvm|name:cranelift)");
                return Err(2);
            };
            let b = match backend_name {
                "llvm" => segel_native::Backend::Llvm,
                "cranelift" => segel_native::Backend::Cranelift,
                _ => {
                    eprintln!(
                        "invalid backend `{backend_name}` in --backend-fn (expected llvm|cranelift)"
                    );
                    return Err(2);
                }
            };
            function_backend.insert(name.to_owned(), b);
        } else {
            rest.push(arg.clone());
        }
    }
    let [input, flag, output] = rest.as_slice() else {
        eprintln!("{USAGE}");
        return Err(2);
    };
    if flag != "-o" {
        eprintln!("{USAGE}");
        return Err(2);
    }
    let (input, output) = (Path::new(input), Path::new(output));
    if construction::conflicts_with_input(input, output) {
        eprintln!("build output must differ from the input file");
        return Err(2);
    }
    let module = if graph {
        construction::load(input)?
    } else {
        let source = Input::read(input)?;
        if matches!(&source, Input::Project(project) if project.includes(output)) {
            eprintln!("build output must differ from project sources");
            return Err(2);
        }
        source.check(false)?
    };
    let options = segel_native::BuildOptions {
        optimization,
        backend,
        function_optimization,
        function_backend,
        llvm_island,
        use_ir_lowering,
    };
    segel_native::executable_with_options(&module, options, output).map_err(|failure| {
        eprintln!("{}: {failure}", input.display());
        1
    })
}

enum Input<'path> {
    Source(&'path Path, String),
    Project(project::Project),
}

impl<'path> Input<'path> {
    fn read(path: &'path Path) -> Result<Self, u8> {
        if project::is_manifest(path) {
            return project::Project::read(path)
                .map(Self::Project)
                .map_err(|error| {
                    eprintln!("{}: {error}", path.display());
                    2
                });
        }
        Ok(Self::Source(path, read_source(path)?))
    }

    fn check(&self, json: bool) -> Result<Module, u8> {
        let result = match self {
            Self::Source(_, source) => segel_frontend::check(source),
            Self::Project(project) => project.check(),
        };
        result.map_err(|mut diagnostic| {
            let (path, source, span) = self.location(diagnostic.span);
            diagnostic.span = span;
            if json {
                eprintln!(
                    "{}",
                    serde_json::json!({"file": path, "diagnostic": diagnostic})
                );
            } else {
                print_diagnostic(path, source, &diagnostic);
            }
            1
        })
    }

    fn location(&self, span: Span) -> (&Path, &str, Span) {
        match self {
            Self::Source(path, source) => (path, source, span),
            Self::Project(project) => project.location(span),
        }
    }
}

fn read_source(path: &Path) -> Result<String, u8> {
    if path.extension().is_none_or(|ext| ext != "sg") {
        eprintln!(
            "{}: expected a .sg source file or .sgproject manifest",
            path.display()
        );
        return Err(2);
    }
    fs::read_to_string(path).map_err(|error| {
        eprintln!("{}: {error}", path.display());
        2
    })
}

fn coordinates(source: &str, offset: u32) -> (usize, usize) {
    let prefix = &source[..offset as usize];
    (
        prefix.bytes().filter(|byte| *byte == b'\n').count() + 1,
        prefix
            .rsplit_once('\n')
            .map_or(prefix, |(_, line)| line)
            .chars()
            .count()
            + 1,
    )
}

fn print_diagnostic(path: &Path, source: &str, diagnostic: &Diagnostic) {
    let (line, column) = coordinates(source, diagnostic.span.start);
    eprintln!(
        "{}:{line}:{column}: [{}] {}",
        path.display(),
        diagnostic.code,
        diagnostic.message
    );
}
