#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use segel_core::{Type, Value};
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
    let mut interp = Interpreter::new(ir, 10_000_000, 1000);

    let entry = checked.entry().unwrap();
    let func = &checked.program().functions[entry];

    // Build argument values from parameters (all unit/zero for now)
    let args: Vec<segel_native::interpreter::RuntimeValue> = func
        .parameters
        .iter()
        .map(|_| segel_native::interpreter::RuntimeValue::Unit)
        .collect();

    match interp.call(entry, args) {
        segel_native::interpreter::ExecResult::Return(v) => Ok(value_from_runtime(&v)),
        segel_native::interpreter::ExecResult::Trap { kind, span } => {
            Err(Failure::Trap { kind, span })
        }
        segel_native::interpreter::ExecResult::OutOfFuel => Err(Failure::Trap {
            kind: segel_core::Trap::AssertionFalse,
            span: segel_core::Span::default(),
        }),
        segel_native::interpreter::ExecResult::MaxDepthExceeded => Err(Failure::Trap {
            kind: segel_core::Trap::AssertionFalse,
            span: segel_core::Span::default(),
        }),
        _ => Err(Failure::Trap {
            kind: segel_core::Trap::AssertionFalse,
            span: segel_core::Span::default(),
        }),
    }
}

fn value_from_runtime(v: &segel_native::interpreter::RuntimeValue) -> Value {
    match v {
        segel_native::interpreter::RuntimeValue::Unit => Value::Unit,
        segel_native::interpreter::RuntimeValue::Bool(b) => Value::Bool(*b),
        segel_native::interpreter::RuntimeValue::I8(val) => Value::Int(Type::I8, *val as u64),
        segel_native::interpreter::RuntimeValue::I16(val) => Value::Int(Type::I16, *val as u64),
        segel_native::interpreter::RuntimeValue::I32(val) => Value::Int(Type::I32, *val as u64),
        segel_native::interpreter::RuntimeValue::I64(val) => Value::Int(Type::I64, *val as u64),
        segel_native::interpreter::RuntimeValue::U8(val) => Value::Int(Type::U8, *val as u64),
        segel_native::interpreter::RuntimeValue::U16(val) => Value::Int(Type::U16, *val as u64),
        segel_native::interpreter::RuntimeValue::U32(val) => Value::Int(Type::U32, *val as u64),
        segel_native::interpreter::RuntimeValue::U64(val) => Value::Int(Type::U64, *val),
        _ => Value::Unit,
    }
}

fn compare_interpreter(source: &str) {
    let module =
        segel_frontend::check(source).unwrap_or_else(|failure| panic!("{failure:?}\n{source}"));
    let expected = eval_model(&module);
    let actual = eval_interpreter(&module);

    match (&expected, &actual) {
        (Ok(Value::Int(_, expected_bits)), Ok(Value::Int(_, actual_bits))) => {
            assert_eq!(
                expected_bits, actual_bits,
                "interpreter result mismatch for:\n{source}"
            );
        }
        (Err(Failure::Trap { kind: ek, .. }), Err(Failure::Trap { kind: ak, .. })) => {
            assert_eq!(ek, ak, "trap kind mismatch for:\n{source}");
        }
        (Ok(_), Err(_)) | (Err(_), Ok(_)) => {
            panic!(
                "model and interpreter disagree for:\n{source}\nexpected: {expected:?}\nactual: {actual:?}"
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
