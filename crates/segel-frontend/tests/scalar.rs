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
fn checked_module_constants_feed_types_and_array_sizes() {
    let source = "
        const WIDTH: usize = HEIGHT + 4;
        const HEIGHT: usize = 8;
        const DEFAULT: u8 = if LIGHT { core::wrapping_add(255, 2) } else { 1 / 0 };
        const LIGHT: bool = true;
        fn main() -> i32 {
            let WIDTH = 10;
            let bytes: [u8; WIDTH * 2] = [DEFAULT; WIDTH * 2];
            assert(bytes.len == 24 && bytes[23] == 1);
            return WIDTH;
        }
    ";
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 10)));
    for (source, code, message) in [
        ("const A: u8 = 255 + 1;", "S0140", "ArithmeticOverflow"),
        ("const A: u8 = A;", "S0140", "cyclic"),
        ("const A: u8 = B;", "S0140", "unknown module constant"),
        ("const A: u8 = read();", "S0140", "pure scalar"),
        (
            "const A: bool = true; fn f() -> i32 { let x = [1; A]; return x[0]; }",
            "S0140",
            "nonnegative integer",
        ),
        (
            "const A: i8 = -1; fn f() -> i32 { let x = [1; A]; return x[0]; }",
            "S0140",
            "nonnegative integer",
        ),
        (
            "const A: u8 = 1; fn f() -> i32 { A = 2; return 0; }",
            "S0104",
            "immutable",
        ),
    ] {
        let failure = check(source).err().unwrap();
        assert_eq!(failure.code, code, "{source}: {}", failure.message);
        assert!(
            failure.message.contains(message),
            "{source}: {}",
            failure.message
        );
    }
}

#[test]
fn imported_constants_resolve_before_dependent_modules_and_reject_cycles() {
    use segel_frontend::{ProjectSource, check_project};
    let sources = [
        ProjectSource {
            module: "app",
            source: "use layout::N; fn main() -> i32 { let bytes = [7; N]; return bytes[0] + bytes.len as i32; }",
        },
        ProjectSource {
            module: "layout",
            source: "use scale::FACTOR; pub const N: usize = 2 * FACTOR;",
        },
        ProjectSource {
            module: "scale",
            source: "pub const FACTOR: usize = 8;",
        },
    ];
    let checked = check_project(&sources, "app").unwrap();
    assert_eq!(
        evaluate(
            checked.program(),
            checked.entry().unwrap(),
            &[],
            Limits::default()
        ),
        Ok(Value::Int(Type::I32, 23))
    );
    let cycle = ProjectSource {
        module: "scale",
        source: "use layout::N; pub const FACTOR: usize = N;",
    };
    let invalid = check_project(
        &[
            ProjectSource {
                module: sources[1].module,
                source: sources[1].source,
            },
            cycle,
        ],
        "layout",
    )
    .err()
    .unwrap();
    assert_eq!(invalid.code, "S0140");
    assert!(invalid.message.contains("cyclic"), "{}", invalid.message);
    let private = check_project(
        &[
            ProjectSource {
                module: sources[0].module,
                source: sources[0].source,
            },
            ProjectSource {
                module: "layout",
                source: "const N: usize = 16;",
            },
        ],
        "app",
    )
    .err()
    .unwrap();
    assert_eq!(private.code, "S0130");
    let mut chain = String::from("const C0: u8 = 1;\n");
    for n in 1..129 {
        use std::fmt::Write as _;
        writeln!(chain, "const C{n}: u8 = C{};", n - 1).unwrap();
    }
    let overflow = check(&chain).err().unwrap();
    assert!(overflow.message.contains("exceed 128 levels"));
}

#[test]
fn repair_diagnostics_show_the_checked_parameters_and_scrutinee_type() {
    let source = "
        struct Batch { count: usize, }
        fn read(bytes: &mut [u8], width: usize) -> Batch = Batch { count: width };
        fn count(bytes: &mut [u8]) -> usize {
            let batch = read(bytes);
            return batch.count;
        }
    ";
    let arity = check(source).err().unwrap();
    assert_eq!(arity.code, "S0105");
    assert_eq!(
        arity.message,
        "`read` expects 2 arguments (&mut [u8], usize), found 1"
    );

    let source = source.replace("read(bytes);", "read(bytes, 2);").replace(
        "return batch.count;",
        "match batch { _ => { return batch.count; }, }",
    );
    let scrutinee = check(&source).err().unwrap();
    assert_eq!(scrutinee.code, "S0122");
    assert_eq!(
        scrutinee.message,
        "match requires an enum, integer, or boolean scrutinee, found Batch"
    );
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
    let alternative = r#"
        fn main() -> i32 {
            let mut n = 3;
            for _ in 0..n { n -= 1; }
            let offsets = [1, 2, 3];
            for value in offsets { n += value; }
            return n;
        }
    "#;
    assert_eq!(execute(alternative), Ok(Value::Int(Type::I32, 6)));
}

#[test]
fn immutable_primitive_shadowing_uses_the_previous_binding_in_the_initializer() {
    let source = r#"
        fn magnitude(value: i32) -> i32 ensures(result > value) {
            let value = value - 7, value = core::abs(value);
            return value;
        }
        pub fn main() -> i32 {
            let value = 2;
            { let value = value + 3; let value = value > 1; assert(value); }
            return magnitude(value);
        }
    "#;
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 5)));
}

#[test]
fn value_conditionals_infer_a_matching_primitive_type_and_only_run_one_arm() {
    let source = r#"
        fn clamp(raw: i16) -> i16 {
            let value = if raw < 0 { 0 } else if raw > 10 { 10 } else { raw };
            return value;
        }
        pub fn main() -> i32 {
            let result: i16 = clamp(-2) + clamp(20) + clamp(3);
            return if result == 13 { result as i32 } else { 1 / 0 };
        }
    "#;
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 13)));
    for (source, code) in [
        ("fn f() -> i32 = if true { 2 };", "S0002"),
        ("fn f() -> i32 = if 1 { 2 } else { 3 };", "S0102"),
        ("fn f() -> i32 = if true { 2 } else { false };", "S0102"),
        (
            "enum E { A } fn f() -> E = if true { .A } else { .A };",
            "S0004",
        ),
    ] {
        let failure = check(source).err().expect(source);
        assert_eq!(failure.code, code, "{source}: {}", failure.message);
    }
}

#[test]
fn a_final_if_infers_the_return_type_and_accepts_an_else_if_chain() {
    let source = "
        fn classify(x: u32) -> u32 {
            if x == 1 { 128 } else if x == 2 { x + 9 } else { 1 / 0 }
        }
        fn main() -> i32 {
            if classify(1) + classify(2) == 139 { 0 } else { 1 }
        }
    ";
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 0)));
    for source in [
        "fn f(x: bool) -> u32 { if x { 128 } }",
        "fn f(x: bool) -> u32 { if x { 128 } else { 2 } return 0; }",
        "fn f(x: bool) -> u32 { if x { let a = 1; a } else { 2 } }",
    ] {
        let error = check(source).err().unwrap();
        assert_eq!(error.code, "S0002");
        assert!(error.message.contains("final `if` value"));
    }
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
        ("fn f() -> () { var x = 0; let x = 1; }", "S0101"),
        ("fn f(x: i32, x: i32) -> () {}", "S0101"),
        ("fn f() -> () { let x = [0]; let x = 1; }", "S0101"),
        ("fn f() -> () { { let x = 0; } x; }", "S0100"),
        ("pub fn main(a: i32) -> i32 = a;", "S0108"),
        ("fn f() -> bool = 1 < 2 < 3;", "S0002"),
        ("fn f(a: &u8) -> () {}", "S0004"),
        ("fn f() -> () { ☺; }", "S0001"),
    ];
    for (source, code) in negative {
        let failure = check(source).err().expect(source);
        assert_eq!(failure.code, code, "{source}: {}", failure.message);
    }
}

#[test]
fn scalar_matches_are_exhaustive_and_respect_literal_width() {
    let source = r#"
        fn select(value: i8) -> i32 {
            match value {
                -128 => 4,
                0b1 => 6,
                _ => 7,
            }
        }
        fn main() -> i32 = match select(-128) == 4 { true => select(1), false => 0 };
    "#;
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 6)));
    for (input, arms, diagnostic) in [
        ("true", "true => 1", "S0122"),
        ("true", "true => 1, false => 0, _ => 2", "S0122"),
        ("0u8", "0 => 1, 0b0 => 2, _ => 3", "S0122"),
        ("0u8", "256 => 1, _ => 0", "S0103"),
        ("0u8", ".Empty => 1, _ => 0", "S0122"),
        ("E::Empty", "0 => 1, _ => 0", "S0122"),
    ] {
        let source = format!("enum E {{ Empty }} fn f() -> i32 = match {input} {{ {arms} }};");
        assert_eq!(check(&source).err().unwrap().code, diagnostic, "{source}");
    }
}

#[test]
fn literal_payload_patterns_cover_only_the_values_they_match() {
    let source = "enum Count { Read(usize), End }
                  fn f(input: Count) -> i32 = match (input) { .Read(0) => 1, _ => 2 };
                  fn main() -> i32 = f(.Read(0)) + f(.Read(5)) + f(.End);";
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 5)));
    for (arms, code) in [
        (".Read(0) => 1, .End => 0", "S0122"),
        (".Read(0) => 1, .Read(0x00) => 2, _ => 3", "S0122"),
        (".Read(_) => 1, .Read(3) => 2, _ => 3", "S0122"),
        (".Read(true) => 1, _ => 2", "S0122"),
        (".Read(0u8) => 1, _ => 2", "S0122"),
        (".Read(-1) => 1, _ => 2", "S0103"),
    ] {
        let source = format!(
            "enum Count {{ Read(usize), End }}
             fn f(input: Count) -> i32 = match (input) {{ {arms} }};"
        );
        assert_eq!(check(&source).err().unwrap().code, code, "{source}");
    }
}

#[test]
fn bit_composition_uses_a_lossless_result_width_and_proves_extracted_ranges() {
    let source = r#"
        fn pack(high: u8, low: u8) -> u16 {
            let mut packed: u16 = low;
            packed |= high << 8;
            return packed;
        }
        fn main() -> i32 {
            let word = pack(255, 128);
            let low: u8 = core::extract_bits(word, 0, 8);
            let upper: i8 = core::extract_bits(word, 12, 4);
            let inserted = core::insert_bits(0u32, low, 20, 8);
            assert(word == 65408u16 && inserted == 134217728u32);
            let high: i32 = upper;
            let combined = (low | high) + 1;
            return combined - 1;
        }
    "#;
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 143)));
    for source in [
        "fn f(word: u16) -> i8 = core::extract_bits(word, 0, 8);",
        "fn f(word: u16) -> u8 = word | 1u8;",
        "fn f(word: u16) -> u32 = word | (-1i8);",
        "fn f(word: u16) -> u32 = word >> 1;",
        "fn f(word: u16) -> u32 = word + 1;",
    ] {
        assert_eq!(check(source).err().unwrap().code, "S0102", "{source}");
    }
    assert!(matches!(
        execute("fn main() -> i32 { let word = 128u8 << 8; return word; }"),
        Err(Failure::Trap { .. })
    ));
}

