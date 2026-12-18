#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use segel_core::Value;
use segel_frontend::Module as CheckedModule;
use segel_ir::lower::lower_module;
use segel_model::{Failure, Limits, evaluate};
use segel_native::interpreter::Interpreter;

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

fn eval_interpreter(checked: &CheckedModule) -> Result<Value, Failure> {
    let ir = lower_module(checked).expect("IR lowering should succeed");
    let interp = Interpreter::new(ir, 10_000_000, 1000);
    let entry = checked.entry().unwrap();
    match interp.call(entry, Vec::new()) {
        segel_native::interpreter::ExecResult::Return(value) => Ok(value.to_core()),
        segel_native::interpreter::ExecResult::Trap { kind, span } => {
            Err(Failure::Trap { kind, span })
        }
        other => panic!("interpreter failed: {other:?}"),
    }
}

fn compare_interpreter(source: &str) {
    let module =
        segel_frontend::check(source).unwrap_or_else(|failure| panic!("{failure:?}\n{source}"));
    let expected = eval_model(&module);
    let actual = eval_interpreter(&module);
    match (&expected, &actual) {
        (Ok(expected), Ok(actual)) => assert_eq!(expected, actual, "{source}"),
        (
            Err(Failure::Trap { kind: ek, span: es }),
            Err(Failure::Trap {
                kind: ak,
                span: aspan,
            }),
        ) => {
            assert_eq!((ek, es), (ak, aspan), "{source}");
        }
        _ => panic!(
            "model and interpreter disagree for:\n{source}\nexpected: {expected:?}\nactual: {actual:?}"
        ),
    }
}

#[test]
fn interpreter_scalar_arithmetic() {
    compare_interpreter(
        r#"
        pub fn main() -> i32 {
            return 40 + 2;
        }
        "#,
    );
    compare_interpreter(
        r#"
        pub fn main() -> i32 {
            return 100 - 37;
        }
        "#,
    );
    compare_interpreter(
        r#"
        pub fn main() -> i32 {
            return 6 * 7;
        }
        "#,
    );
    compare_interpreter(
        r#"
        pub fn main() -> i32 {
            return 42 / 2;
        }
        "#,
    );
}

#[test]
fn interpreter_control_flow() {
    compare_interpreter(
        r#"
        pub fn main() -> i32 {
            if (1 == 1) { return 1; } else { return 2; }
        }
        "#,
    );
    compare_interpreter(
        r#"
        pub fn main() -> i32 {
            if (1 == 2) { return 1; } else { return 2; }
        }
        "#,
    );
}

#[test]
fn interpreter_function_calls() {
    compare_interpreter(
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
fn interpreter_recursion() {
    compare_interpreter(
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
fn interpreter_contracts() {
    compare_interpreter(
        r#"
        fn clamp(x: i32) -> i32 requires(x >= 0) ensures(result >= 0) {
            if (x < 0) { return 0; }
            return x;
        }
        pub fn main() -> i32 {
            return clamp(42);
        }
        "#,
    );
}

#[test]
fn interpreter_asserts() {
    compare_interpreter(
        r#"
        pub fn main() -> i32 {
            assert(40 + 2 == 42);
            return 0;
        }
        "#,
    );
}

#[test]
fn nominal_text_requires_a_checked_owner() {
    use segel_native::interpreter::{ExecResult, Input};
    let module = segel_frontend::check(
        "struct sealed Data view(mut bytes[..used]) { bytes: Box<[u8]>, used: usize }
         struct sealed Text view(utf8 data) { data: Data }
         fn read(text: &Text) -> usize = text.len;",
    )
    .unwrap();
    let mut ir = lower_module(&module).unwrap();
    let interp = Interpreter::new(ir.clone(), 10_000, 10);
    assert!(matches!(
        interp.invoke(0, vec![Input::Slice(vec![])]).result,
        ExecResult::InvalidInvocation(reason) if reason.contains("checked owner")
    ));
    let segel_core::Parameter::View(view) = &mut ir.functions[0].parameters[0] else {
        panic!("expected a nominal parameter");
    };
    view.mutable = true;
    assert!(ir.verify().is_err());
}
