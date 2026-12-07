use segel_core::{Program, Span, Trap, Type, Value};
use segel_model::{Failure, Limits, evaluate};

fn run(json: &str, limits: Limits) -> Result<Value, Failure> {
    let program: Program = serde_json::from_str(json).expect("valid fixture");
    evaluate(&program, 0, &[], limits)
}

#[test]
fn calls_and_loop_control_preserve_state() {
    assert_eq!(
        run(
            include_str!("../../../fixtures/core/sum.json"),
            Limits::default()
        ),
        Ok(Value::Int(Type::I32, 115)),
    );
}

#[test]
fn lazy_boolean_branches_do_not_trap() {
    assert_eq!(
        run(
            include_str!("../../../fixtures/core/short-circuit.json"),
            Limits::default()
        ),
        Ok(Value::Int(Type::I32, 0)),
    );
}

#[test]
fn stops_at_first_trap_in_argument_order() {
    assert_eq!(
        run(
            include_str!("../../../fixtures/core/ordered-trap.json"),
            Limits::default()
        ),
        Err(Failure::Trap {
            kind: Trap::DivisionByZero,
            span: Span { start: 10, end: 11 }
        }),
    );
}

#[test]
fn distinguishes_resource_bounds_from_language_traps() {
    let limits = Limits {
        fuel: 30,
        call_depth: 3,
    };
    assert_eq!(
        run(include_str!("../../../fixtures/core/diverges.json"), limits),
        Err(Failure::FuelExhausted)
    );
    assert_eq!(
        run(
            include_str!("../../../fixtures/core/recursive.json"),
            limits
        ),
        Err(Failure::CallDepthExceeded)
    );
}

#[test]
fn rejects_incompatible_model_version() {
    let next_version = segel_core::FORMAT_VERSION + 1;
    assert_eq!(
        run(
            &format!(r#"{{"version":{next_version},"functions":[]}}"#),
            Limits::default()
        ),
        Err(Failure::UnsupportedVersion(next_version))
    );
}
