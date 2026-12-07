use std::{env, fs, path::Path, process::ExitCode};

use segel_core::Value;
use segel_frontend::Diagnostic;
use segel_model::{Failure, Limits};

const USAGE: &str = "Usage: segel check [--json] <file.sg>\n       segel eval <file.sg>";

fn main() -> ExitCode {
    match run(env::args_os().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => ExitCode::from(code),
    }
}

fn run(args: Vec<std::ffi::OsString>) -> Result<(), u8> {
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
    if path.extension().is_none_or(|ext| ext != "sg") {
        eprintln!("{}: expected a .sg source file", path.display());
        return Err(2);
    }
    let source = fs::read_to_string(path).map_err(|error| {
        eprintln!("{}: {error}", path.display());
        2
    })?;
    let module = segel_frontend::check(&source).map_err(|diagnostic| {
        if json {
            eprintln!(
                "{}",
                serde_json::json!({"file": path, "diagnostic": diagnostic})
            );
        } else {
            print_diagnostic(path, &source, &diagnostic);
        }
        1
    })?;
    if command == "check" {
        return Ok(());
    }
    let entry = module.entry.ok_or_else(|| {
        eprintln!("{}: expected `pub fn main() -> i32`", path.display());
        1
    })?;
    match segel_model::evaluate(&module.program, entry, &[], Limits::default()) {
        Ok(Value::Int(_, bits)) => {
            println!("{}", bits as i32);
            Ok(())
        }
        Ok(_) => {
            eprintln!("entry returned an unexpected type");
            Err(2)
        }
        Err(Failure::Trap { kind, span }) => {
            let (line, column) = coordinates(&source, span.start);
            eprintln!("{}:{line}:{column}: {kind:?}", path.display());
            Err(1)
        }
        Err(failure) => {
            eprintln!("{}: {failure}", path.display());
            Err(1)
        }
    }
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
