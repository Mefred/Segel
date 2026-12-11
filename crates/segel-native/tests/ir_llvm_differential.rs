#![cfg(all(target_os = "linux", target_arch = "x86_64", feature = "llvm"))]

use segel_core::{Trap, Value};
use segel_frontend::Module as CheckedModule;
use segel_ir::lower::lower_module;
use segel_model::{Failure, Limits, evaluate};
use segel_native::{Backend, BuildOptions, Optimization, executable_with_options};

fn eval_model(checked: &CheckedModule) -> Result<Value, Failure> {
    evaluate(
        checked.program(),
        checked.entry().unwrap(),
        &[],
        Limits {
            fuel: 2_000_000,
            ..Limits::default()
        },
    )
}

fn eval_llvm_ir(checked: &CheckedModule) -> Result<Value, Failure> {
    let ir = lower_module(checked).expect("IR lowering should succeed");

    // Lower IR to LLVM IR text, then compile and link
    let llvm_ir = segel_native::llvm_backend::generate_ir_from_ir(&ir, None)
        .expect("LLVM IR generation should succeed");

    // Write LLVM IR to a temp file and compile
    let temp = tempfile::tempdir().expect("temp dir");
    let ll_path = temp.path().join("program.ll");
    std::fs::write(&ll_path, &llvm_ir).expect("write LLVM IR");

    // For now, just validate that the IR text is well-formed by checking
    // it contains expected directives. Full compilation requires linking
    // with the runtime startup, which is tested via executable_with_options.
    let ir_text = std::fs::read_to_string(&ll_path).expect("read LLVM IR");
    assert!(
        ir_text.contains("target triple"),
        "LLVM IR should have target triple"
    );
    assert!(
        ir_text.contains("declare void @__segel_trap"),
        "LLVM IR should declare trap"
    );
    assert!(
        ir_text.contains("define"),
        "LLVM IR should have function definitions"
    );

    // Also build and run via the full executable path for end-to-end validation
    let options = BuildOptions {
        optimization: Optimization::Speed,
        backend: Backend::Llvm,
        function_optimization: std::collections::BTreeMap::new(),
        function_backend: std::collections::BTreeMap::new(),
        llvm_island: None,
        use_ir_lowering: true,
    };

    let exe_dir = tempfile::tempdir().expect("temp dir for exe");
    let exe_path = exe_dir.path().join("program");
    match executable_with_options(checked, options, &exe_path) {
        Ok(()) => {}
        Err(e) => {
            println!("LLVM IR:\n{}", llvm_ir);
            panic!("LLVM executable should build: {e}");
        }
    }

    // Run the executable and capture exit code
    let output = std::process::Command::new(&exe_path)
        .output()
        .expect("executable should run");

    match output.status.code() {
        Some(code) => {
            if code == 125 {
                // Trap - read the trap record from stderr
                let stderr = String::from_utf8_lossy(&output.stderr);
                if stderr.len() >= 4 && &stderr[0..4] == "SGL1" {
                    let kind_code = i32::from_le_bytes(stderr.as_bytes()[4..8].try_into().unwrap());
                    let kind = match kind_code {
                        1 => Trap::ArithmeticOverflow,
                        2 => Trap::DivisionByZero,
                        3 => Trap::ConversionOutOfRange,
                        4 => Trap::ShiftOutOfRange,
                        5 => Trap::AssertionFalse,
                        6 => Trap::PreconditionFalse,
                        7 => Trap::PostconditionFalse,
                        8 => Trap::IndexOutOfBounds,
                        _ => Trap::AssertionFalse,
                    };
                    Err(Failure::Trap {
                        kind,
                        span: segel_core::Span::default(),
                    })
                } else {
                    Err(Failure::Trap {
                        kind: Trap::AssertionFalse,
                        span: segel_core::Span::default(),
                    })
                }
            } else if code == 0 {
                Ok(Value::Int(segel_core::Type::I32, 0))
            } else {
                Ok(Value::Int(segel_core::Type::I32, code as u64))
            }
        }
        None => Err(Failure::Trap {
            kind: segel_core::Trap::AssertionFalse,
            span: segel_core::Span::default(),
        }),
    }
}