#[test]
fn integer_type_errors_offer_only_lossless_casts() {
    let widening = check("fn f(word: i16) -> i32 = word + 1;").err().unwrap();
    assert!(widening.message.contains("convert with `as i32`"));

    let narrowing = check("fn f(word: i32) -> i16 = word;").err().unwrap();
    assert!(!narrowing.message.contains("convert with"));

    let mixed = check("fn f() -> i32 = core::max(2i32, 8u32);")
        .err()
        .unwrap();
    assert_eq!(mixed.code, "S0102");
}

#[test]
fn integer_comparisons_widen_only_into_an_operands_existing_range() {
    let source = r#"
        fn below(used: u32, limit: usize) -> bool = used < limit;
        pub fn main() -> i32 {
            assert(below(4294967295, 4294967296));
            assert(-1i64 < 4294967295u32);
            assert(1u8 == 1u32);
            assert(255u8 > -1i16);
            assert((100u8 + 1) < 999usize);
            return 42;
        }
    "#;
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 42)));
    for source in [
        "fn f(a: i32, b: u64) -> bool = a < b;",
        "fn f(a: u32, b: i32) -> bool = a == b;",
        "fn f(a: u64, b: usize) -> bool = a <= b;",
    ] {
        assert_eq!(check(source).err().unwrap().code, "S0102", "{source}");
    }
    let trap =
        execute("pub fn main() -> i32 { if (255u8 + 1) < 999usize { return 0; } return 1; }");
    assert!(matches!(
        trap,
        Err(Failure::Trap {
            kind: Trap::ArithmeticOverflow,
            ..
        })
    ));
}

#[test]
fn wider_value_boundaries_preserve_integer_ranges_and_operator_width() {
    let source = "
        fn narrow() -> i16 = -42;
        fn wide(word: i32) -> i64 = word;
        fn main() -> i32 {
            var value: i32 = 1u8;
            value = narrow();
            assert(wide(value) == -42);
            assert(wide(255u8) == 255);
            return 0u8;
        }";
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 0)));
    for source in [
        "fn f(word: i16) -> u32 = word;",
        "fn f(word: u16) -> i16 = word;",
        "fn f(word: i64) -> isize = word;",
        "fn f(word: i16) -> i32 { var x = 0i32; x += word; return x; }",
    ] {
        assert_eq!(check(source).err().unwrap().code, "S0102", "{source}");
    }
}

#[test]
fn unconditional_loop_without_a_break_is_a_terminal_statement() {
    for header in ["loop", "while true", "while (true)"] {
        let module = check(&format!("fn main() -> i32 {{ {header} {{}} }}")).unwrap();
        assert_eq!(
            evaluate(
                module.program(),
                module.entry().unwrap(),
                &[],
                Limits {
                    fuel: 20,
                    ..Limits::default()
                }
            ),
            Err(Failure::FuelExhausted)
        );
        let returns = format!("fn f() -> i32 {{ {header} {{ break; }} }}");
        assert_eq!(check(&returns).err().unwrap().code, "S0107");
    }
    assert_eq!(
        execute("fn main() -> i32 { if (true) && !false return 42; return 1; }"),
        Ok(Value::Int(Type::I32, 42))
    );
}

#[test]
fn bounds_flat_expression_depth_before_later_passes() {
    let source = format!("fn f() -> i32 = {}0;", "0 + ".repeat(5000));
    assert_eq!(check(&source).err().unwrap().code, "S0003");
}

#[test]
fn contracts_keep_return_value_and_check_order() {
    let ok = "fn clamp(a:i8) -> i8 requires(a >= -10) ensures(result >= a) = a + 1; pub fn main() -> i32 = clamp(2) as i32;";
    assert_eq!(execute(ok), Ok(Value::Int(Type::I32, 3)));
    let pre = "fn clamp(a:i8) -> i8 requires(a >= -10) = a + 1; pub fn main() -> i32 = clamp(-11) as i32;";
    let post = "fn clamp(a:i8) -> i8 ensures(result > a) { if (a > 0) { return a; } return 0; } pub fn main() -> i32 = clamp(1) as i32;";
    let unit = "fn f(a: bool) -> () ensures(a) {} pub fn main() -> i32 { f(false); return 0; }";
    for (source, keyword, kind) in [
        (pre, "requires", Trap::PreconditionFalse),
        (post, "ensures", Trap::PostconditionFalse),
        (unit, "ensures", Trap::PostconditionFalse),
    ] {
        let start = source.find(keyword).unwrap() as u32;
        let end = start + keyword.len() as u32;
        assert_eq!(
            execute(source),
            Err(Failure::Trap {
                kind,
                span: Span { start, end }
            })
        );
    }
    assert_eq!(
        check("fn f(a: i32) -> i32 requires (a + 1 > 0) = a;")
            .err()
            .unwrap()
            .code,
        "S0109"
    );
    assert_eq!(
        check("fn f() -> i32 = result;").err().unwrap().code,
        "S0100"
    );
}

#[test]
fn result_is_an_identifier_with_a_contextual_postcondition_binding() {
    let source = "
        fn positive(result: i32) -> i32 requires(result < 0) ensures(result == 2) = 0 - result;
        fn guard(result: bool) -> () ensures(result) {}
        pub fn main() -> i32 {
            guard(true);
            var result = positive(-2);
            result = result + 1;
            return result;
        }";
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 3)));
}

#[test]
fn model_limits_combined_expression_and_function_depth() {
    let inner = "1 + ".repeat(48);
    let source =
        format!("fn recurse() -> i32 = recurse() + {inner}0; pub fn main() -> i32 = recurse();");
    assert_eq!(execute(&source), Err(Failure::EvaluationDepthExceeded));
}

#[test]
fn fixed_arrays_support_indexed_updates_and_length() {
    assert_eq!(
        execute(include_str!("../../../examples/histogram.sg")),
        Ok(Value::Int(Type::I32, 0))
    );
    let source =
        "pub fn main() -> i32 { let data: [bool; 0] = []; return core::len(data) as i32; }";
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 0)));
    for (source, code) in [
        ("fn f() -> () { let a: [u8; 2] = [1]; }", "S0110"),
        ("fn f() -> () { let a = [1]; a[0] = 2; }", "S0104"),
        ("fn f() -> () { let a = []; }", "S0102"),
        ("fn f(i: i32) -> i32 { let a = [2]; return a[i]; }", "S0102"),
    ] {
        assert_eq!(check(source).err().unwrap().code, code, "{source}");
    }
}

#[test]
fn indexed_place_traps_before_rhs_and_index_is_evaluated_first() {
    let source =
        "fn zero() -> i32 = 0; pub fn main() -> i32 { var a = [0]; a[1] += 5 / zero(); return 0; }";
    let start = source.find("a[").unwrap() as u32 + 1;
    assert_eq!(
        execute(source),
        Err(Failure::Trap {
            kind: Trap::IndexOutOfBounds,
            span: Span {
                start,
                end: start + 1
            }
        }),
    );
}

#[test]
fn unbraced_guards_lower_like_braced_branches() {
    let short = r#"
        fn choose(stop: bool) -> i32 {
            if (stop) return 10;
            return 0;
        }
        fn only_if(flag: bool) -> () {
            if (flag) return;
            assert(false);
        }
        pub fn main() -> i32 {
            var n = choose(true);
            for (i in 0..4) {
                if (i == 1) continue;
                if (i == 3) break;
                n += i as i32;
            }
            only_if(true);
            if (false) return 5 / choose(false);
            return n;
        }
    "#;
    let braced = short
        .replace("return 10;", "{ return 10; }")
        .replace("return;", "{ return; }")
        .replace("continue;", "{ continue; }")
        .replace("break;", "{ break; }")
        .replace("return 5 / choose(false);", "{ return 5 / choose(false); }");
    assert_eq!(execute(short), Ok(Value::Int(Type::I32, 12)));
    assert_eq!(execute(short), execute(&braced));
}

#[test]
fn unbraced_guards_reject_structural_errors_at_the_trigger() {
    for (body, code, highlight) in [
        ("if (true) if (false) return;", "S0002", "if"),
        ("if (true) f();", "S0002", "f"),
        ("if (true) let v = 0;", "S0002", "let"),
        ("if (true) ;", "S0002", ";"),
        ("if (true) return; else { return; }", "S0002", "else"),
        ("if (true) { return; } else return;", "S0002", "return"),
        (
            "if (true) { return; } else if (false) return;",
            "S0002",
            "return",
        ),
        ("if (true) break;", "S0106", "break"),
        ("if (true) continue;", "S0106", "continue"),
    ] {
        let source = format!("fn f() -> () {{ {body} }}");
        let error = check(&source).err().unwrap();
        assert_eq!(error.code, code, "{body}");
        assert_eq!(
            &source[error.span.start as usize..error.span.end as usize],
            highlight,
            "{body}"
        );
    }
    let missing_terminator = check("fn f() -> () { if (true) return }").err().unwrap();
    assert_eq!(missing_terminator.message, "expected `;`");
}

#[test]
fn borrowed_views_survive_calls_and_forward_without_copying() {
    let source = r#"
        fn inspect(data: &[u32], same: &[u32]) -> u32 = data[0] + same[0];
        fn bump(data: &mut [u32]) -> () {
            let first = inspect(&*data, data);
            data[data.len - 1] += first;
        }
        fn forward(data: &mut [u32]) -> () { bump(data); }
        pub fn main() -> i32 {
            var data: [u32; 2] = [2, 3];
            forward(&mut data);
            assert(data[1] == 7);
            return 0;
        }
    "#;
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 0)));
}

#[test]
fn whole_view_loans_reject_overlaps_and_authority_escalation() {
    let prefix = r#"
        fn both(a: &mut [i32], b: &[i32]) -> i32 = a[0] + b[0];
        fn read(a: &[i32]) -> i32 = a[0];
        fn mutate(a: &mut [i32]) -> i32 {
            a[0] += 1;
            return a[0];
        }
    "#;
    let cases = [
        ("var a = [0]; return both(&mut a, &a);", "S0112"),
        ("var a = [0]; return mutate(&mut a) + a[0];", "S0112"),
        ("var a = [0]; return read(&a) + mutate(&mut a);", "S0112"),
        ("var a = [0]; a[0] = mutate(&mut a); return a[0];", "S0112"),
        ("let a = [0]; return mutate(&mut a);", "S0111"),
        ("var a = [0]; return mutate(a);", "S0111"),
        (
            "var a = [0]; let view = &a; return mutate(&mut a);",
            "S0111",
        ),
        ("let a: [u8; 1] = [0]; return read(&a);", "S0102"),
    ];
    for (body, code) in cases {
        let source = format!("{prefix} pub fn main() -> i32 {{ {body} }}");
        assert_eq!(check(&source).err().unwrap().code, code, "{body}");
    }
    let source = format!("{prefix} fn invalid(a: &[i32]) -> i32 = mutate(a);");
    assert_eq!(check(&source).err().unwrap().code, "S0111");
}

