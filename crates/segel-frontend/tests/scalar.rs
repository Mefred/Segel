use segel_core::{Span, Trap, Type, Value};
use segel_frontend::check;
use segel_model::{Failure, Limits, evaluate};

fn execute(source: &str) -> Result<Value, Failure> {
    let module = check(source).unwrap();
    evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    )
}

#[test]
fn range_latch_continue_break_and_calls() {
    assert_eq!(
        execute(include_str!("../../../examples/sum.sg")),
        Ok(Value::Int(Type::I32, 115))
    );
}

#[test]
fn branch_control_and_forward_signatures() {
    let source = r#"
        pub fn main() -> i32 {
            let first: i8 = -128, second: i8 = first + 1;
            assert(first < second && other());
            var n: i16 = 0;
            for (i in n..3) {
                n += i;
                while (true) { break; }
            }
            return n as i32;
        }
        fn other() -> bool = !false || 1 / 0 == 0;
    "#;
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 3)));
}

#[test]
fn traps_identify_surface_operator() {
    let source = "pub fn main() -> i32 { let a: i8 = 127; return (a + 1) as i32; }";
    let start = source.find('+').unwrap() as u32;
    assert_eq!(
        execute(source),
        Err(Failure::Trap {
            kind: Trap::ArithmeticOverflow,
            span: Span {
                start,
                end: start + 1
            }
        })
    );
}

#[test]
fn observes_count_snapshot_and_shadowing() {
    let source = r#"
        pub fn main() -> i32 {
            var n = 3, sum = 0;
            for (i in 0..n) { n = 0; { let i = i + 1; sum += i; } }
            return sum;
        }
    "#;
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 6)));
}

#[test]
fn stable_rejections_cover_names_types_and_flow() {
    let negative = [
        ("fn f() -> bool { return 1; }", "S0102"),
        ("fn f(a: i8) -> i8 { a = 2; return a; }", "S0104"),
        ("fn f() -> i8 = 128;", "S0103"),
        ("fn f() -> u8 = -1;", "S0103"),
        ("fn f() -> i32 = g(1); fn g() -> i32 = 3;", "S0105"),
        ("fn f() -> i32 { if (false) { return 1; } }", "S0107"),
        ("fn f() -> () { break; }", "S0106"),
        ("fn f() -> () { let x = 0; var x = 1; }", "S0101"),
        ("fn f() -> () { { let x = 0; } x; }", "S0100"),
        ("pub fn main(a: i32) -> i32 = a;", "S0108"),
        ("fn f() -> bool = 1 < 2 < 3;", "S0002"),
        ("fn f(a: &[u8]) -> () {}", "S0004"),
        ("fn f() -> () { ☺; }", "S0001"),
    ];
    for (source, code) in negative {
        let failure = check(source).err().expect(source);
        assert_eq!(failure.code, code, "{source}: {}", failure.message);
    }
}

#[test]
fn bounds_flat_expression_depth_before_later_passes() {
    let source = format!("fn f() -> i32 = {}0;", "0 + ".repeat(5000));
    assert_eq!(check(&source).err().unwrap().code, "S0003");
}