fn compare_llvm_ir(source: &str) {
    let module =
        segel_frontend::check(source).unwrap_or_else(|failure| panic!("{failure:?}\n{source}"));
    let expected = eval_model(&module);
    let actual = eval_llvm_ir(&module);

    match (&expected, &actual) {
        (Ok(Value::Int(_, expected_bits)), Ok(Value::Int(_, actual_bits))) => {
            assert_eq!(
                expected_bits, actual_bits,
                "LLVM IR result mismatch for:\n{source}"
            );
        }
        (Err(Failure::Trap { kind: ek, .. }), Err(Failure::Trap { kind: ak, .. })) => {
            assert_eq!(ek, ak, "trap kind mismatch for:\n{source}");
        }
        (Ok(_), Err(_)) | (Err(_), Ok(_)) => {
            panic!(
                "model and LLVM IR disagree for:\n{source}\nexpected: {expected:?}\nactual: {actual:?}"
            );
        }
        _ => {
            panic!(
                "unexpected result comparison for:\n{source}\nexpected: {expected:?}\nactual: {actual:?}"
            );
        }
    }
}

#[test]
fn llvm_ir_scalar_arithmetic() {
    compare_llvm_ir(
        r#"
        pub fn main() -> i32 {
            return 40 + 2;
        }
        "#,
    );
    compare_llvm_ir(
        r#"
        pub fn main() -> i32 {
            return 100 - 37;
        }
        "#,
    );
    compare_llvm_ir(
        r#"
        pub fn main() -> i32 {
            return 6 * 7;
        }
        "#,
    );
    compare_llvm_ir(
        r#"
        pub fn main() -> i32 {
            return 42 / 2;
        }
        "#,
    );
}

#[test]
fn llvm_ir_control_flow() {
    compare_llvm_ir(
        r#"
        pub fn main() -> i32 {
            if (1 == 1) { return 1; } else { return 2; }
        }
        "#,
    );
    compare_llvm_ir(
        r#"
        pub fn main() -> i32 {
            if (1 == 2) { return 1; } else { return 2; }
        }
        "#,
    );
}

#[test]
fn llvm_ir_function_calls() {
    compare_llvm_ir(
        r#"
        fn add(a: i32, b: i32) -> i32 {
            return a + b;
        }
        pub fn main() -> i32 {
            return add(20, 22);
        }
        "#,
    );
}

#[test]
fn llvm_ir_recursion() {
    compare_llvm_ir(
        r#"
        fn fact(n: i32) -> i32 {
            if (n <= 1) { return 1; }
            return n * fact(n - 1);
        }
        pub fn main() -> i32 {
            return fact(5);
        }
        "#,
    );
}

#[test]
fn llvm_ir_asserts() {
    compare_llvm_ir(
        r#"
        pub fn main() -> i32 {
            assert(40 + 2 == 42);
            return 0;
        }
        "#,
    );
}

#[test]
fn llvm_ir_generates_valid_ir() {
    let source = "pub fn main() -> i32 { return 42; }";
    let module = segel_frontend::check(source).expect("check should succeed");
    let ir = lower_module(&module).expect("IR lowering should succeed");
    let llvm_ir = segel_native::llvm_backend::generate_ir_from_ir(&ir, None)
        .expect("LLVM IR generation should succeed");
    assert!(llvm_ir.contains("target triple"));
    assert!(llvm_ir.contains("declare void @__segel_trap"));
    assert!(llvm_ir.contains("define"));
    assert!(llvm_ir.contains("segel_entry"));
}

#[test]
fn selected_llvm_ir_declares_only_direct_external_callees() {
    use std::collections::HashSet;

    let checked = segel_frontend::check(
        r#"
        fn terminal(x: i32) -> i32 = x + 1;
        fn step(x: i32) -> i32 = terminal(x);
        fn selected(x: i32) -> i32 = step(x);
        fn unused() -> i32 = 99;
        pub fn main() -> i32 = selected(41);
        "#,
    )
    .unwrap();
    let ir = lower_module(&checked).unwrap();
    let source =
        segel_native::llvm_backend::generate_ir_from_ir(&ir, Some(&HashSet::from([2]))).unwrap();
    assert!(source.contains("define i32 @segel_fn_2("));
    assert!(source.contains("declare i32 @segel_fn_1(i32)"));
    for unrelated in ["segel_entry", "segel_fn_0", "segel_fn_3"] {
        assert!(!source.contains(unrelated), "{source}");
    }
}