#[test]
fn scoped_view_iteration_preserves_permissions_and_loop_flow() {
    let source = r#"
        fn count(data: &[u8]) -> u8 {
            var count: u8 = 0;
            for (value in data) {
                if (value == 1) continue;
                count += value;
            }
            return count;
        }
        fn bump(data: &mut [u8]) -> () {
            for (&mut value in data) {
                if (*value == 2) break;
                *value += 1;
            }
        }
        pub fn main() -> i32 {
            var a: [u8; 4] = [0, 1, 2, 3];
            bump(&mut a);
            return count(&a) as i32;
        }
    "#;
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 7)));
    for (source, code) in [
        (
            "fn f(data: &mut [i32]) -> () { for (&mut value in data) { *value = data[0]; } }",
            "S0112",
        ),
        (
            "fn f(data: &[i32]) -> () { for (&mut value in data) {*value = 2;} }",
            "S0111",
        ),
        (
            "fn f(data: &mut [i32]) -> () { for (value in data) { data[0] = value; } }",
            "S0104",
        ),
        (
            "fn f(data: &mut [i32]) -> () { for (&mut value in data) { let a = value; } }",
            "S0004",
        ),
    ] {
        assert_eq!(check(source).err().unwrap().code, code, "{source}");
    }
}

#[test]
fn fixed_array_authoring_forms_keep_types_and_values() {
    let explicit = include_str!("../../../benchmarks/authoring/array-explicit.sg");
    let concise = include_str!("../../../benchmarks/authoring/array-context.sg");
    assert_eq!(execute(explicit), Ok(Value::Int(Type::I32, 0)));
    assert_eq!(execute(concise), execute(explicit));
    assert_eq!(
        execute(
            "pub fn main() -> i32 { let a: [u8; _] = []; let b = [1u8; 0]; assert(a == b); return 0; }"
        ),
        Ok(Value::Int(Type::I32, 0))
    );
    for (source, code) in [
        ("fn f() -> () { let a: [u8; 2] = [1; 3]; }", "S0110"),
        ("fn f() -> () { let a: [u8; _] = [1u16; 2]; }", "S0102"),
        ("fn f() -> () { let a = [0u64; 4294967295]; }", "S0003"),
        (
            "fn f() -> () { let a = [1; 2]; let b = [1; 1]; assert(a == b); }",
            "S0102",
        ),
        (
            "fn f() -> () { var a = [1; 2]; for (x in a) { a[0] = x; } }",
            "S0104",
        ),
        (
            "fn f() -> () { var a = [1; 2]; for (&mut x in a) { *x = a[0]; } }",
            "S0112",
        ),
    ] {
        assert_eq!(check(source).err().unwrap().code, code, "{source}");
    }
}

#[test]
fn range_types_come_from_bounds_or_consistent_integer_uses() {
    assert_eq!(
        execute(include_str!(
            "../../../benchmarks/authoring/range-context.sg"
        )),
        execute(include_str!(
            "../../../benchmarks/authoring/range-explicit.sg"
        ))
    );
    let source = r#"
        fn identity(x: i16) -> i16 = x;
        pub fn main() -> i32 {
            var total: i16 = 0;
            for (i in -2..3) {
                let alias = i;
                { let i = true; assert(i); }
                total += identity(alias + 1);
            }
            return total as i32;
        }
    "#;
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 5)));
    let conflict = "fn a(x: u8) -> () {} fn b(x: i16) -> () {} fn f() -> () { for (i in 0..4) { a(i); b(i); } }";
    assert_eq!(check(conflict).err().unwrap().code, "S0113");
    let typed = "fn a(x: u8) -> () {} fn f(end: i32) -> () { for (i in 0..end) { a(i); } }";
    assert_eq!(check(typed).err().unwrap().code, "S0102");
}

#[test]
fn enum_context_uses_nominal_identity_and_checks_payload_arity() {
    assert_eq!(
        execute(include_str!(
            "../../../benchmarks/authoring/enum-context.sg"
        )),
        execute(include_str!(
            "../../../benchmarks/authoring/enum-explicit.sg"
        ))
    );
    let cases = [
        (
            "enum A { None } fn f() -> () { let value = .None; }",
            "S0120",
        ),
        (
            "enum A { None } enum B { Other } fn f() -> A = .Other;",
            "S0121",
        ),
        (
            "enum A { None } enum B { None } fn f() -> B = A::None;",
            "S0102",
        ),
        ("enum A { Some(u32) } fn f() -> A = .Some;", "S0105"),
        ("enum A { None } fn f() -> A = .None(1);", "S0105"),
        ("enum A { Next(A) } fn f() -> () {}", "S0004"),
        ("enum A { Next(Option<A>) }", "S0004"),
        ("enum A { None, None }", "S0101"),
    ];
    for (source, code) in cases {
        assert_eq!(check(source).err().unwrap().code, code, "{source}");
    }
}

#[test]
fn match_patterns_are_nominal_exhaustive_and_bind_payloads() {
    let ok = r#"
        fn choose(status: Option<u8>) -> u8 = match (status) { .None => 0, .Some(v) => v };
        pub fn main() -> i32 = choose(.Some(12)) as i32;
    "#;
    assert_eq!(execute(ok), Ok(Value::Int(Type::I32, 12)));
    for (body, code) in [
        ("match (arg) { .None => 0 }", "S0122"),
        (
            "match (arg) { .None => 0, .None => 1, .Some(v) => v }",
            "S0122",
        ),
        ("match (arg) { .None => 0, .Some => 1 }", "S0122"),
        ("match (arg) { .None => 0, _ => 1, .Some(v) => v }", "S0122"),
        ("match (arg) { .None => 0, Fault::Some(v) => v }", "S0122"),
        ("match (arg) { .None => 0, .Some(_) => v }", "S0100"),
    ] {
        let source = format!("fn f(arg: Option<u8>) -> u8 = {body};");
        assert_eq!(check(&source).err().unwrap().code, code, "{body}");
    }
}

#[test]
fn propagation_requires_the_prelude_result_and_exact_error_identity() {
    let common = "enum A { Bad } enum B { Bad } fn a() -> Result<i32, A> = .Err(.Bad);";
    for declaration in [
        "fn f() -> i32 = a()?;",
        "fn f() -> Result<i32, B> = .Ok(a()?);",
        "fn f() -> Result<i32, A> { let x: Option<i32> = .None; return .Ok(x?); }",
    ] {
        let source = format!("{common} {declaration}");
        assert_eq!(
            segel_frontend::check(&source)
                .err()
                .expect("must reject")
                .code,
            "S0123"
        );
    }
}

#[test]
fn integer_literal_radices_share_checked_type_and_length_limits() {
    assert_eq!(
        execute(
            "pub fn main() -> i32 { let a: [i8; 0x2] = [-0b1000_0000i8; 0b10]; return (a[1] as i32) + 1_2_8; }"
        ),
        Ok(Value::Int(Type::I32, 0))
    );
    for (literal, code) in [
        ("0x", "S0001"),
        ("0b", "S0001"),
        ("0b_1", "S0001"),
        ("0b12", "S0001"),
        ("0b1_0000_0000u8", "S0103"),
        ("0x_12", "S0001"),
        ("0x5__6", "S0001"),
        ("0x5_u32", "S0001"),
        ("1_", "S0001"),
        ("0X11", "S0001"),
        ("0x1_0000_0000_0000_0000u64", "S0103"),
        ("0x100u8", "S0103"),
    ] {
        let input = format!("fn f() -> () {{ let n = {literal}; }}");
        assert_eq!(check(&input).err().unwrap().code, code, "{literal}");
    }
}

#[test]
fn rejects_excessive_else_if_nesting() {
    let branches = "else if (false) {} ".repeat(129);
    let source = format!("fn f() -> () {{ if (false) {{}} {branches} }}");
    assert_eq!(check(&source).err().unwrap().code, "S0003");
}

#[test]
fn rejects_dynamic_invalid_and_signed_bit_fields() {
    for (source, code) in [
        (
            "fn f(x: u16, n: usize) -> u16 = core::extract_bits(x, n, 1);",
            "S0205",
        ),
        (
            "fn f(x: u16) -> u16 = core::extract_bits(x, 16, 1);",
            "S0205",
        ),
        (
            "fn f(x: u16) -> u16 = core::extract_bits(x, 0, 0);",
            "S0205",
        ),
        (
            "fn f(x: u64) -> u64 = core::insert_bits(x, x, 1, 64);",
            "S0205",
        ),
        (
            "fn f(x: i16) -> i16 = core::extract_bits(x, 0, 1);",
            "S0102",
        ),
        (
            "fn f(x: u16, y: u32) -> u16 = core::insert_bits(x, y, 0, 1);",
            "S0102",
        ),
    ] {
        assert_eq!(
            segel_frontend::check(source).err().unwrap().code,
            code,
            "{source}"
        );
    }
}

#[test]
fn struct_rules_reject_partial_construction_cycles_and_conflicting_writes() {
    for (source, code) in [
        ("record Sample { first: u32 }", "S0004"),
        ("struct Sample { first: u32, first: bool }", "S0125"),
        ("struct Sample { value: Sample }", "S0125"),
        ("struct A { value: B } struct B { value: A }", "S0125"),
        ("struct A { x: u32 } fn f() -> A = A {};", "S0125"),
        ("struct A { x: u32 } fn f() -> A = A {x: 1, x: 2};", "S0125"),
        ("struct A { x: u32 } fn f() -> A = A {z: 1};", "S0125"),
        ("struct A { x: u32 } fn f(p: A) -> u32 = p.z;", "S0125"),
        ("struct A { x: u32 } fn f(p: A) -> () { p.x = 2; }", "S0104"),
        (
            "struct A { x: u32 } fn f(p: &[A]) -> () { p[0].x = 2; }",
            "S0104",
        ),
        (
            r#"
            struct A { x: u32 }
            fn reset(p: &mut [A]) -> u32 { p[0].x = 0; return 1; }
            fn f(p: &mut [A]) -> () { p[0].x = reset(p); }
        "#,
            "S0112",
        ),
    ] {
        assert_eq!(
            segel_frontend::check(source).err().unwrap().code,
            code,
            "{source}"
        );
    }
    let mut deep = "struct Leaf {}".to_owned();
    let mut member = "Leaf".to_owned();
    for i in 0..35 {
        let name = format!("Level{i}");
        deep.push_str(&format!(" struct {name} {{ inner: {member} }}"));
        member = name;
    }
    assert_eq!(segel_frontend::check(&deep).err().unwrap().code, "S0125");
}

