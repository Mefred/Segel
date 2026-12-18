use segel_core::{
    Expr, ExprKind, Function, Program, Span, Stmt, StmtKind, StructField, StructType, Trap, Type,
    Value,
};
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

#[test]
fn affine_local_moves_consume_the_slot_without_consuming_field_projections() {
    let span = Span { start: 0, end: 1 };
    let expr = |kind| Expr { span, kind };
    let stmt = |kind| Stmt { span, kind };
    let local = |slot| expr(ExprKind::Local { slot });
    let field = |slot| {
        expr(ExprKind::Field {
            base: Box::new(local(slot)),
            field: 0,
        })
    };
    let mut program = Program {
        version: segel_core::FORMAT_VERSION,
        enums: Vec::new(),
        structs: vec![StructType {
            name: "Ticket".into(),
            fields: vec![StructField {
                name: "id".into(),
                ty: Type::I32,
                offset: 0,
            }],
            size: 4,
            align: 4,
            copyable: false,
            needs_drop: false,
        }],
        wide_enums: Default::default(),
        heap_limit: None,
        heap_budget: None,
        functions: vec![Function {
            name: "main".into(),
            span_offset: None,
            parameters: Vec::new(),
            result: Type::I32,
            io: false,
            locals: vec![Type::Struct(0); 2],
            arrays: Vec::new(),
            postcondition: None,
            body: vec![
                stmt(StmtKind::Set {
                    slot: 0,
                    value: expr(ExprKind::Struct {
                        ty: 0,
                        fields: vec![(
                            0,
                            expr(ExprKind::Const {
                                value: Value::Int(Type::I32, 42),
                            }),
                        )],
                    }),
                }),
                stmt(StmtKind::Set {
                    slot: 1,
                    value: local(0),
                }),
                stmt(StmtKind::Evaluate { value: field(1) }),
                stmt(StmtKind::Return { value: field(1) }),
            ],
        }],
    };
    assert_eq!(
        evaluate(&program, 0, &[], Limits::default()),
        Ok(Value::Int(Type::I32, 42))
    );
    program.functions[0]
        .body
        .insert(2, stmt(StmtKind::Evaluate { value: local(0) }));
    assert_eq!(
        evaluate(&program, 0, &[], Limits::default()),
        Err(Failure::InvalidCore(
            "read of an uninitialized or moved local"
        )),
    );
}

#[test]
fn float_constants_require_core_30_and_round_trip_nan_payloads() {
    let fixture = r#"{"version":30,"functions":[{
        "name":"read","parameters":[],"result":"f32","locals":[],
        "body":[{"span":{"start":0,"end":1},"op":"return",
            "value":{"span":{"start":0,"end":1},"op":"const",
                     "value":{"kind":"f32","value":4286653253}}}]
    }]}"#;
    let mut program: Program = serde_json::from_str(fixture).unwrap();
    assert_eq!(
        run(&serde_json::to_string(&program).unwrap(), Limits::default()),
        Ok(Value::F32(0xff812345))
    );
    program.version = 29;
    assert!(matches!(
        evaluate(&program, 0, &[], Limits::default()),
        Err(Failure::InvalidCore(_))
    ));
}