#[test]
fn project_resolves_imports_and_interns_shared_enum_applications() {
    use segel_frontend::{ProjectSource, check_project};
    let units = [
        ProjectSource {
            module: "app",
            source: r#"
            use wire::Problem;
            use wire::read;
            fn echo() -> Result<u16, Problem> = read();
            pub fn main() -> i32 = match (echo()) {
                .Ok(value) => value as i32,
                .Err(_) => 1,
            };
        "#,
        },
        ProjectSource {
            module: "wire",
            source: r#"
            pub enum Problem { Truncated }
            pub fn read() -> Result<u16, Problem> = .Ok(42);
            pub fn main() -> u16 = 19;
        "#,
        },
    ];
    let module = check_project(&units, "app").unwrap();
    assert_eq!(module.program().enums.len(), 2);
    assert!(
        module
            .symbols()
            .iter()
            .any(|symbol| symbol.name == "wire::main")
    );
    assert_eq!(
        evaluate(
            module.program(),
            module.entry().unwrap(),
            &[],
            Limits::default()
        ),
        Ok(Value::Int(Type::I32, 42))
    );
}

#[test]
fn project_rejects_private_unknown_and_conflicting_imports() {
    use segel_frontend::{ProjectSource, check_project};
    let provider = ProjectSource {
        module: "wire",
        source: "fn private() -> i32 = 1; pub fn read() -> i32 = 2;",
    };
    for consumer in [
        "use wire::private; pub fn main() -> i32 = 0;",
        "use absent::read; pub fn main() -> i32 = 0;",
        "use wire::read; fn read() -> i32 = 3; pub fn main() -> i32 = read();",
    ] {
        let units = [
            ProjectSource {
                module: "wire",
                source: provider.source,
            },
            ProjectSource {
                module: "app",
                source: consumer,
            },
        ];
        let failure = check_project(&units, "app").err().unwrap();
        assert_eq!(failure.code, "S0130");
        assert!(failure.span.start > provider.source.len() as u32);
    }
}

#[test]
fn typed_byte_access_rejects_invalid_types_and_conflicting_loans() {
    for (source, code) in [
        (
            "fn f(a: &[u16]) -> u16 = core::load_le::<u16>(a, 0);",
            "S0131",
        ),
        (
            "fn f(a: &[u8]) -> usize = core::load_be::<usize>(a, 0);",
            "S0131",
        ),
        (
            "fn f(a: &[u8]) -> () { let word = core::load_le(a, 0); }",
            "S0131",
        ),
        (
            "fn f(a: &mut [u8]) -> () { core::store_be(a, 0, 1u8); }",
            "S0131",
        ),
        (
            "fn f(a: &[u8]) -> () { core::store_be::<u16>(a, 0, 1); }",
            "S0104",
        ),
        (
            "fn f(a: &mut [u8]) -> () = core::store_le::<u16>(a, 0, 1);",
            "S0131",
        ),
        (
            r#"
            fn write(a: &mut [u8]) -> u16 { a[0] = 1; return 2; }
            fn f(a: &mut [u8]) -> () { core::store_be::<u16>(a, 0, write(a)); }
        "#,
            "S0112",
        ),
    ] {
        assert_eq!(
            segel_frontend::check(source).err().unwrap().code,
            code,
            "{source}"
        );
    }
}

#[test]
fn endian_word_access_infers_width_and_preserves_sign_bits() {
    let source = r#"
        fn read(bytes: &[u8]) -> i32 = core::load_be(bytes, 1);
        fn main() -> i32 {
            var bytes = [0u8; 6];
            let original = -1234i32;
            core::store_be(bytes, 1, original);
            assert(bytes[1] == 255);
            assert(bytes[3] == 251);
            assert(bytes[4] == 46);
            return read(&bytes);
        }
    "#;
    assert_eq!(
        execute(source),
        Ok(Value::Int(Type::I32, (-1234i32) as u32 as u64))
    );
}

#[test]
fn ranged_borrows_check_bounds_types_permissions_and_root_loans() {
    let functions = r#"
        fn len(a: &[u8]) -> usize = a.len;
        fn len_mut(a: &mut [u8]) -> usize = a.len;
        fn two(a: &mut [u8], b: &[u8]) -> usize = a.len + b.len;
        fn touch(a: &mut [u8]) -> usize { a[0] = 1; return 1; }
    "#;
    for (body, code) in [
        ("len(&a[false..1])", "S0102"),
        ("len(&a[0..1i32])", "S0102"),
        ("len(&a[false..])", "S0102"),
        ("len(&a[..1i32])", "S0102"),
        ("len_mut(&a[0..1])", "S0111"),
        ("two(&mut a[0..1], &a[1..2])", "S0112"),
        ("two(&mut a[..1], &a[1..])", "S0112"),
        ("two(&mut a[0..1], &a[0..touch(&mut a)])", "S0112"),
    ] {
        let source =
            format!("{functions} fn check() -> usize {{ var a = [0u8; 2]; return {body}; }}");
        assert_eq!(
            segel_frontend::check(&source).err().unwrap().code,
            code,
            "{body}"
        );
    }
    let source = format!("{functions} fn check(a: &[u8]) -> usize = len_mut(&mut *a[0..1]);");
    assert_eq!(segel_frontend::check(&source).err().unwrap().code, "S0111");
    for (signature, expression, code) in [
        ("a: &[u8]", "len_mut(&mut a[0..1])", "S0111"),
        ("a: &mut [u8]", "two(&mut a[0..1], &a[1..2])", "S0112"),
    ] {
        let source = format!("{functions} fn check({signature}) -> usize = {expression};");
        assert_eq!(check(&source).err().unwrap().code, code);
    }
}

#[test]
fn scoped_tail_values_require_a_function_tail_and_length_calls_require_a_slice() {
    for (source, code) in [
        (
            "fn f() -> i32 { let a = b\"A\"; with &a as part { part.len() as i32 } return 0; }",
            "S0002",
        ),
        (
            "fn f() -> i32 { let a = b\"A\"; if true { with &a as part { part.len() as i32 } } return 0; }",
            "S0002",
        ),
        (
            "fn f() -> usize { let a = b\"A\"; return a.len(0); }",
            "S0002",
        ),
        (
            "struct Count { len: usize } fn f(value: Count) -> usize = value.len();",
            "S0102",
        ),
    ] {
        let diagnostic = segel_frontend::check(source).err().unwrap();
        assert_eq!(diagnostic.code, code, "{source}: {diagnostic:?}");
    }
}

#[test]
fn named_slice_loans_last_to_the_end_of_their_lexical_block() {
    for (body, code) in [
        ("let part = &a[..]; a[0] = 1;", "S0104"),
        ("let part = &mut a[..]; sink(&a);", "S0112"),
        ("let part = &a[..]; let next = &mut a[..];", "S0111"),
        ("let part: &[u16] = &a[..];", "S0102"),
        ("let part: &mut [u8] = &a[..];", "S0111"),
        ("var part = &mut a[..];", "S0111"),
        ("{ let part = &a[..]; } sink(part);", "S0100"),
    ] {
        let source = format!(
            "fn sink(data: &[u8]) -> () {{}} fn check() -> () {{ var a = b\"AB\"; {body} }}"
        );
        let diagnostic = segel_frontend::check(&source).err().unwrap();
        assert_eq!(diagnostic.code, code, "{body}: {diagnostic:?}");
    }
    let bindings: String = (0..129)
        .map(|index| format!("let slice{index} = &a;\n"))
        .collect();
    let source = format!("fn check() -> () {{ let a = b\"A\"; {bindings} }}");
    assert_eq!(segel_frontend::check(&source).err().unwrap().code, "S0003");
}

#[test]
fn scoped_borrows_suspend_the_parent_and_cannot_escape() {
    for (body, code) in [
        ("with &mut a[..] as part { a[0] = 1; }", "S0112"),
        ("with &a[..] as part { a[0] = 1; }", "S0104"),
        ("with &a[..] as part {} sink(part);", "S0100"),
        (
            "with &a[..] as part { with &mut part[..] as nested {} }",
            "S0111",
        ),
        ("with &mut a[..] as part { free(a); }", "S0112"),
        ("with &mut a[..] as part { free(part); }", "S0114"),
    ] {
        let source = format!(
            "fn sink(data: &[u8]) -> () {{}} fn check() -> () {{ with core::alloc(2) as a {{ {body} }} }}"
        );
        let diagnostic = segel_frontend::check(&source).err().unwrap();
        assert_eq!(diagnostic.code, code, "{body}: {diagnostic:?}");
    }
}

#[test]
fn split_views_cannot_escape_or_access_the_suspended_parent() {
    for (setup, split, body, after, code) in [
        (
            "var storage = b\"AB\";",
            "&mut storage, 1",
            "storage[0] = 1;",
            "",
            "S0112",
        ),
        (
            "var storage = b\"AB\";",
            "&mut storage, 1",
            "",
            "assert(left.len == 1);",
            "S0100",
        ),
        ("let storage = b\"AB\";", "&mut storage, 1", "", "", "S0111"),
        (
            "var storage = b\"AB\";",
            "&mut storage, false",
            "",
            "",
            "S0102",
        ),
    ] {
        let source = format!(
            "fn main() -> i32 {{ {setup} with core::split_at_mut({split}) as (left, right) {{ {body} }} {after} return 0; }}"
        );
        assert_eq!(
            segel_frontend::check(&source).err().unwrap().code,
            code,
            "{source}"
        );
    }
    let duplicate = "fn main() -> i32 { var a = [0u8; 1]; with core::split_at_mut(&mut a, 0) as (b, b) {} return 0; }";
    assert_eq!(
        segel_frontend::check(duplicate).err().unwrap().code,
        "S0101"
    );
}

#[test]
fn alloc_free_checks_view_ownership_and_frees_on_exit() {
    let accepted = [
        "fn main() -> i32 { with core::alloc(8) as buf { buf[0] = 42; return buf[0] as i32; } return 0; }",
        "fn main() -> i32 { with core::alloc(0) as buf { } return 0; }",
        "fn main() -> i32 { with core::alloc(16) as buf { buf[15] = 255; } return 0; }",
    ];
    for source in accepted {
        assert!(segel_frontend::check(source).is_ok(), "{source}");
    }

    let rejected = [(
        "fn main() -> i32 { var x = 5; free(x); return 0; }",
        "S0114",
    )];
    for (source, code) in rejected {
        assert_eq!(
            segel_frontend::check(source).err().unwrap().code,
            code,
            "{source}"
        );
    }
}

#[test]
fn noncopy_struct_rejects_copy_and_use_after_move() {
    // Non-copyable struct declaration is accepted.
    assert!(segel_frontend::check(
        "struct noncopy Node { next: u32 } fn main() -> i32 { var n = Node { next: 0 }; return 0; }"
    ).is_ok());

    // Copyable struct (default) can be copied.
    assert!(segel_frontend::check(
        "struct Node { next: u32 } fn main() -> i32 { var a = Node { next: 0 }; var b = a; return 0; }"
    ).is_ok());

    // Moving a non-copyable struct into another local is accepted.
    assert!(segel_frontend::check(
        "struct noncopy Node { next: u32 } fn main() -> i32 { var a = Node { next: 0 }; var b = a; return b.next as i32; }"
    ).is_ok());

    // Using a moved non-copyable local is rejected.
    assert_eq!(
        segel_frontend::check(
            "struct noncopy Node { next: u32 } fn main() -> i32 { var a = Node { next: 0 }; var b = a; return a.next as i32; }"
        )
        .err()
        .unwrap()
        .code,
        "S0115"
    );

    // Passing a non-copyable local to a function moves it.
    assert_eq!(
        segel_frontend::check(
            "struct noncopy Node { next: u32 } fn take(n: Node) -> i32 = 0; fn main() -> i32 { var a = Node { next: 0 }; take(a); return a.next as i32; }"
        )
        .err()
        .unwrap()
        .code,
        "S0115"
    );
}

#[test]
fn byte_strings_reject_invalid_bytes_escapes_types_and_lengths() {
    for (initializer, code) in [
        (r#": [u8; 2] = b"A";"#, "S0110"),
        (r#": [u16; _] = b"A";"#, "S0102"),
        (r#": u8 = b"A";"#, "S0102"),
        (r#"= b"\q";"#, "S0001"),
        (r#"= b"\x0";"#, "S0001"),
        (r#"= b"\x0z";"#, "S0001"),
        (r#"= b"é";"#, "S0001"),
        ("= b\"line\nbreak\";", "S0001"),
        ("= b\"unterminated", "S0001"),
    ] {
        let source = format!("fn f() -> () {{ let value {initializer} }}");
        assert_eq!(
            segel_frontend::check(&source).err().unwrap().code,
            code,
            "{source}"
        );
    }
}

#[test]
fn byte_literal_slice_arguments_require_shared_bytes_within_frame_limits() {
    for (parameter, code) in [("&mut [u8]", "S0111"), ("&[u16]", "S0102")] {
        let source =
            format!(r#"fn take(data: {parameter}) -> () {{}} fn f() -> () {{ take(b"a"); }}"#);
        let diagnostic = segel_frontend::check(&source).err().unwrap();
        assert_eq!(diagnostic.code, code);
    }
    let large = "a".repeat(65_536);
    let source = format!(
        r#"
        fn take(data: &[u8]) -> () {{}}
        fn f() -> () {{ take(b"{large}"); take(b""); }}
    "#
    );
    assert_eq!(segel_frontend::check(&source).err().unwrap().code, "S0003");
}

#[test]
fn a_byte_literal_produces_exactly_one_u8() {
    for literal in [r"b''", r"b'aa'", r"b'\x1'", r"b'\q'", "b'é'", "b'\\"] {
        let diagnostic = segel_frontend::check(&format!("fn f() -> u8 = {literal};"))
            .err()
            .unwrap();
        assert_eq!(diagnostic.code, "S0001", "{literal}");
    }
    assert_eq!(
        execute("fn main() -> i32 = b'A';"),
        Ok(Value::Int(Type::I32, 65))
    );
    let diagnostic = segel_frontend::check("fn f() -> u16 = b'A' + 1u16;")
        .err()
        .unwrap();
    assert_eq!(diagnostic.code, "S0102");
}

#[test]
fn explicit_casts_check_integer_widths_at_the_conversion_site() {
    for (expression, code) in [
        ("core::trunc_cast::<u64>(1u32)", "S0132"),
        ("core::trunc_cast::<u32>(-1i32)", "S0132"),
        ("core::bit_cast::<u8>(-1i16)", "S0132"),
        ("core::bit_cast::<usize>(1u8)", "S0132"),
        ("core::bit_cast::<u8>(true)", "S0102"),
        ("core::trunc_cast::<bool>(1u16)", "S0102"),
    ] {
        let source = format!("fn f() -> () {{ let value = {expression}; }}");
        let diagnostic = segel_frontend::check(&source).err().unwrap();
        assert_eq!(diagnostic.code, code, "{source}");
        assert_eq!(diagnostic.span.start as usize, source.find("core").unwrap());
    }
}

#[test]
fn hosted_streams_check_manifest_authority_effects_and_exclusive_loans() {
    use segel_core::Stream;
    use segel_frontend::{ProjectSource, check_project_with_streams};

    let check = |source: &str, streams: &[Stream]| {
        check_project_with_streams(
            &[ProjectSource {
                module: "app",
                source,
            }],
            "app",
            streams,
        )
    };
    let grants = [Stream::Stdin, Stream::Stdout];
    let main =
        "fn main(input: &mut host::Reader, output: &mut host::Writer) -> i32 effects(io) = 0;";
    assert!(check(main, &grants).is_ok());
    for (source, streams, code) in [
        (main.to_owned(), &[][..], "S0133"),
        (main.to_owned(), &grants[..1], "S0133"),
        (
            main.to_owned(),
            &[Stream::Stdin, Stream::Stdin][..],
            "S0133",
        ),
        ("fn main() -> i32 = 0;".into(), &grants[..], "S0133"),
        (
            format!("{main} fn duplicate(x: &mut host::Reader, y: &mut host::Reader) -> i32 = 0;"),
            &grants[..],
            "S0133",
        ),
        (
            format!(
                "{main} fn f() -> Result<usize, host::IoError> effects(io) {{ let b = b\"a\"; return host::write(1, &b); }}"
            ),
            &grants[..],
            "S0133",
        ),
        (
            format!(
                "{main} fn f(input: &mut host::Reader) -> Result<usize, host::IoError> effects(io) {{ let b = b\"a\"; return host::write(input, &b); }}"
            ),
            &grants[..],
            "S0133",
        ),
        (
            format!(
                "{main} fn f(output: &mut host::Writer) -> Result<usize, host::IoError> {{ let b = b\"a\"; return host::write(output, &b); }}"
            ),
            &grants[..],
            "S0134",
        ),
        (
            format!(
                "{main} fn f(output: &mut host::Writer) -> i32 effects(io) = 1; fn caller(output: &mut host::Writer) -> i32 = f(output);"
            ),
            &grants[..],
            "S0134",
        ),
        (
            format!(
                "{main} fn f(output: &mut host::Writer, n: i32) -> i32 effects(io) = n; fn caller(output: &mut host::Writer) -> i32 effects(io) = f(output, f(output, 1));"
            ),
            &grants[..],
            "S0112",
        ),
        (
            format!(
                "{main} fn f(input: &mut host::Reader) -> Result<usize, host::IoError> effects(io) {{ let b = b\"abc\"; return host::read(input, &mut b); }}"
            ),
            &grants[..],
            "S0111",
        ),
    ] {
        assert_eq!(
            check(&source, streams).err().unwrap().code,
            code,
            "{source}"
        );
    }
}

#[test]
fn boxes_reject_duplicate_transfers_and_unsupported_storage() {
    for (body, code) in [
        (
            "with core::box<u64>(0) as item { core::drop_box(item); core::drop_box(item); }",
            "S0115",
        ),
        (
            "with core::box<u64>(0) as item { with core::open_box(item) as cell {} core::drop_box(item); }",
            "S0115",
        ),
        (
            "with core::box<u64>(0) as item { let array = [item]; }",
            "S0115",
        ),
        ("with core::box<bool>(true) as item { item; }", "S0115"),
        ("with core::box<()>(()) as item {}", "S0114"),
    ] {
        let source = format!("fn f() -> () {{ {body} }}");
        let failure = check(&source).err().unwrap();
        assert_eq!(failure.code, code, "{body}: {failure:?}");
    }
}

#[test]
fn owning_structs_require_whole_moves_and_initialized_fields() {
    for body in [
        "let y = x.payload;",
        "var y = x; y.payload = b;",
        "let y = x; let z = x.tag;",
        "let y = id(x).tag;",
        "let y = Value { payload: make(), tag: 1 }; let z = y.payload;",
        "let y = Value { payload: b, tag: 1 }; core::drop_box(b);",
    ] {
        let source = format!(
            "struct Value {{ payload: Box<u64>, tag: i32 }}
            fn make() -> Box<u64> {{ loop {{}} }}
            fn id(x: Value) -> Value = x;
            fn f(x: Value, b: Box<u64>) -> () {{ {body} }}"
        );
        assert!(check(&source).is_err(), "{body}");
    }
}

#[test]
fn owning_enum_payloads_support_nested_owners_and_require_whole_value_moves() {
    for source in [
        "enum Nested { Owner(Option<Box<u64>>) }",
        "struct Wide { x: u64, y: u64 } enum Mixed { Owner(Box<u64>), Plain(Wide) }",
        "struct Field { owner: Option<Box<u64>> } enum Nested { Owned(Field) }",
    ] {
        check(source).unwrap();
    }
    for source in [
        "struct noncopy Node { value: u64 } enum Owner { Boxed(Box<Node>) }",
        "enum Recursive { Linked(Box<Recursive>), End }",
    ] {
        assert!(check(source).is_err(), "{source}");
    }
    let source = r#"
        fn f(input: Option<Box<u64>>) -> () {
            match input {
                .Some(_) => {},
                .None => {},
            }
            match input {
                .Some(_) => {},
                .None => {},
            }
        }
    "#;
    assert_eq!(check(source).err().unwrap().code, "S0115");
}

#[test]
fn box_loans_reject_escape_and_conflicting_access() {
    for (source, code) in [
        (
            "fn f(input: Box<u64>) -> () { var item = input; with &mut item as cell { core::drop_box(item); } }",
            "S0112",
        ),
        (
            "fn f(item: Box<u64>) -> Box<u64> { let cell = &item; return item; }",
            "S0112",
        ),
        (
            "fn f(input: Box<u64>, other: Box<u64>) -> () { var item = input; let cell = &item; item = other; }",
            "S0112",
        ),
        (
            "fn f(input: Box<u64>) -> () { var item = input; let cell = &item; let writer = &mut item; }",
            "S0112",
        ),
        (
            "fn f(input: Box<u64>) -> () { var item = input; let cell = &mut item; let reader = &item; }",
            "S0112",
        ),
        (
            "fn f(item: Box<u64>) -> () { let cell = &mut item; }",
            "S0104",
        ),
        (
            "fn f(item: Box<u64>) -> () { let cell = &item; cell[0] = 7; }",
            "S0104",
        ),
        (
            "fn f(item: Box<u64>) -> () { let cell = &item; free(cell); }",
            "S0114",
        ),
        (
            "fn f(item: Box<u64>) -> u64 { core::drop_box(item); let cell = &item; return cell[0]; }",
            "S0115",
        ),
        (
            "fn f(item: Box<u64>) -> u64 { with &item as cell {} return cell[0]; }",
            "S0100",
        ),
    ] {
        let failure = check(source).err().unwrap();
        assert_eq!(failure.code, code, "{source}: {failure:?}");
    }
}

#[test]
fn boxes_reject_noncopyable_pointees_in_signatures_and_allocations() {
    for source in [
        "struct noncopy Cell { tag: u8 } fn f(cell: Box<Cell>) -> () {}",
        "struct noncopy Cell { tag: u8 } fn f() -> Box<Cell> { loop {} }",
        "struct noncopy Cell { tag: u8 } fn f() -> () { with core::box<Option<Cell>>(.None) as item {} }",
    ] {
        let failure = check(source).err().unwrap();
        assert_eq!(failure.code, "S0114", "{source}: {failure:?}");
    }
}

#[test]
fn typed_allocations_follow_scoped_ownership_and_require_zeroable_elements() {
    for (source, code) in [
        (
            "struct noncopy Node { id: u64 } fn f() -> () { with core::alloc<Option<Node>>(1) as b {} }",
            "S0114",
        ),
        (
            "struct noncopy Node { id: u64 } enum Entry { Empty, Full(Node) } fn f() -> () { with core::alloc<Entry>(1) as b {} }",
            "S0114",
        ),
        (
            "struct noncopy Node { id: u64 } fn f() -> () { with core::alloc<Node>(1) as b {} }",
            "S0114",
        ),
        (
            "fn f() -> () { with core::alloc<u64>(1) as b { free(b); free(b); } }",
            "S0116",
        ),
        (
            "fn f() -> () { with core::alloc<u64>(1) as b { free(b); b[0] = 1; } }",
            "S0116",
        ),
        (
            "fn f() -> () { with core::alloc<u64>(1) as b { with core::split_at_mut(&mut *b, 1) as (l, r) { b[0] = 1; } } }",
            "S0112",
        ),
        (
            "fn f() -> usize { with core::alloc<u64>(1) as b {} return b.len; }",
            "S0100",
        ),
        (
            "fn f() -> u64 { with core::alloc<u64>(1) as b { return b; } }",
            "S0004",
        ),
    ] {
        assert_eq!(check(source).err().unwrap().code, code, "{source}");
    }
}

#[test]
fn failed_allocations_have_no_buffer_and_merge_outer_owner_state() {
    for (source, code) in [
        (
            "fn f() -> usize { with core::alloc<u64>(1) as b { return b.len; } else { return b.len; } }",
            "S0100",
        ),
        (
            "fn f(n: usize) -> u8 { with core::alloc(1) as b { with core::alloc(n) as inner {} else { free(b); } return b[0]; } }",
            "S0116",
        ),
    ] {
        assert_eq!(check(source).err().unwrap().code, code, "{source}");
    }
}

#[test]
fn scoped_buffer_liveness_tracks_branches_loops_and_loans() {
    for (source, code) in [
        ("fn f(data: &mut [u8]) -> () { free(data); }", "S0114"),
        (
            "fn f() -> () { with core::alloc(8) as b { free(b); free(b); } }",
            "S0116",
        ),
        (
            "fn f(c: bool) -> usize { with core::alloc(8) as b { if (c) { free(b); } return b.len; } }",
            "S0116",
        ),
        (
            "fn f(c: bool) -> () { with core::alloc(8) as b { while (c) { free(b); continue; } } }",
            "S0116",
        ),
        (
            "fn f(c: bool) -> () { with core::alloc(8) as b { while (c) { free(b); break; } b[0] = 1; } }",
            "S0116",
        ),
        (
            "fn f() -> () { with core::alloc(8) as b { with core::split_at_mut(&mut *b, 1) as (l, r) { free(b); } } }",
            "S0112",
        ),
    ] {
        assert_eq!(
            segel_frontend::check(source).err().unwrap().code,
            code,
            "{source}"
        );
    }
    for source in [
        "fn f(c: bool) -> usize { with core::alloc(8) as b { if (c) { free(b); return 0; } return b.len; } }",
        "fn f(c: bool) -> () { with core::alloc(8) as b { if (c) { free(b); } else { free(b); } } }",
        "fn f(c: bool) -> () { while (c) { with core::alloc(8) as b { free(b); } } }",
    ] {
        assert!(segel_frontend::check(source).is_ok(), "{source}");
    }
}

#[test]
fn affine_availability_follows_branches_and_loop_backedges() {
    let header = "
        struct noncopy Node { value: i32 }
        fn take(node: Node) -> i32 = node.value;
    ";
    for source in [
        "fn main() -> i32 { let n = Node { value: 42 }; if n.value == 42 { return take(n); } else { return take(n); } }",
        "fn main() -> i32 { let n = Node { value: 42 }; return if n.value == 42 { take(n) } else { take(n) }; }",
        "fn main() -> i32 { var n = Node { value: 42 }; for i in 0..3 { assert(take(n) == 42); n = Node { value: 42 }; } return take(n); }",
        "fn main() -> i32 { let n = Node { value: 42 }; if n.value == 0 { return take(n); } return n.value; }",
    ] {
        assert_eq!(
            execute(&format!("{header}{source}")),
            Ok(Value::Int(Type::I32, 42)),
            "{source}"
        );
    }
    for source in [
        "fn f(n: Node, condition: bool) -> i32 { if condition { take(n); } return n.value; }",
        "fn f(n: Node) -> () { for i in 0..2 { take(n); } }",
        "fn f(n: Node) -> () { while take(n) == 1 {} }",
        "fn f(n: Node) -> i32 { let a = [n, n]; return a[0].value; }",
        "fn f(n: &[Node]) -> i32 { return n[0].value; }",
        "fn f() -> i32 { var n = Node { value: 1 }; take(n); n.value = 42; return n.value; }",
        "fn f() -> i32 { var n = Node { value: 1 }; n.value = take(n); return n.value; }",
    ] {
        let source = format!("{header}{source}");
        assert_eq!(check(&source).err().unwrap().code, "S0115", "{source}");
    }
}

#[test]
fn nested_affine_structs_transfer_as_whole_values() {
    let header = "
        struct noncopy Item { id: i32 }
        struct Pair { first: Item, second: Item }
        fn consume(p: Pair) -> i32 = p.first.id + p.second.id;
    ";
    for source in [
        "fn f(p: Pair) -> Item = p.first;",
        "fn f(i: Item) -> i32 { let p = Pair { first: i, second: i }; return consume(p); }",
        "fn f(p: Pair) -> i32 { let v = consume(p); return p.second.id + v; }",
        "fn f(i: Item, p: Pair) -> i32 { var updated = p; updated.second = i; return i.id; }",
    ] {
        let source = format!("{header}{source}");
        assert_eq!(check(&source).err().unwrap().code, "S0115", "{source}");
    }
}

#[test]
fn affine_enums_cannot_be_duplicated_or_compared() {
    let header = "
        struct noncopy Item { id: i32 }
        enum Event { Payload(Item), Empty }
        fn take(e: Event) -> i32 = match e { .Payload(i) => i.id, .Empty => 0 };
    ";
    for source in [
        "fn f(e: Event) -> bool = e == .Empty;",
        "fn f(e: Event) -> i32 = take(e) + take(e);",
        "fn f(e: Option<Event>) -> i32 { let other = e; return match e { .Some(v) => take(v), .None => 0 }; }",
        "fn f(i: Item) -> i32 { let e: Event = .Payload(i); return i.id; }",
        "fn f(e: &[Event]) -> i32 = e.len as i32;",
        "fn f() -> i32 { let a: [Event; 2] = [.Empty; 2]; return a.len as i32; }",
    ] {
        let source = format!("{header}{source}");
        assert_eq!(check(&source).err().unwrap().code, "S0115", "{source}");
    }
}

#[test]
fn arrays_charge_the_actual_wide_enum_stride() {
    let source = "struct Pair { left: u64, right: u64 }
                  fn f() -> usize { let values: [Option<Pair>; 2731] = [.None; 2731]; return values.len; }";
    let diagnostic = check(source).err().unwrap();
    assert_eq!(diagnostic.code, "S0003");
}

#[test]
fn mixed_aggregate_storage_rejects_cycles_and_partial_moves() {
    for source in [
        "struct Node { child: Option<Node> }",
        "enum Sum { Data(Product) } struct Product { sum: Sum }",
    ] {
        let diagnostic = check(source).err().unwrap();
        assert!(
            diagnostic.message.contains("recursive"),
            "{source} {diagnostic:?}"
        );
    }
    let source = "
        struct noncopy Ticket { id: u32 }
        struct Row { ticket: Option<Ticket> }
        fn f(row: Row) -> Option<Ticket> = row.ticket;
    ";
    assert_eq!(check(source).err().unwrap().code, "S0115");
}

#[test]
fn noncopy_move_slots_follow_scalar_locals_and_synthetic_loop_bounds() {
    let source = r#"
        struct noncopy Node { value: u32 }
        fn main() -> i32 ensures(result == 0) {
            for (i in 0..2) {
                let first = Node { value: i as u32 };
                let second = first;
                assert(second.value == i as u32);
            }
            return 0;
        }
    "#;
    assert!(segel_frontend::check(source).is_ok());
    let invalid = source.replace("assert(second.value", "assert(first.value");
    assert_eq!(segel_frontend::check(&invalid).err().unwrap().code, "S0115");
}

#[test]
fn boxed_fields_reject_overlapping_loans_and_root_transfers() {
    for (body, code) in [
        ("let a = &mut x.data; let b = &x.data;", "S0112"),
        ("let a = &x.data; let b = &mut x.data;", "S0112"),
        ("let a = &x.data; core::drop_box(x);", "S0112"),
        ("let a = &mut x.data; x = other;", "S0112"),
        ("let a = &x.data; let moved = x;", "S0112"),
        ("let a = &x.count;", "S0111"),
        ("let a = &x.missing;", "S0125"),
        ("let a = &x.data[..];", "S0111"),
        ("let a = &mut other.data;", "S0104"),
    ] {
        let source = format!(
            "struct S {{ count: usize, data: Box<[u8]> }}
            fn f(input: S, other: S) -> () {{ var x = input; {body} }}"
        );
        assert_eq!(check(&source).err().unwrap().code, code, "{body}");
    }
}

#[test]
fn mismatches_distinguish_box_shapes_and_generic_payloads() {
    for (got, expected) in [
        ("Box<u8>", "Box<[u8]>"),
        ("Option<Box<[u8]>>", "Option<Box<u64>>"),
        ("Result<u8, bool>", "Result<u8, i32>"),
    ] {
        let source = format!("fn f(x: {got}) -> {expected} = x;");
        let failure = check(&source).err().unwrap();
        assert_eq!(failure.code, "S0102");
        assert_eq!(failure.message, format!("expected {expected}, found {got}"));
    }
}

#[test]
fn receiver_calls_use_regular_lookup_and_transfer_rules() {
    let functions = "fn add(self: i32, y: i32) -> i32 = self + y;
        fn consume(self: Box<i32>) -> () {}
        fn first(self: &[i32]) -> i32 = self[0];";
    let positive = format!(
        "{functions} pub fn main() -> i32 {{ let data = [40]; let values = &data; return values.first().add(2); }}"
    );
    assert_eq!(execute(&positive), Ok(Value::Int(Type::I32, 42)));
    for (body, code) in [
        ("x.consume(); x.consume();", "S0115"),
        ("x.consume(1);", "S0105"),
        ("x.unknown();", "S0100"),
        ("let y = x.add(2);", "S0102"),
        ("let v = &x; x.consume();", "S0112"),
    ] {
        let source = format!("{functions} fn f(x: Box<i32>) -> () {{ {body} }}");
        assert_eq!(check(&source).err().unwrap().code, code, "{body}");
    }
}

#[test]
fn generic_bodies_are_checked_even_without_a_concrete_caller() {
    for (source, code) in [
        ("fn bad<T>(a:T)->T = a + a;", "S0102"),
        ("fn forge<T>()->T=T{};", "S0125"),
        (
            "fn id<T>(a:T)->T=a; fn main()->i32 { let x=T{};return 1; }",
            "S0125",
        ),
        ("fn id<T>(a:T)->T=a; fn main()->i32=id(1);", "S0135"),
        (
            "fn bad<T>(a:T)->T { let used=a; return a; } fn main()->i32=bad::<i32>(1);",
            "S0115",
        ),
        ("fn bad<T,T>(x:T)->T=x;", "S0135"),
        ("fn main<T>()->i32=1;", "S0135"),
        (
            "fn f<T>(x:T)->T=x; fn g()->bool=f::<bool, i32>(true);",
            "S0135",
        ),
        ("fn f<T>(x:T)->T=x; fn g()->i32=f::<bool>(true);", "S0102"),
        (
            "fn f<T:copy>(x:T)->T=x; fn g<U>(x:U)->U=f::<U>(x);",
            "S0135",
        ),
        (
            "fn f<T:copy>(x:T)->T=x; fn g(x:Box<i32>)->Box<i32>=f::<Box<i32>>(x);",
            "S0135",
        ),
        (
            "struct noncopy Ticket { x:i32 } fn f<T:copy>(x:T)->T=x; fn g(x:Ticket)->Ticket=f::<Ticket>(x);",
            "S0135",
        ),
        (
            "fn grow<T>(x:T)->i32 = grow::<Option<T>>(.Some(x));",
            "S0135",
        ),
    ] {
        let err = check(source)
            .err()
            .unwrap_or_else(|| panic!("accepted {source}"));
        assert_eq!(err.code, code, "{source}: {err:?}");
    }
}

#[test]
fn generic_recursion_deduplicates_and_discards_validation_layouts() {
    let source = "
        fn unused<T>(x:T)->Option<T> = .Some(x);
        fn a<T>(x:T, n:i32)->T { if n == 0 {return x;} return b::<T>(x,n-1); }
        fn b<U>(x:U,n:i32)->U = a::<U>(x,n);
        fn main()->i32 = a::<i32>(40,3) + b::<i32>(2,4);";
    let module = check(source).unwrap();
    assert_eq!(module.symbols().len(), 3);
    assert!(module.program().structs.is_empty());
    assert!(module.program().enums.is_empty());
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 42)));
}

#[test]
fn imported_generics_resolve_in_their_defining_module() {
    use segel_frontend::{ProjectSource, check_project};
    for public in ["", "pub "] {
        let app = ProjectSource {
            module: "app",
            source: "use lib::id; fn main()->i32=id::<i32>(42);",
        };
        let source = format!("{public}fn id<T>(x:T)->T=local::<T>(x); fn local<T>(x:T)->T=x;");
        let lib = ProjectSource {
            module: "lib",
            source: &source,
        };
        let result = check_project(&[app, lib], "app");
        if public.is_empty() {
            assert!(result.is_err());
        } else {
            let module = result.unwrap();
            assert_eq!(
                evaluate(
                    module.program(),
                    module.entry().unwrap(),
                    &[],
                    Limits::default()
                ),
                Ok(Value::Int(Type::I32, 42))
            );
        }
    }
}

#[test]
fn generic_nominals_reject_invalid_templates_and_instances() {
    for (source, code) in [
        ("struct Bad<T> { field: Unknown }", "S0004"),
        ("struct Bad<T> { field: Bad<T> }", "S0125"),
        ("enum Cycle<T> { Data(Cycle<T>) }", "S0004"),
        ("struct Bad<T> { field: Box<T> }", "S0115"),
        (
            "struct Item<T:copy> { value:T } fn take(x:Item<Box<i32>>)->i32=1;",
            "S0135",
        ),
        (
            "struct Pair<A,B> { x:A,y:B } fn get(p:Pair<i32>)->i32=p.x;",
            "S0135",
        ),
        (
            "struct Cell<T> { x:T } fn get()->Cell<bool>=Cell::<i32>{x:1};",
            "S0102",
        ),
        (
            "struct Cell<T> { x:T } fn get()->Cell<i32>=Cell::<i32>{};",
            "S0125",
        ),
        (
            "enum Maybe<T> { Some(T), None } fn bad(x:Maybe<bool>)->Maybe<i32>=x;",
            "S0102",
        ),
        (
            "struct Cell<T> { x:T } fn bad(x:Cell<Box<i32>>)->Cell<Box<i32>> { let y=x;return x; }",
            "S0115",
        ),
        (
            "enum E<T> { A(T), B } fn bad(x:E<i32>)->i32 = match x { .A(y)=>y };",
            "S0122",
        ),
    ] {
        let err = check(source)
            .err()
            .unwrap_or_else(|| panic!("accepted {source}"));
        assert_eq!(err.code, code, "{source}: {err:?}");
    }
}

#[test]
fn generic_nominals_share_prelude_ids_and_keep_module_identity() {
    use segel_frontend::{ProjectSource, check_project};
    let source = "
        struct Cell<T> { item:T }
        enum Outer<T> { Value(T), Missing }
        fn read(x:Cell<i32>)->i32 = x.item;
        fn call<T>(x:Cell<i32>, extra:T)->i32=read(x);
        fn main()->i32 {
            let outer:Outer<Option<Cell<i32>>> = .Value(.Some(Cell::<i32>{item:42}));
            let inner = match outer { .Value(opt)=>opt, .Missing=>.None };
            return match inner { .Some(x)=>call::<bool>(x,true), .None=>0 };
        }";
    let module = check(source).unwrap();
    assert_eq!(module.program().structs.len(), 1);
    assert_eq!(module.program().enums.len(), 2);
    assert!(module.named_type("Outer<Option<Cell<i32>>>").is_some());
    assert_eq!(execute(source), Ok(Value::Int(Type::I32, 42)));

    let a = "pub struct Cell<T> { x:T } pub fn make()->Cell<i32>=Cell::<i32>{x:42};";
    let b = "pub struct Cell<T> { x:T } pub fn read(x:Cell<i32>)->i32=x.x;";
    for app in [
        "use a::make; use b::read; fn main()->i32=read(make());",
        "use a::Cell; use b::Cell; fn main()->i32=0;",
        "use a::make; fn main()->i32=Cell::<i32>{x:42}.x;",
    ] {
        let units = [
            ProjectSource {
                module: "a",
                source: a,
            },
            ProjectSource {
                module: "b",
                source: b,
            },
            ProjectSource {
                module: "app",
                source: app,
            },
        ];
        assert!(check_project(&units, "app").is_err(), "{app}");
    }
}

#[test]
fn generic_type_context_omits_ambiguous_private_arguments() {
    use segel_frontend::{ProjectSource, check_project};
    let caller = "use lib::wrap; struct X { value:i32 } fn f()->i32 {let p=wrap::<X>(X{value:42});return p.item.value;}";
    let sources = [
        ProjectSource {
            module: "a",
            source: caller,
        },
        ProjectSource {
            module: "b",
            source: caller,
        },
        ProjectSource {
            module: "lib",
            source: "pub struct Cell<T>{item:T} pub fn wrap<T>(x:T)->Cell<T>=Cell::<T>{item:x};",
        },
    ];
    let module = check_project(&sources, "a").unwrap();
    assert!(module.named_type("lib::Cell<X>").is_none());
    assert_eq!(module.program().structs.len(), 4);
}

#[test]
fn removing_the_last_generic_literal_requires_a_layout_refresh() {
    use segel_frontend::BodyCandidate;
    let mut module =
        check("struct Cell<T>{x:T} fn f()->i32 {let a=Cell::<i32>{x:1};return a.x;}").unwrap();
    let declaration_start = module.symbols()[0].declaration_start;
    let changes = module
        .recheck_bodies(&[BodyCandidate {
            index: 0,
            declaration_start,
            source: "fn f()->i32 {return 1;}",
        }])
        .unwrap();
    assert!(changes.is_none());
}

#[test]
fn updating_methods_require_a_mutable_named_exact_receiver() {
    let methods = "fn bump(mut self:i32)->i32 = self+1; fn plain(self:i32)->i32=self+1;";
    let source = format!(
        "{methods} fn main()->i32 {{var x=40; x.plain(); bump(x); x.bump(); let y=x.bump(); assert(x==41);return y;}}"
    );
    assert_eq!(execute(&source), Ok(Value::Int(Type::I32, 42)));
    for (body, code) in [
        ("let x=1; x.bump();", "S0104"),
        ("var x:i16=1; x.bump();", "S0136"),
        ("var x=1; x.bump().bump();", "S0136"),
        ("var x=1; x.bump(2);", "S0105"),
    ] {
        let error = check(&format!("{methods} fn f()->() {{ {body} }}"))
            .err()
            .unwrap();
        assert_eq!(error.code, code, "{body}");
    }
    for (source, code) in [
        ("fn bad(mut self:i32)->bool=true;", "S0136"),
        ("fn bad(mut self:&[i32])->i32=self[0];", "S0136"),
        ("fn bad<T>(mut self:T)->i32=0;", "S0136"),
        (
            "fn id(mut self:Box<i32>)->Box<i32>=self; fn f(a:Box<i32>)->() {var x=a; let data=&x; x.id();}",
            "S0112",
        ),
        (
            "fn id(mut self:Box<i32>)->Box<i32>=self; fn f(a:Box<i32>)->() {var x=a; id(x);}",
            "S0115",
        ),
        (
            "fn id(mut self:Box<i32>)->Box<i32>=self; fn f(a:Box<i32>)->() {var x=a; let y=x; x.id();}",
            "S0115",
        ),
    ] {
        let error = check(source).err().unwrap();
        assert_eq!(error.code, code, "{source}");
    }
}

#[test]
fn incremental_check_preserves_receiver_update_signatures() {
    use segel_frontend::BodyCandidate;
    let mut module =
        check("fn bump(mut self:i32)->i32=self+1; fn main()->i32 {var x=41;return x;}").unwrap();
    let declaration_start = module.symbols()[1].declaration_start;
    assert!(
        module
            .recheck_bodies(&[BodyCandidate {
                index: 1,
                declaration_start,
                source: "fn main()->i32 {var x=41;x.bump();return x;}"
            }])
            .unwrap()
            .is_some()
    );
    assert_eq!(
        evaluate(
            module.program(),
            module.entry().unwrap(),
            &[],
            Limits::default()
        ),
        Ok(Value::Int(Type::I32, 42))
    );
}

#[test]
fn rejects_exponential_owning_variant_expansion() {
    let mut source = String::from("enum E0 { Value(Box<i32>) }");
    for n in 1..=11 {
        let prior = n - 1;
        source.push_str(&format!("enum E{n} {{ Left(E{prior}), Right(E{prior}) }}"));
    }
    let error = check(&source).err().unwrap();
    assert!(error.message.contains("ownership paths"));
}

#[test]
fn model_still_releases_direct_owners_in_core_28() {
    let module = check(
        "fn main()->i32 {
        for i in 0..4 {
            with core::box<i32>(i) as b {
                let value: Option<Box<i32>> = .Some(b);
            } else {return -1;}
        }
        return 42;
    }",
    )
    .unwrap()
    .with_heap_budget(Some(4));
    let mut program = module.program().clone();
    program.version = 28;
    for variant in &mut program.enums {
        variant.needs_drop = false;
    }
    assert_eq!(
        evaluate(&program, module.entry().unwrap(), &[], Limits::default()),
        Ok(Value::Int(Type::I32, 42))
    );
}

#[test]
fn sealed_structs_only_allow_shared_external_access_even_after_edits() {
    use segel_frontend::{BodyCandidate, ProjectSource, check_project};
    let lib = r#"
        pub struct sealed Text { data:Box<[u8]>, used:usize }
        pub fn make() -> Text {
            with core::box<[u8]>(1) as data {
                var t=Text{data:data,used:1};
                with &mut t.data as bytes {bytes[0]=42;}
                t.used=1;
                return t;
            }
        }
    "#;
    let project = |app: &str| {
        check_project(
            &[
                ProjectSource {
                    module: "app",
                    source: app,
                },
                ProjectSource {
                    module: "lib",
                    source: lib,
                },
            ],
            "app",
        )
    };
    let header = "use lib::Text; use lib::make; struct Outer{inner:Text} ";
    for body in [
        "var t=make(); t.used=9;",
        "var t=make(); let bytes=&mut t.data;",
        "var x=Outer{inner:make()}; x.inner.used=2;",
        "var x=Outer{inner:make()}; with &mut x.inner.data as bytes {bytes[0]=0;}",
        "with core::box<[u8]>(1) as data {let t=Text{data:data,used:2};}",
    ] {
        let source = format!("{header}fn f()->() {{ {body} }}");
        let failure = project(&source).err().unwrap();
        assert_eq!(failure.code, "S0137", "{body}: {failure:?}");
    }
    let mut module = project(&format!(
        "{header}fn main()->i32 {{let t=make();let bytes=&t.data;return bytes[0] as i32;}}"
    ))
    .unwrap();
    let index = module.entry().unwrap();
    let declaration_start = module.symbols()[index].declaration_start;
    let failure = module
        .recheck_bodies(&[BodyCandidate {
            index,
            declaration_start,
            source: "fn main()->i32 {var t=make();t.used=99;return 0;}",
        }])
        .err()
        .unwrap();
    assert_eq!(failure.code, "S0137");
    assert_eq!(
        evaluate(module.program(), index, &[], Limits::default()),
        Ok(Value::Int(Type::I32, 42))
    );
}

#[test]
fn sealed_generic_values_cannot_be_forged_or_implicitly_copied() {
    use segel_frontend::{ProjectSource, check_project};
    let lib =
        "pub struct sealed Token<T> { value:T } pub fn new<T>(x:T)->Token<T>=Token::<T>{value:x};";
    for body in [
        "let x=Token::<i32>{value:42};",
        "var x=new::<i32>(42);x.value=7;",
        "with core::box<[Token<i32>]>(1) as data {}",
        "let x=new::<i32>(42);let y=x;let z=x;",
    ] {
        let app = format!("use lib::Token; use lib::new; fn f()->() {{ {body} }}");
        assert!(
            check_project(
                &[
                    ProjectSource {
                        module: "lib",
                        source: lib
                    },
                    ProjectSource {
                        module: "app",
                        source: &app
                    }
                ],
                "app"
            )
            .is_err(),
            "{body}"
        );
    }
}

#[test]
fn floating_literals_are_contextual_and_distinct_from_integer_operations() {
    assert_eq!(
        execute(
            r#"
        const X: f32 = 1_2.5_0E-0_1;
        fn main() -> i32 {
            let a = [-1.25, 1e2];
            let b = [core::sqrt(0.25); 2];
            let c = [0.0, 1f32];
            assert(a[0] == -1.25f64 && a[1] == 100f64);
            assert(b[0] == 0.5f64 && X + c[1] == 2.25f32);
            return 42;
        }
    "#
        ),
        Ok(Value::Int(Type::I32, 42))
    );
    for value in [
        "1e",
        "1e+",
        "1.0_",
        "1.0e_2",
        "1.5i32",
        "1e39f32",
        "1e400",
        "1.0f32 + 1.0f64",
        "1.0 + 2",
        "2.0 % 1.0",
        "2.0 << 1",
        "core::sqrt(1)",
        "core::pop_count(1.0)",
        "core::bit_cast::<u32>(1f64)",
        "core::trunc_cast::<u8>(1f32)",
        "true as f64",
        "1f32 as bool",
    ] {
        assert!(
            check(&format!(
                "fn main() -> i32 {{ let x = {value}; return 0; }}"
            ))
            .is_err(),
            "{value}"
        );
    }
}

#[test]
fn take_field_consumes_the_record_and_respects_seals_and_loans() {
    for body in [
        "let a=core::take_field(x.data); return x.n;",
        "let a=&x.data; let b=core::take_field(x.data); return 1;",
        "return core::take_field(x.n);",
    ] {
        let source =
            format!("struct Record {{ data:Box<u8>, n:i32 }} fn f(x:Record)->i32 {{ {body} }}");
        assert!(check(&source).is_err(), "{source}");
    }
    assert!(
        check(
            "struct Pair { a:Box<i32>, b:Box<i32> } fn f(x:Pair)->Box<i32> = core::take_field(x.a);"
        )
        .is_err()
    );
    use segel_frontend::{ProjectSource, check_project};
    let sources = [
        ProjectSource {
            module: "app",
            source: "use lib::Token; fn f(x:Token)->Box<i32> = core::take_field(x.a); fn main()->i32 = 0;",
        },
        ProjectSource {
            module: "lib",
            source: "pub struct sealed Token { a:Box<i32> }",
        },
    ];
    assert_eq!(check_project(&sources, "app").err().unwrap().code, "S0137");
}

#[test]
fn sealed_prefix_views_never_grant_the_backing_box_or_outer_write_access() {
    use segel_frontend::{ProjectSource, check_project};
    let lib = "
        pub struct sealed Buf<T: copy> view(mut data[..n]) {data:Box<[T]>, n:usize}
        pub struct sealed Text { bytes:Buf<u8> }
        pub struct sealed ReadOnly view(data[..n]) {data:Box<[u8]>, n:usize}
    ";
    for (body, code) in [
        ("a.n=1;", "S0137"),
        ("let items=&a.data;", "S0137"),
        ("let items=&mut a.data;", "S0137"),
        ("let items=&mut b.bytes;", "S0137"),
        ("let items=&b.bytes.data;", "S0137"),
        ("let items=&mut c;", "S0137"),
        ("let x=&a;let y=&mut a;", "S0112"),
        ("let x=&mut a;let y=&a;", "S0112"),
        ("let x=&a;let y=a;", "S0112"),
        ("let x=a[0];", "S0102"),
    ] {
        let app = format!(
            "use lib::Buf; use lib::Text; use lib::ReadOnly;
            fn f(first:Buf<u8>, second:Text, third:ReadOnly)->() {{
                var a=first; var b=second; var c=third; {body} }}"
        );
        let result = check_project(
            &[
                ProjectSource {
                    module: "lib",
                    source: lib,
                },
                ProjectSource {
                    module: "app",
                    source: &app,
                },
            ],
            "app",
        );
        assert_eq!(result.err().unwrap().code, code, "{body}");
    }
    for fields in [
        "data:Box<u8>, n:usize",
        "data:Box<[u8]>, n:u32",
        "other:Box<[u8]>, n:usize",
    ] {
        let source = format!("struct sealed Buf view(data[..n]) {{ {fields} }}");
        assert_eq!(check(&source).err().unwrap().code, "S0137");
    }
}

#[test]
fn nominal_text_views_require_the_right_owner_and_preserve_read_permissions() {
    let declarations = "
        struct sealed Data view(mut bytes[..used]) { bytes: Box<[u8]>, used: usize }
        struct sealed Text view(utf8 data) { data: Data }
        struct sealed Other view(utf8 data) { data: Data }
        fn read(text:&Text)->usize = text.len;
    ";
    for body in [
        "let t: &Text = &bytes[..];",
        "let t: &Text = &other[..];",
        "let t: &Text = &plain;",
        "let n = read(bytes);",
        "let n = read(b\"raw\");",
        "let n = read(other);",
        "let n = read(&text[0..1]);",
        "let x = &mut value;",
        "let x = &value; let y=value;",
        "text[0] = 0;",
    ] {
        let source = format!(
            "{declarations} fn test(input:Text, bytes:&[u8], text:&Text, other:&Other, plain:Data)->() {{var value=input; {body} }}"
        );
        assert!(check(&source).is_err(), "{body}");
    }
    check(&format!("{declarations} fn ok(value:Text)->usize {{ let text=&value; let tail:&Text=&text[0..]; return read(tail); }}")).unwrap();
    assert!(check("struct sealed Data view(mut xs[..n]) {xs:Box<[i32]>, n:usize} struct sealed Bad view(utf8 data) { data: Data }").is_err());
}

#[test]
fn field_exchange_requires_an_exclusive_initialized_place() {
    use segel_frontend::{ProjectSource, check_project};
    for (body, code) in [
        (
            "let moved = x; return core::replace_field(x.data, y);",
            "S0115",
        ),
        (
            "return core::replace_field(x.data, core::take_field(x.data));",
            "S0115",
        ),
        (
            "let loan = &x.data; return core::replace_field(x.data, y);",
            "S0112",
        ),
        (
            "let old = core::replace_field(x.data, y); return y;",
            "S0115",
        ),
        ("return core::replace_field(x.data, 1i32);", "S0102"),
    ] {
        let source = format!(
            "struct R {{ data:Box<i32> }} fn f(a:R,y:Box<i32>)->Box<i32> {{ var x = a; {body} }}"
        );
        assert_eq!(check(&source).err().unwrap().code, code, "{source}");
    }
    assert!(check("struct R { x:i32 } fn f(r:R)->i32 = core::replace_field(r.x,1);").is_err());
    let sources = [
        ProjectSource {
            module: "app",
            source: "use lib::Secret; fn f(s:Secret)->i32 { var x=s; return core::replace_field(x.n,1); } fn main()->i32 = 0;",
        },
        ProjectSource {
            module: "lib",
            source: "pub struct sealed Secret { n:i32 }",
        },
    ];
    assert_eq!(check_project(&sources, "app").err().unwrap().code, "S0137");
}

#[test]
fn floating_equality_bounds_repeated_payload_expansion() {
    // Two references to each preceding type double the emitted comparisons,
    // even though the layout grows by only one discriminant per level.
    let mut types = String::from("enum E0 { Value(f32) }\n");
    for i in 1..=10 {
        let prev = i - 1;
        types.push_str(&format!("enum E{i} {{ Left(E{prev}), Right(E{prev}) }}\n"));
    }
    let source = format!("{types}fn same(a:E10,b:E10)->bool = a == b;");
    let error = check(&source).err().unwrap();
    assert_eq!(error.code, "S0003");
    assert!(error.message.contains("expanded nodes"));
    // Compact comparisons of integers do not require the expansion.
    check(&source.replace("f32", "u32")).unwrap();
}
