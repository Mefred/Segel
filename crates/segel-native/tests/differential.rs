#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::{fmt::Write, process::Command};

use segel_core::Value;
use segel_model::{Failure, Limits, evaluate};
use segel_native::{BuildOptions, Optimization, executable, executable_with_options};

fn run_checked(filename: &std::path::Path, expected: &Result<Value, Failure>) {
    let output = Command::new(filename).output().unwrap();
    match expected {
        Ok(Value::Int(_, bits)) => {
            assert_eq!(
                output.status.code(),
                Some(i32::from(*bits as u8)),
                "{filename:?}"
            );
            assert!(output.stderr.is_empty(), "{:?}", output.stderr);
        }
        Err(Failure::Trap { kind, span }) => {
            assert_eq!(output.status.code(), Some(125), "{filename:?}");
            let mut expected_bytes = b"SGL1".to_vec();
            expected_bytes.extend((kind.code() as u32).to_le_bytes());
            expected_bytes.extend(span.start.to_le_bytes());
            expected_bytes.extend(span.end.to_le_bytes());
            assert_eq!(output.stderr, expected_bytes, "{filename:?}");
        }
        result => panic!("unexpected oracle result {result:?}"),
    }
}

fn compare(source: &str) {
    let module =
        segel_frontend::check(source).unwrap_or_else(|failure| panic!("{failure:?}\n{source}"));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits {
            fuel: 2_000_000,
            ..Limits::default()
        },
    );
    let temp = tempfile::tempdir().unwrap();
    let filename = temp.path().join("program");
    for mode in [Optimization::None, Optimization::Speed] {
        executable(&module, mode, &filename).unwrap();
        run_checked(&filename, &expected);
    }
    compare_lowered(source, &module, expected, shared_profiles());
}

/// Build `source` with per-function optimization overrides and check the emitted
/// island binary matches the Segel model oracle.
fn compare_islands(source: &str, overrides: &[(&str, Optimization)]) {
    let module =
        segel_frontend::check(source).unwrap_or_else(|failure| panic!("{failure:?}\n{source}"));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits {
            fuel: 2_000_000,
            ..Limits::default()
        },
    );
    let temp = tempfile::tempdir().unwrap();
    let filename = temp.path().join("program");
    let mut function_optimization = std::collections::BTreeMap::new();
    for (name, level) in overrides {
        function_optimization.insert(name.to_string(), *level);
    }
    let options = BuildOptions {
        optimization: Optimization::None,
        backend: segel_native::Backend::Cranelift,
        function_optimization,
        function_backend: std::collections::BTreeMap::new(),
        llvm_island: None,
        use_ir_lowering: false,
    };
    executable_with_options(&module, options, &filename).unwrap();
    run_checked(&filename, &expected);
}

#[test]
fn native_scalar_control_and_calls() {
    compare(include_str!("../../../examples/sum.sg"));
    compare(include_str!("../../../examples/frame-word.sg"));
    compare(
        r#"
        fn f(a: i32) -> i32 {
            if (a == 0) { return 1; } else { return a * f(a - 1); }
        }
        fn sink() -> () { let empty = (); }
        fn check(t: bool) -> bool = t && 1 / 0 == 0;
        pub fn main() -> i32 {
            sink();
            let n = f(4);
            assert(!check(false));
            assert(true || check(true));
            return n;
        }
    "#,
    );
}

#[test]
fn chained_branches_skip_later_conditions_and_preserve_the_first_trap() {
    for choice in [0, 1, 2] {
        compare(&format!(
            "fn choose(x: i32) -> i32 {{ if (x == 0) {{ return 0; }} \
             else if (x == 1) {{ return -0x80i32 + 128; }} \
             else if (1 / (x - 2) == 0) {{ return 3; }} else {{ return 4; }} }} \
             pub fn main() -> i32 = choose({choice});"
        ));
    }
}

#[test]
fn first_trap_site_and_kind_match_the_model() {
    let sources = [
        "let v: i8 = 127; return (v + 1) as i32;",
        "let v: i16 = -32768; return (v - 1) as i32;",
        "let v: u8 = 255; return (v * 2) as i32;",
        "let v: u64 = 18446744073709551615; return (v * v) as i32;",
        "let v: i64 = -9223372036854775808; return (v % -1) as i32;",
        "let v: i8 = -128; return (v / -1) as i32;",
        "let v: u8 = 4; return (v / 0 + (v << 8)) as i32;",
        "let v: u8 = 2; return (v << 8) as i32;",
        "let v: isize = 2; return (v >> 64) as i32;",
        "let v: i64 = -1; let a = v as u64; return a as i32;",
        "let v: u64 = 18446744073709551615; let a = v as i64; return a as i32;",
        "let v: u16 = 256; return (v as u8) as i32;",
        "let v: i64 = -129; return (v as i8) as i32;",
        "let v: i16 = 128; return (v as i8) as i32;",
        "assert(false); return 0;",
        "let a: u64 = 0; let b = -a; return b as i32;",
    ];
    for body in sources {
        compare(&format!("pub fn main() -> i32 {{ {body} }}"));
    }
}

#[test]
fn seeded_valid_cases_cover_widths_wrapping_shifts_and_casts() {
    let mut source = String::from("pub fn main() -> i32 {\n");
    let mut state = 0x637e_94c9_2245_9ef1_u64;
    for _ in 0..600 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let a = state as u8;
        let b = (state >> 8) as u8;
        let count = (state >> 16) & 7;
        let value = a.wrapping_mul(b) ^ (a >> count);
        let signed = (a as i8) >> count;
        writeln!(source, "{{ let a: u8 = {a}, b: u8 = {b}; assert((core::wrapping_mul(a,b) ^ (a >> {count})) == {value}); }}").unwrap();
        writeln!(
            source,
            "{{ let a: i8 = {}; let r = a >> {count}; assert((r as i64) == {signed}); }}",
            a as i8
        )
        .unwrap();
    }
    source.push_str("return 0; }");
    compare(&source);
}

#[test]
fn resulting_elf_is_deterministic() {
    let source = include_str!("../../../examples/sum.sg");
    let checked = segel_frontend::check(source).unwrap();
    assert_eq!(
        segel_native::object(&checked, Optimization::Speed).unwrap(),
        segel_native::object(&checked, Optimization::Speed).unwrap()
    );
}

#[test]
fn native_contracts_use_original_clause_sites() {
    compare("fn f(a: i8) -> i8 ensures(result > a) = a; pub fn main() -> i32 = f(1) as i32;");
    compare("fn f(a: i8) -> i8 requires(a != 0) = a; pub fn main() -> i32 = f(0) as i32;");
    compare(
        "fn f(a: i8) -> i8 requires(a > 0) ensures(result > a) = a + 1; pub fn main() -> i32 = f(1) as i32;",
    );
    compare(
        "fn f(result: i32) -> i32 requires(result < 0) ensures(result == 2) = 0 - result;
         pub fn main() -> i32 { let result = f(-2); return result; }",
    );
}

#[test]
fn array_addresses_are_guarded_and_compound_traps_are_ordered() {
    compare(include_str!("../../../examples/histogram.sg"));
    compare(
        "fn zero() -> i32 = 0; pub fn main() -> i32 { var a = [0]; a[1] += 5 / zero(); return 0; }",
    );
    compare("pub fn main() -> i32 { var data: [i8; 1] = [127]; data[0] += 1; return 0; }");
    compare("pub fn main() -> i32 { let data: [u64; 0] = []; return data[0] as i32; }");
    compare(
        "pub fn main() -> i32 { var data: [u64; 3] = [1, 2, 3]; let n: usize = 2; data[n] <<= 3; return data[n] as i32; }",
    );
}

#[test]
fn lossless_bit_fields_lower_to_the_same_native_values_and_traps() {
    compare(
        "fn compose(hi: u8, lo: u8) -> u16 = (hi << 8) | lo;
         fn get(word: u16) -> i8 = core::extract_bits(word, 8, 7);
         fn main() -> i32 {
             let tag = get(compose(191, 97));
             let updated = core::insert_bits(0u32, 119u8, 24, 8);
             if tag == 63i8 && updated == 1996488704u32 { return tag; }
             return 1 / 0;
         }",
    );
    compare("fn main() -> i32 { let narrow = 1u8 << 8; return narrow; }");
    compare("fn pack(n: usize) -> u16 = 1u8 << n; fn main() -> i32 = pack(16);");
}

#[test]
fn contextual_integer_widening_preserves_signed_and_unsigned_extremes() {
    compare(
        "fn signed(x: i16) -> i32 = x;
         fn unsigned(x: i32) -> i32 = x;
         pub fn main() -> i32 {
             let low: i16 = -32767;
             let low = low - 1;
             let high: u16 = 65535;
             var sum: i32 = low;
             sum = high;
             if signed(low) != -32768 || unsigned(high) != 65535 || sum != 65535 {
                 return 1 / 0;
             }
             return 0;
         }",
    );
}

#[test]
fn value_conditionals_keep_trap_precedence_and_skip_the_other_arm() {
    for condition in ["count == 0", "count > 0", "1 / count == 0"] {
        compare(&format!(
            "fn choose(count: i32) -> i32 = if {condition} {{ 3 }} else {{ 1 / count }};
             pub fn main() -> i32 = choose(0);",
        ));
    }
}

#[test]
fn function_tail_expressions_use_the_regular_checked_return_path() {
    compare(
        r#"
        enum Choice { Yes, No }
        fn choose(flag: Choice) -> i32 {
            match (flag) { .Yes => 42, .No => 1 / 0 }
        }
        fn main() -> i32 ensures(result == 42) {
            let value = choose(.Yes);
            value
        }
        "#,
    );
    compare("fn main() -> i32 ensures(result < 0) { core::max(1, 2) }");
    compare("fn main() -> i32 ensures(result == 42) { if false { 1 / 0 } else { 42 } }");
    let invalid = "fn main() -> i32 { if true { 3 } return 0; }";
    assert_eq!(segel_frontend::check(invalid).err().unwrap().code, "S0002");
}

#[test]
fn integer_min_and_max_preserve_types_order_and_operand_traps() {
    compare(
        r#"
        fn minimum(a: i32, b: i32) -> i32 = core::min(a, b);
        fn maximum(a: u64, b: u64) -> u64 = core::max(a, b);
        fn main() -> i32 {
            assert(minimum(-2147483648, 2147483647) == -2147483648);
            assert(maximum(1, 0xffff_ffff_ffff_ffff) == 0xffff_ffff_ffff_ffff);
            return core::max(0, minimum(42, 77));
        }
        "#,
    );
    compare("fn main() -> i32 = core::max(1 / 0, 2147483647i32 + 1);");
    compare("fn main() -> i32 = core::min(-1, 1 / 0);");
}

#[test]
fn scalar_matches_evaluate_the_scrutinee_once_and_skip_other_arms() {
    compare(
        "fn advance(bytes: &mut [u8]) -> i8 { bytes[0] += 1; return -128; }
         fn main() -> i32 {
             var bytes = [0u8];
             let result = match advance(&mut bytes) { -128 => 6, _ => 1 / 0 };
             match bytes[0] == 1 {
                 true => { return result; },
                 false => { return 1 / 0; },
             }
         }",
    );
}

#[test]
fn literal_enum_patterns_match_active_payloads_and_preserve_branch_order() {
    let source = "enum Count { Read(i8), Flag(bool), End }
         fn choose(input: Count) -> i32 {
             match (input) {
                 .Read(-128) => { return 2; },
                 .Flag(false) => { return 3; },
                 .Flag(true) => { return 5; },
                 .Read(value) => { return value as i32; },
                 .End => { return 7; },
             }
         }
         fn other(input: Count) -> i32 = match (input) { .Read(0) => 1 / 0, _ => 11 };
         enum Flag { Set(bool) }
         fn flag(input: Flag) -> i32 = match (input) { .Set(false) => 13, .Set(true) => 17 };
         fn main() -> i32 =
             choose(.Read(-128)) + choose(.Flag(false)) + choose(.Flag(true))
             + choose(.Read(9)) + choose(.End) + other(.Read(-128)) + other(.End)
             + flag(.Set(false)) + flag(.Set(true));";
    compare(source);
    if cfg!(feature = "llvm") {
        let mut mode = BuildOptions {
            use_ir_lowering: true,
            ..BuildOptions::new(Optimization::Speed)
        };
        mode.function_backend
            .insert("choose".into(), segel_native::Backend::Llvm);
        compare_shared(source, vec![mode]);
    }
}

#[test]
fn unconditional_loops_keep_cleanup_and_terminate_only_on_outer_exits() {
    compare(
        "fn main() -> i32 {
            let mut n = 0;
            for _ in 0..3 { n += 2; }
            let offsets = [1, 2, 3];
            for item in offsets { n += item; }
            return n;
        }",
    );
    compare(
        "fn main() -> i32 {
            var n = 3;
            while n > 0 { n -= 1; }
            while true { return n; }
        }",
    );
    compare(
        r#"
        fn current(n: i32) -> i32 ensures(result == 42) {
            var step = n;
            loop {
                with core::alloc(16) as scratch {
                    loop { break; }
                    if step == 0 {
                        step = 1;
                        continue;
                    }
                    scratch[0] = 42;
                    return scratch[0] as i32;
                }
            }
        }
        fn main() -> i32 = current(0);
        "#,
    );
    compare(
        r#"
        struct Item { value: i32 }
        fn run(first: bool) -> i32 {
            var step = 0;
            loop {
                if first {
                    step = 40;
                    break;
                } else if step == 0 {
                    step = 42;
                } else {
                    break;
                }
            }
            let item = Item { value: step };
            return item.value;
        }
        fn main() -> i32 {
            assert(run(true) == 40);
            return run(false);
        }
        "#,
    );
    compare("fn main() -> i32 { loop { if 1 / 0 == 0 { return 0; } } }");
}

#[test]
fn concise_guard_uses_normal_return_latch_and_trap_order() {
    compare(
        r#"
        fn bad(divisor: i32) -> i32 = 1 / divisor;
        fn confirm(valid: bool) -> i32 ensures(result > 0) {
            if (valid) return 8;
            return bad(0);
        }
        pub fn main() -> i32 {
            var sum = confirm(true);
            for (i in 0..5) {
                if (i == 1) continue;
                if (i == 4) break;
                sum += i as i32;
            }
            if (false) return bad(0);
            return sum;
        }
    "#,
    );
    compare("pub fn main() -> i32 { if (true) return 5 / 0; return 0; }");
}

#[test]
fn range_latch_is_in_bounds_even_at_integer_limits() {
    compare(
        r#"
        pub fn main() -> i32 {
            let max: u8 = 255, signed_max: i8 = 127, signed_min: i8 = -128;
            var visits = 0;
            for (i in 254..max) {
                assert(i == 254);
                visits += 1;
                continue;
            }
            for (i in 126..signed_max) {
                assert(i == 126);
                visits += 1;
            }
            for (i in signed_min..-127) {
                assert(i == -128);
                visits += 1;
            }
            for (i in max..max) { assert(false); }
            return visits;
        }
    "#,
    );
}

#[test]
fn fat_slice_arguments_keep_dynamic_bounds_and_writes() {
    compare(include_str!(
        "../../../design/experiments/surface-programs/mask-sum/core.sg"
    ));
    compare(
        r#"
        fn poke(data: &mut [i32], i: usize) -> () { data[i] += 3; }
        fn forward(data: &mut [i32], i: usize) -> () { poke(data, i); }
        fn get(data: &[i32], i: usize) -> i32 = data[i];
        pub fn main() -> i32 {
            var first = [7], next = [8, 9];
            forward(&mut first, 0);
            forward(&mut next, 1);
            return get(&first, 0) + get(&next, 1);
        }
    "#,
    );
    compare(
        r#"
        fn load(data: &[i32], index: usize) -> i32 = data[index];
        pub fn main() -> i32 {
            let data: [i32; 0] = [];
            return load(&data, 0);
        }
    "#,
    );
}

#[test]
fn original_surface_mask_sum_runs_as_designed() {
    compare(include_str!(
        "../../../design/experiments/surface-programs/mask-sum/surface.sg"
    ));
    compare(
        r#"
        fn sum(data: &[i32]) -> i32 {
            var total = 0;
            for (item in data) {
                if (item < 0) continue;
                total += item;
            }
            return total;
        }
        pub fn main() -> i32 {
            let data = [1, -2, 3];
            let empty: [i32; 0] = [];
            return sum(&data) + sum(&empty);
        }
    "#,
    );
}

#[test]
fn fixed_array_fill_iteration_and_equality_match_the_model() {
    compare(include_str!(
        "../../../benchmarks/authoring/array-explicit.sg"
    ));
    compare(include_str!(
        "../../../benchmarks/authoring/array-context.sg"
    ));
    compare(
        r#"
        fn bump(s: &mut [u32]) -> u32 { s[0] += 1; return s[0]; }
        pub fn main() -> i32 {
            var counter = [0u32; 1];
            var a: [u32; _] = [bump(&mut counter); 257];
            assert(counter[0] == 1);
            let b = [2u32; 257];
            assert(a != b);
            for (&mut x in a) { *x += 1; }
            assert(a == b);
            return (a[256] + counter[0]) as i32;
        }
    "#,
    );
    compare("fn f() -> i32 = 1 / 0; pub fn main() -> i32 { let a = [f(); 0]; return 0; }");
}

#[test]
fn tagged_values_cross_calls_and_infer_nested_enum_constructors() {
    compare(
        r#"
        fn decode(ok: bool) -> Result<u64, Fault> {
            if (ok) return .Ok(18446744073709551615);
            return .Err(.BadTag);
        }
        enum Fault { Missing, BadTag }
        fn option() -> Option<i32> = .None;
        pub fn main() -> i32 {
            assert(decode(false) == .Err(Fault::BadTag));
            assert(decode(true) == .Ok(18446744073709551615));
            assert(decode(true) != .Ok(1));
            assert(option() == .None);
            return 0;
        }
    "#,
    );
}

#[test]
fn contextual_and_qualified_frame_programs_agree() {
    compare(include_str!(
        "../../../benchmarks/authoring/enum-context.sg"
    ));
    compare(include_str!(
        "../../../benchmarks/authoring/enum-explicit.sg"
    ));
}

#[test]
fn enum_matches_extract_payloads_and_evaluate_only_the_selected_arm() {
    compare(
        r#"
        enum Fault { Missing, BadTag }
        fn classify(result_value: Result<i32, Fault>) -> i32 =
            match (result_value) {
                .Ok(n) => n,
                .Err(error) => match (error) {
                    .Missing => 10,
                    .BadTag => 20,
                },
            };
        fn status(item: Option<u8>) -> u8 {
            match (item) {
                .Some(value) => { return value; }
                .None => { return 0; }
            }
        }
        pub fn main() -> i32 {
            let missing: Result<i32, Fault> = .Err(.Missing);
            assert(classify(missing) == 10);
            assert(classify(.Ok(7)) == 7);
            assert(status(.Some(3)) == 3);
            let tagged: Option<i32> = .Some(12);
            return match (tagged) {
                .Some(value) => value,
                _ => 1 / 0,
            };
        }
    "#,
    );
}

#[test]
fn result_propagation_preserves_order_and_runs_postconditions() {
    compare(include_str!("../../../examples/frame.sg"));
    compare(include_str!(
        "../../../benchmarks/authoring/propagation-explicit.sg"
    ));
    compare(
        r#"
        enum Fault { Missing, BadTag }
        enum Marker { Fixed }
        fn parse(allow: bool) -> Result<Marker, Fault> {
            if (allow) return .Ok(.Fixed);
            return .Err(.BadTag);
        }
        fn number(marker: Marker, x: u64) -> u64 = x;
        fn lift(allow: bool) -> Result<u64, Fault> ensures(allow || !allow) =
            .Ok(number(parse(allow)?, if_trap(allow)));
        fn if_trap(allow: bool) -> u64 {
            if (allow) return 18446744073709551615;
            return 1 / 0;
        }
        pub fn main() -> i32 {
            assert(lift(false) == .Err(.BadTag));
            assert(lift(true) == .Ok(18446744073709551615));
            return 0;
        }
        "#,
    );
    compare(
        r#"
        fn err() -> Result<i32, u8> = .Err(41);
        fn outer(allow: bool) -> Result<u64, u8> ensures(allow) {
            return .Ok((err()? as u64) + (1 / 0));
        }
        pub fn main() -> i32 {
            outer(false);
            return 0;
        }
        "#,
    );
}

#[test]
fn constructed_bits_match_source_model_and_both_native_modes() {
    use segel_core::Type;
    use segel_frontend::construction::{Body, Edit, Expr, Interface, Workspace};

    let mut workspace = Workspace::default();
    let destination = tempfile::tempdir().unwrap();
    let output = destination.path().join("program");
    workspace
        .apply(
            0,
            vec![Edit::Declare {
                interface: Interface {
                    id: "main".to_owned(),
                    parameters: vec![],
                    result: Type::I32,
                    requires: None,
                    ensures: None,
                },
            }],
        )
        .unwrap();
    assert_eq!(
        workspace.closed_module().err().unwrap().code,
        "unresolved_holes"
    );
    assert!(!output.exists());

    let source =
        segel_frontend::check("pub fn main() -> i32 = (((0xABCDEF01u32 >> 24) & 255) as i32);")
            .unwrap();
    let expected = evaluate(
        source.program(),
        source.entry().unwrap(),
        &[],
        Limits::default(),
    )
    .unwrap();

    let value = |offset, width| Expr::Cast {
        ty: Type::I32,
        mode: segel_core::CastMode::Checked,
        value: Box::new(Expr::ExtractBits {
            value: Box::new(Expr::Int { value: 0xABCD_EF01 }),
            offset,
            width,
        }),
    };
    let invalid = workspace
        .apply(
            1,
            vec![Edit::Fill {
                function: "main".to_owned(),
                hole: "body".to_owned(),
                value: value(25, 8),
            }],
        )
        .err()
        .unwrap();
    assert_eq!(invalid.diagnostic.unwrap().code, "S0205");
    assert_eq!(workspace.summary().revision, 1);
    workspace
        .apply(
            1,
            vec![Edit::ReplaceBody {
                function: "main".to_owned(),
                body: Body::Return {
                    value: value(24, 8),
                },
            }],
        )
        .unwrap();

    let reopened = Workspace::load(workspace.snapshot()).unwrap();
    let module = reopened.closed_module().unwrap();
    let observed = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    )
    .unwrap();
    assert_eq!(observed, expected);
    for mode in [Optimization::None, Optimization::Speed] {
        executable(&module, mode, &output).unwrap();
        let run = Command::new(&output).output().unwrap();
        assert_eq!(run.status.code(), Some(0xAB));
        assert!(run.stderr.is_empty());
    }
}

#[test]
fn bit_fields_rotations_counts_and_saturation_match_model() {
    compare(
        r#"
        fn add(a: i64, b: i64) -> i64 = core::saturating_add(a, b);
        fn sub(a: i8, b: i8) -> i8 = core::saturating_sub(a, b);
        fn rotate(a: u8, n: usize) -> u8 = core::rotate_left(a, n);
        fn rotate_back(a: i16, n: usize) -> i16 = core::rotate_right(a, n);
        fn count(a: i16) -> i16 = core::pop_count(a);
        fn uadd(a: u64, b: u64) -> u64 = core::saturating_add(a, b);
        fn usub(a: u8, b: u8) -> u8 = core::saturating_sub(a, b);
        fn patch(a: u64, b: u64) -> u64 = core::insert_bits(a, b, 60, 4);
        pub fn main() -> i32 {
            assert(add(9223372036854775807, 1) == 9223372036854775807);
            assert(add(-9223372036854775808, -1) == -9223372036854775808);
            assert(sub(126, -2) == 127);
            assert(sub(-128, 1) == -128);
            assert(uadd(0xffffffffffffffff, 1) == 0xffffffffffffffff);
            assert(usub(3, 4) == 0);
            assert(rotate(129, 65) == 3);
            assert(rotate(129, 64) == 129);
            assert(rotate_back(-32768, 1) == 16384);
            assert(count(-1) == 16);
            let patched = patch(0x1000000000000001, 0x2f);
            assert(core::extract_bits(patched, 0, 64) == 0xf000000000000001);
            assert(core::extract_bits(patched, 63, 1) == 1);
            assert(core::insert_bits(0u16, 65535u16, 0, 16) == 65535u16);
            return 0;
        }
    "#,
    );
    compare(
        r#"
        fn first() -> u32 = 1 / 0;
        fn second(n: u16) -> u32 = ((n + 1) as u32);
        pub fn main() -> i32 {
            core::insert_bits(first(), second(65535), 0, 5);
            return 0;
        }
    "#,
    );
}

#[test]
fn standalone_vm_runs_with_caller_owned_memory() {
    compare(include_str!("../../../examples/vm.sg"));
}

#[test]
fn nested_struct_values_arrays_views_and_returns_match_model() {
    compare(
        r#"
        struct State { active: bool, data: Cell, len: u16 }
        struct Cell { total: u64, tag: u8 }

        fn step(input: State, frame: &mut [State]) -> State
            ensures(result.data.total > input.data.total) {
            var work = input;
            work.data.total += 5;
            frame[0] = work;
            return work;
        }

        fn rewrite(frame: &mut [State]) -> u16 {
            frame[0].data.total = 900;
            return frame[0].len;
        }

        fn digest(snapshot: State, hint: u16) -> u64 =
            snapshot.data.total + (hint as u64);

        fn digest_cell(snapshot: Cell, hint: u16) -> u64 =
            snapshot.total + (hint as u64);

        pub fn main() -> i32 {
            let initial = State { len: 3, active: true, data: Cell { tag: 2, total: 400 } };
            var frame: [State; 2] = [initial; 2];
            let output = step(initial, &mut frame);
            assert(output.active && output.data.total == 405 && initial.data.total == 400);
            assert(frame[1].data.total == 400);
            // Reading a struct argument snapshots it before the later argument mutates the array.
            assert(digest(frame[0], rewrite(&mut frame)) == 408);
            assert(frame[0].data.total == 900);
            frame[0].data.total = 405;
            assert(digest_cell(frame[0].data, rewrite(&mut frame)) == 408);
            for (&mut item in frame) { (*item).data.tag += 1; }
            assert(frame[1].data.tag == 3);
            return 0;
        }
    "#,
    );
    compare(
        r#"
        struct Cell { count: u32 }
        fn fail() -> u32 = 1 / 0;
        pub fn main() -> i32 {
            var data: [Cell; 1] = [Cell { count: 0 }];
            data[2].count = fail();
            return 0;
        }
    "#,
    );
    compare(
        r#"
        struct Cell { count: u32, tag: u8 }
        fn fail() -> u32 = 1 / 0;
        fn overflow(x: u8) -> u8 = x + 1;
        pub fn main() -> i32 {
            let cell = Cell { tag: overflow(255), count: fail() };
            return cell.count as i32;
        }
    "#,
    );
}

#[test]
fn semantic_struct_fragments_build_the_same_native_behaviour() {
    use segel_core::Type;
    use segel_frontend::construction::{Binding, Edit, Interface, StructDecl, Workspace};

    let mut workspace = Workspace::default();
    let declare = |id: &str, result| Edit::Declare {
        interface: Interface {
            id: id.to_owned(),
            parameters: vec![],
            result,
            requires: None,
            ensures: None,
        },
    };
    let fill = |function: &str, source: &str| Edit::FillSource {
        function: function.to_owned(),
        hole: "body".to_owned(),
        source: source.to_owned(),
    };
    workspace
        .apply(
            0,
            vec![
                Edit::DeclareStruct {
                    structure: StructDecl {
                        id: "Count".to_owned(),
                        fields: vec![Binding {
                            name: "amount".to_owned(),
                            ty: Type::U16,
                        }],
                    },
                },
                declare("entry_count", Type::Struct(0)),
                declare("main", Type::I32),
                fill("entry_count", "Count { amount: 33 }"),
                fill("main", "(entry_count().amount + 9) as i32"),
            ],
        )
        .unwrap();
    let module = Workspace::load(workspace.snapshot())
        .unwrap()
        .closed_module()
        .unwrap();
    let evaluated = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    )
    .unwrap();
    assert_eq!(evaluated, Value::Int(Type::I32, 42));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("program");
    for mode in [Optimization::Speed, Optimization::None] {
        executable(&module, mode, &file).unwrap();
        let result = Command::new(&file).output().unwrap();
        assert_eq!(result.status.code(), Some(42));
        assert!(result.stderr.is_empty());
    }
}

#[test]
fn checked_view_window_preserves_access_and_arithmetic_traps() {
    for (offset, read) in [("0", 4), ("0", 5), ("18446744073709551615", 4)] {
        compare(&format!(
            r#"
            fn decode(bytes: &[u8], offset: usize) -> i32 {{
                if (offset + 8 <= bytes.len) {{
                    return (core::load_le::<u32>(bytes, offset + {read}) & 255) as i32;
                }}
                return 0;
            }}
            pub fn main() -> i32 {{
                let bytes = b"12345678";
                return decode(&bytes, {offset});
            }}
            "#
        ));
    }
}

#[test]
fn reused_index_guard_preserves_traps_after_writes_and_across_views() {
    for source in [
        r#"
            fn read(index: usize, values: &[u32]) -> u32 {
                if (index < values.len) {} else { return 0; }
                return values[index];
            }
            pub fn main() -> i32 {
                let values = [9u32, 11];
                assert(read(1, &values) == 11 && read(2, &values) == 0);
                return 0;
            }
        "#,
        r#"
            pub fn main() -> i32 {
                let values = [9, 11];
                var index = 1usize;
                if (index >= values.len) return 0;
                while (index != 0) {
                    assert(values[index] == 11);
                    index += 1;
                }
                return 0;
            }
        "#,
        r#"
            fn read(index: usize, values: &[u32]) -> u32 {
                if (index >= values.len) return 0;
                return values[index] + values[index];
            }
            pub fn main() -> i32 {
                let values = [9u32, 11];
                assert(read(1, &values) == 22 && read(2, &values) == 0);
                return 0;
            }
        "#,
        r#"
            pub fn main() -> i32 {
                let values = [9, 11];
                var index = 1usize;
                if (index >= values.len) return 0;
                index += 2;
                return values[index];
            }
        "#,
        r#"
            fn read(index: usize, first: &[u32], second: &[u32]) -> u32 {
                if (index >= first.len) return 0;
                return second[index];
            }
            pub fn main() -> i32 {
                let first = [9u32, 11], second = [3u32];
                return read(1, &first, &second) as i32;
            }
        "#,
        r#"
            pub fn main() -> i32 {
                let values = [9, 11];
                var index = 1usize;
                if (index >= values.len) return 0;
                if (values[index] == 11) { index += 2; }
                return values[index];
            }
        "#,
    ] {
        compare(source);
    }
}

#[test]
fn loop_index_facts_follow_only_valid_edges_and_the_matching_view() {
    for source in [
        r#"
        fn read(data: &[u8], change: bool) -> u8 {
            var index: usize = 0;
            while (index < data.len) {
                if (change) { index = data.len; }
                return data[index];
            }
            return 0;
        }
        fn main() -> i32 { let data = b"X"; return read(&data, true) as i32; }
        "#,
        r#"
        fn read(first: &[u8], second: &[u8]) -> u8 {
            var index: usize = 0;
            while (index < first.len) {
                return second[index];
            }
            return 0;
        }
        fn main() -> i32 { let first = b"X", empty = b""; return read(&first, &empty) as i32; }
        "#,
        r#"
        fn read(data: &[u8]) -> u8 {
            var index: usize = 0;
            while (index < data.len) {
                index = data.len;
            }
            return data[index];
        }
        fn main() -> i32 { let data = b"X"; return read(&data) as i32; }
        "#,
    ] {
        compare(source);
    }
}

#[test]
fn unaligned_byte_words_agree_with_the_reference_and_trap_before_rhs() {
    compare(include_str!("../../../examples/byte-buffer.sg"));
    for source in [
        r#"
            fn round_trip(bytes: &mut [u8]) -> i32 {
                core::store_be(bytes, 1, -1234i16);
                core::store_le(bytes, 3, -2147483648i32);
                core::store_be(bytes, 7, -9223372036854775808i64);
                let small: i16 = core::load_be(bytes, 1);
                let medium: i32 = core::load_le(bytes, 3);
                let large: i64 = core::load_be(bytes, 7);
                assert(small == -1234 && medium == -2147483648 && large == -9223372036854775808);
                return (core::load_be::<u32>(bytes, 1) >> 16) as i32 & 255;
            }
            fn main() -> i32 {
                var bytes = [0u8; 15];
                return round_trip(&mut bytes);
            }
        "#,
        r#"
            fn fail() -> i32 = 1 / 0;
            fn main() -> i32 {
                var bytes = [0u8; 4];
                core::store_le(bytes, 1, fail());
                return 0;
            }
        "#,
        r#"
            fn fail() -> u32 = 1 / 0;
            pub fn main() -> i32 {
                var bytes: [u8; 4] = [0; 4];
                core::store_le::<u32>(bytes, 1, fail());
                return 0;
            }
        "#,
        r#"
            pub fn main() -> i32 {
                let empty: [u8; 0] = [];
                return core::load_be::<u64>(empty, 0) as i32;
            }
        "#,
        r#"
            pub fn main() -> i32 {
                let bytes: [u8; 8] = [0; 8];
                return core::load_le::<u16>(bytes, 18446744073709551615) as i32;
            }
        "#,
    ] {
        compare(source);
    }
}

#[test]
fn checked_absolute_value_preserves_signed_range_and_operand_order() {
    for source in [
        r#"
            fn input(calls: &mut [i32]) -> i32 {
                calls[0] += 1;
                return -42;
            }
            fn main() -> i32 {
                var calls = [0i32];
                let magnitude = core::abs(input(&mut calls));
                assert(calls[0] == 1);
                assert(core::abs(0) == 0 && core::abs(42i64) == 42);
                return magnitude;
            }
        "#,
        "fn main() -> i32 = core::abs(-128i8) as i32;",
        "fn main() -> i32 = core::abs(-9223372036854775808i64) as i32;",
        "fn main() -> i32 = core::abs(1 / 0);",
    ] {
        compare(source);
    }
    assert_eq!(
        segel_frontend::check("fn f(x: u32) -> u32 = core::abs(x);")
            .err()
            .unwrap()
            .code,
        "S0103"
    );
}

#[test]
fn ranged_borrows_preserve_window_boundaries_and_check_order() {
    compare(include_str!("../../../examples/buffer-window.sg"));
    for bound in ["1", "3"] {
        compare(&format!(
            r#"
            fn write(bytes: &mut [u8]) -> () {{ bytes[0] = 42; }}
            fn read(bytes: &[u8]) -> i32 = bytes[0] as i32;
            fn subview(bytes: &mut [u8]) -> i32 {{
                write(&mut bytes[{bound}..2]);
                return read(&bytes[{bound}..2]);
            }}
            fn main() -> i32 {{
                var buffer = [0u8; 4];
                return subview(&mut buffer[1..3]);
            }}
            "#
        ));
    }
    compare(
        r#"
        struct Slot { count: u32, ready: bool }
        fn increment(slots: &mut [Slot]) -> () {
            assert(slots.len == 1);
            slots[0].count += 10;
        }
        fn size(slots: &[Slot]) -> usize = slots.len;
        pub fn main() -> i32 {
            var slots = [Slot { count: 4, ready: true }; 3];
            increment(&mut slots[1..2]);
            assert(slots[0].count == 4 && slots[1].count == 14 && slots[2].count == 4);
            assert(size(&slots[3..3]) == 0);
            return 0;
        }
    "#,
    );
    for body in [
        "read(&bytes[2..1], 1 / 0)",
        "read(&bytes[4..], 1 / 0)",
        "read(&bytes[..4], 1 / 0)",
        "read(&bytes[0..18446744073709551615], 1 / 0)",
        "read(&bytes[1..2], 0)",
        "read(&bytes[2..2], 0)",
        "read(&bytes[1 / 0..1 << 64], 0)",
        "read(&bytes[2..1 / 0], 0)",
    ] {
        compare(&format!(
            r#"
            fn read(data: &[u8], ignored: i32) -> i32 = core::load_le::<u16>(data, 0) as i32;
            pub fn main() -> i32 {{ let bytes = [1u8, 2, 3]; return {body}; }}
        "#
        ));
    }
}

#[test]
fn omitted_slice_endpoints_use_the_parent_window() {
    compare(
        r#"
        fn mark(ticks: &mut [u8]) -> usize { ticks[0] += 1; return 1; }
        fn fill(view: &mut [u8]) -> () {
            assert(view.len == 2);
            view[1] = 42;
        }
        fn length(view: &[u8]) -> usize = view.len;
        fn apply(view: &mut [u8]) -> () {
            var ticks = [0u8];
            fill(&mut view[mark(&mut ticks)..]);
            assert(ticks[0] == 1 && length(&view[3..]) == 0);
        }
        pub fn main() -> i32 {
            var bytes = [0u8; 4];
            apply(&mut bytes[..3]);
            assert(length(&bytes[..]) == 4 && length(&bytes[..0]) == 0);
            assert(bytes[0] == 0 && bytes[1] == 0 && bytes[3] == 0);
            return bytes[2] as i32;
        }
        "#,
    );
}

#[test]
fn byte_literal_slice_arguments_supply_the_exact_bytes() {
    let source = r#"
        fn score(bytes: &[u8], empty: &[u8]) -> i32 {
            assert(bytes.len == 3 && empty.len == 0);
            assert(bytes[0] == 41 && bytes[1] == 0 && bytes[2] == 255);
            return bytes[0] as i32;
        }
        pub fn main() -> i32 {
            assert(score(b")\0\xff", b"") == 41);
            return score(b")\0\xff", b"") + 1;
        }
    "#;
    compare(source);
    if cfg!(feature = "llvm") {
        compare_shared(
            source,
            vec![BuildOptions {
                function_backend: [("score".to_owned(), segel_native::Backend::Llvm)].into(),
                use_ir_lowering: true,
                ..BuildOptions::new(Optimization::Speed)
            }],
        );
    }
}

#[test]
fn named_slice_bindings_use_checked_scopes_without_copying_storage() {
    let source = r#"
        fn get(data: &[u16]) -> u16 = data[0];
        pub fn main() -> i32 {
            var data = [5u16, 8, 9];
            {
                let prefix = &data[..1];
                let all: &[u16] = &data;
                assert(get(prefix) == 5 && all.len() == 3);
            }
            {
                let tail: &mut [u16] = &mut data[1..];
                {
                    let first = &tail[..1];
                    assert(get(first) == 8 && tail[0] == 8);
                }
                tail[1] = 37;
            }
            assert(data[1] == 8);
            return (data[0] as i32) + (data[2] as i32);
        }
    "#;
    let module = segel_frontend::check(source).unwrap();
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    modes.push(BuildOptions::default());
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("get".to_owned(), segel_native::Backend::Llvm)].into(),
            use_ir_lowering: true,
            ..BuildOptions::new(Optimization::Speed)
        });
    }
    compare_lowered(source, &module, expected, modes);
}

#[test]
fn scoped_tail_values_return_through_cleanup_on_both_allocation_edges() {
    let source = r#"
        fn one(count: usize) -> i32 {
            with core::alloc<u8>(count) as storage {
                with &mut storage[1..] as rest {
                    rest[0] = 1;
                    rest[0] as i32
                }
            } else {
                2
            }
        }
        pub fn main() -> i32 {
            assert(one(2) == 1 && one(1048577) == 2);
            var data = [10u8, 20, 30];
            with core::split_at_mut(&mut data[..], 1) as (left, right) {
                assert(left.len() == 1);
                with &right[..] as window {
                    (left[0] as i32) + (right[0] as i32) + (window.len() as i32) + 10
                }
            }
        }
    "#;
    let module = segel_frontend::check(source).unwrap();
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    modes.push(BuildOptions::default());
    compare_lowered(source, &module, expected, modes);
}

#[test]
fn scoped_views_preserve_parent_windows_across_normal_exits() {
    let source = r#"
        enum Fault { Stop }
        fn stop() -> Result<(), Fault> = .Err(.Stop);
        fn inspect(part: &[u16]) -> u16 = part[0];
        fn propagate(storage: &mut [u16]) -> Result<(), Fault> {
            with &mut storage[2..] as tail {
                tail[0] = 7;
                stop()?;
            }
            return .Ok(());
        }
        pub fn main() -> i32 {
            with core::alloc<u16>(3, 12) as storage {
                with &mut storage[1..] as tail {
                    with &tail[..1] as first {
                        assert(inspect(first) == 12 && tail[0] == 12);
                    }
                    tail[0] += 18;
                    assert(tail.len == 2);
                }
                assert(storage[0] == 12 && storage[1] == 30);
                for i in 0usize..2 {
                    with &mut storage[i..] as part {
                        if i == 0 { continue; }
                        assert(part[0] == 30);
                        break;
                    }
                }
                assert(propagate(storage) == .Err(.Stop));
                assert(storage[2] == 7);
                let result = storage[0] as i32 + storage[1] as i32;
                free(storage);
                return result;
            }
        }
    "#;
    let checked = segel_frontend::check(source).unwrap();
    let expected = evaluate(
        checked.program(),
        checked.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    modes.extend([
        BuildOptions::new(Optimization::None),
        BuildOptions::new(Optimization::Speed),
    ]);
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("propagate".to_owned(), segel_native::Backend::Llvm)].into(),
            use_ir_lowering: true,
            ..BuildOptions::new(Optimization::Speed)
        });
    }
    compare_lowered(source, &checked, expected, modes);
    let trap = r#"
        pub fn main() -> i32 {
            let bytes = b"ab";
            with &bytes[3..] as part { return 1 / 0; }
        }
    "#;
    let checked = segel_frontend::check(trap).unwrap();
    let start = trap.find('&').unwrap() as u32;
    assert_eq!(
        evaluate(
            checked.program(),
            checked.entry().unwrap(),
            &[],
            Limits::default()
        ),
        Err(Failure::Trap {
            kind: segel_core::Trap::IndexOutOfBounds,
            span: segel_core::Span {
                start,
                end: start + 1
            }
        }),
    );
    compare(trap);
}

#[test]
fn scoped_splits_check_before_exposing_disjoint_views() {
    compare(include_str!("../../../examples/split-buffer.sg"));
    for source in [
        r#"
        fn g(a: &mut [u8], b: &mut [u8]) -> () {
            assert(a.len == 0 && b.len == 2);
            b[0] = 42;
        }
        fn main() -> i32 {
            var cells = b"abcd";
            for (i in 0..2) {
                with core::split_at_mut(&mut cells[1..3], 0) as (a, b) {
                    g(a, b);
                    if (i == 0) continue;
                    break;
                }
            }
            return cells[1] as i32;
        }
        "#,
        r#"
        struct Cell { value: u64, flag: bool }
        fn update(a: &mut [Cell], b: &mut [Cell]) -> () {
            a[0].value = 7;
            b[0].flag = false;
        }
        fn main() -> i32 {
            var cells = [Cell { value: 2, flag: true }; 2];
            with core::split_at_mut(&mut cells, 1) as (a, b) {
                update(a, b);
            }
            assert(cells[0].flag && !cells[1].flag && cells[1].value == 2);
            return cells[0].value as i32;
        }
        "#,
        r#"
        fn main() -> i32 {
            var data = b"x";
            with core::split_at_mut(&mut data, 18446744073709551615) as (a, b) {
                return 1 / 0;
            }
        }
        "#,
        r#"
        fn main() -> i32 {
            var data = b"x";
            with core::split_at_mut(&mut data[0..2], 1usize / 0) as (a, b) {
                return 1;
            }
        }
        "#,
    ] {
        compare(source);
    }
}

#[test]
fn alloc_free_checks_and_frees_allocated_memory() {
    for source in [
        r#"
        fn main() -> i32 {
            with core::alloc(8) as buf {
                buf[0] = 72;
                buf[1] = 101;
                buf[2] = 108;
                buf[3] = 108;
                buf[4] = 111;
                assert(buf[0] == 72 && buf[4] == 111);
            }
            return 0;
        }
        "#,
        r#"
        fn main() -> i32 {
            with core::alloc(0) as buf {
                assert(buf.len == 0);
            }
            return 0;
        }
        "#,
        r#"
        fn main() -> i32 {
            with core::alloc(16) as buf {
                for (i in 0..16) {
                    buf[i] = (i * 3 + 1) as u8;
                }
                var sum: u32 = 0;
                for (i in 0..16) {
                    sum = sum + buf[i] as u32;
                }
                assert(sum == 376);
            }
            return 0;
        }
        "#,
    ] {
        compare(source);
    }

    // Allocation beyond the heap limit traps in both model and native.
    compare(
        r#"
        fn main() -> i32 {
            with core::alloc(1048577) as buf {
                buf[0] = 1u8 / 0;
            }
            return 0;
        }
        "#,
    );
}

#[test]
fn noncopy_struct_moves_and_use_after_move_match_model() {
    // Moving a non-copyable struct works in both model and native.
    compare(
        r#"
        struct noncopy Node { tag: i32, next: u32 }
        fn relay(n: Node) -> Node = n;
        fn main() -> i32 {
            var a = Node { tag: -3, next: 40 };
            a.next += 2;
            assert(a.tag == -3);
            var b = relay(a);
            a = Node { tag: 11, next: 9 };
            b.tag = a.tag;
            assert(b.tag == 11 && a.next == 9);
            return b.next as i32;
        }
        "#,
    );

    // Copyable struct can be copied and original still usable.
    compare(
        r#"
        struct Node { next: u32 }
        fn main() -> i32 {
            var a = Node { next: 42 };
            var b = a;
            return a.next as i32 + b.next as i32;
        }
        "#,
    );
}

#[test]
fn nested_affine_fields_can_be_replaced_without_moving_out_of_the_parent() {
    let source = r#"
        struct noncopy Item { code: u32 }
        struct Pair { first: Item, second: Item }
        struct Entry { marker: u8, pair: Pair, serial: u64 }
        fn new(code: u32) -> Entry = Entry {
            marker: 9,
            pair: Pair { first: Item { code: code }, second: Item { code: 0 } },
            serial: 41
        };
        fn relay(entry: Entry) -> Entry = entry;
        fn consume(entry: Entry) -> u32 {
            return entry.pair.first.code + entry.pair.second.code;
        }
        pub fn main() -> i32 {
            var entry = new(11);
            let item = Item { code: 31 };
            entry.pair.second = item;
            assert(entry.serial == 41 && entry.marker == 9);
            assert(new(4).pair.first.code == 4);
            let updated = relay(entry);
            return consume(updated) as i32;
        }
    "#;
    compare(source);
    if cfg!(feature = "llvm") {
        compare_shared(
            source,
            vec![BuildOptions {
                function_backend: [("relay".to_owned(), segel_native::Backend::Llvm)].into(),
                use_ir_lowering: true,
                ..BuildOptions::new(Optimization::Speed)
            }],
        );
    }
}

#[test]
fn affine_enum_payloads_move_through_matching_and_error_propagation() {
    let source = r#"
        struct noncopy Key { number: u32 }
        struct Packet { key: Key, count: u64 }
        enum Event { Data(Packet), Status(u16), Empty }
        fn make(number: u32) -> Packet = Packet { key: Key { number: number }, count: 10 };
        fn fetch(packet: Packet, ok: bool) -> Result<Option<Packet>, Packet> {
            if ok { return .Ok(.Some(packet)); }
            return .Err(packet);
        }
        fn relay(packet: Packet, ok: bool) -> Result<Packet, Packet> {
            with core::alloc<u64>(1) as counts {
                counts[0] = 42;
                let found = fetch(packet, ok)?;
                assert(counts[0] == 42);
                return .Ok(match found { .Some(p) => p, .None => make(0) });
            }
        }
        fn status(event: Event) -> u32 = match event {
            .Status(0) => 9,
            .Status(n) => n as u32,
            .Data(packet) => packet.key.number,
            .Empty => 0,
        };
        fn read_key(key: Option<Key>) -> u32 = match key {
            .Some(k) => k.number,
            .None => 0,
        };
        pub fn main() -> i32 {
            assert(read_key(.Some(Key { number: 11 })) == 11);
            assert(status(.Status(0)) == 9);
            assert(status(.Data(make(7))) == 7);
            let received = match relay(make(42), true) {
                .Ok(value) => value.key.number,
                .Err(_) => 0,
            };
            let rejected = match relay(make(42), false) {
                .Ok(_) => 0,
                .Err(value) => value.key.number,
            };
            assert(received == rejected);
            return received as i32;
        }
    "#;
    compare(source);
    if cfg!(feature = "llvm") {
        compare_shared(
            source,
            vec![BuildOptions {
                function_backend: [("relay".to_owned(), segel_native::Backend::Llvm)].into(),
                use_ir_lowering: true,
                ..BuildOptions::new(Optimization::Speed)
            }],
        );
    }
}

#[test]
fn interpreter_checks_an_affine_payloads_active_variant_before_moving() {
    use segel_native::interpreter::{ExecResult, Interpreter};

    let module = segel_frontend::check(
        r#"
        struct noncopy Payload { first: u64, second: u64 }
        enum Choice { Left(Payload), Right(Payload) }
        pub fn main() -> i32 {
            let value: Choice = .Left(Payload { first: 42, second: 1 });
            return match value {
                .Left(p) => p.first as i32,
                .Right(p) => p.second as i32,
            };
        }
    "#,
    )
    .unwrap();
    let entry = module.entry().unwrap();
    let mut ir = segel_native::lower_to_ir(&module).unwrap();
    let span = ir.functions[entry]
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.instructions)
        .find_map(|inst| match inst {
            segel_ir::Instruction::VariantPayload {
                tag,
                move_site: Some(span),
                ..
            } if *tag == 0 => {
                *tag = 1;
                Some(*span)
            }
            _ => None,
        })
        .unwrap();
    ir.verify().unwrap();
    let vm = Interpreter::new(ir, 1_000, 16);
    assert_eq!(
        vm.call(entry, vec![]),
        ExecResult::Trap {
            kind: segel_core::Trap::AssertionFalse,
            span,
        }
    );
}

#[test]
fn copyable_enum_arrays_support_values_equality_mutation_and_reborrowing() {
    compare(
        r#"
        fn touch(values: &mut [Option<u32>]) -> i32 {
            assert(values[0] == .Some(9));
            values[0] = .None;
            return 2;
        }
        pub fn main() -> i32 {
            var values: [Option<u32>; 3] = [.None, .Some(9), .None];
            let empty: [Option<u32>; 3] = [.None; 3];
            assert(values != empty);
            let changed = touch(&mut values[1..3]);
            assert(values == empty);
            return changed;
        }
    "#,
    );
    let wide = r#"
        struct Pair { marker: u8, count: u64 }
        fn update(values: &mut [Option<Pair>]) -> i32 {
            values[0] = .None;
            values[1] = .Some(Pair { marker: 7, count: 1 });
            return 2;
        }
        fn score(before: Option<Pair>, other: i32) -> i32 {
            return match before {
                .Some(p) => (p.count as i32) + other,
                .None => 0,
            };
        }
        pub fn main() -> i32 {
            var values: [Option<Pair>; 3] = [.Some(Pair { marker: 3, count: 40 }); 3];
            let score_value = score(values[1], update(&mut values[1..3]));
            let expected: [Option<Pair>; 3] = [
                .Some(Pair { marker: 3, count: 40 }), .None,
                .Some(Pair { marker: 7, count: 1 })
            ];
            assert(values == expected);
            return score_value;
        }
    "#;
    compare(wide);
    if cfg!(feature = "llvm") {
        compare_shared(
            wide,
            vec![BuildOptions {
                function_backend: [("update".to_owned(), segel_native::Backend::Llvm)].into(),
                use_ir_lowering: true,
                ..BuildOptions::new(Optimization::Speed)
            }],
        );
    }
}

#[test]
fn mixed_aggregate_layouts_preserve_enum_fields_through_mutation_and_calls() {
    let source = r#"
        struct Pair { small: u8, wide: u64 }
        struct Ledger { tag: u8, entry: Option<Pair>, status: Option<u32> }
        fn build(value: u64) -> Ledger = Ledger {
            tag: 7, entry: .Some(Pair { small: 3, wide: value }), status: .Some(9)
        };
        fn clear(items: &mut [Ledger]) -> i32 {
            items[0].entry = .None;
            items[0].status = .Some(21);
            return items[0].tag as i32;
        }
        fn add(before: Option<Pair>, extra: i32) -> i32 = match before {
            .Some(entry) => (entry.wide as i32) + extra,
            .None => 0,
        };
        fn wrap(value: Ledger) -> Option<Ledger> = .Some(value);
        pub fn main() -> i32 {
            assert(build(10).status == .Some(9));
            var items = [build(35), build(1)];
            let result = add(items[0].entry, clear(&mut items));
            assert(items[0].entry == .None);
            assert(items[0].status == .Some(21));
            assert(items[1].status == .Some(9));
            let checked = match wrap(items[1]) {
                .Some(item) => item.status == .Some(9),
                .None => false,
            };
            assert(checked);
            return result;
        }
    "#;
    compare(source);
    if cfg!(feature = "llvm") {
        compare_shared(
            source,
            vec![BuildOptions {
                function_backend: [
                    ("build".to_owned(), segel_native::Backend::Llvm),
                    ("clear".to_owned(), segel_native::Backend::Llvm),
                ]
                .into(),
                use_ir_lowering: true,
                ..BuildOptions::new(Optimization::Speed)
            }],
        );
    }
}

#[test]
fn affine_enum_fields_can_be_replaced_and_moved_with_the_enclosing_struct() {
    compare(
        r#"
        struct noncopy Ticket { id: u64 }
        struct Entry { field: Option<Ticket>, status: u32 }
        fn next(value: Entry) -> Entry = value;
        pub fn main() -> i32 {
            var entry = Entry { field: .Some(Ticket { id: 8 }), status: 42 };
            entry.field = .None;
            let replacement = Ticket { id: 2 };
            entry.field = .Some(replacement);
            return next(entry).status as i32;
        }
    "#,
    );
}

#[test]
fn utf8_library_matches_rust_scalar_decoding_and_malformed_input() {
    let mut values = [
        vec![],
        b"ascii".to_vec(),
        b"a\0b".to_vec(),
        "\u{7f}\u{80}\u{7ff}\u{800}\u{d7ff}\u{e000}\u{ffff}\u{10000}\u{10ffff}"
            .as_bytes()
            .to_vec(),
        vec![0x80],
        vec![0xc0, 0x80],
        vec![0xed, 0xa0, 0x80],
        vec![0xf4, 0x90],
        vec![0xe0, 0x80],
        vec![0xf0, 0x90, 0x80],
        vec![0xe2, 0x82, b'A'],
        vec![b'O', b'K', 0xe2, 0x82],
        vec![0xfe],
        vec![0xff],
    ]
    .to_vec();
    let mut state = 419u32;
    for length in (1..8).cycle().take(112) {
        let bytes = (0..length)
            .map(|_| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                (state >> 24) as u8
            })
            .collect();
        values.push(bytes);
    }
    let mut source = include_str!("../../../stdlib/utf8.sg").to_owned();
    source.push_str("\npub fn main() -> i32 {\n");
    for bytes in values {
        source.push_str("{ let bytes = b\"");
        for byte in &bytes {
            write!(source, "\\x{byte:02x}").unwrap();
        }
        source.push_str("\";");
        match std::str::from_utf8(&bytes) {
            Ok(text) => {
                writeln!(
                    source,
                    "assert(count(&bytes) == .Ok({}));",
                    text.chars().count()
                )
                .unwrap();
                writeln!(source, "assert(complete_prefix(&bytes) == .Ok(Prefix {{ byte_len: {}, scalars: {} }}));",
                    bytes.len(), text.chars().count()).unwrap();
                for (index, scalar) in text.char_indices() {
                    let next = index + scalar.len_utf8();
                    let value = scalar as u32;
                    writeln!(source, "assert(decode(&bytes, {index}) == .Ok(Scalar {{ value: {value}, next: {next} }}));").unwrap();
                }
            }
            Err(error) => {
                let expected = if error.error_len().is_some() {
                    "Invalid"
                } else {
                    "Incomplete"
                };
                writeln!(source, "assert(count(&bytes) == .Err(.{expected}));").unwrap();
                writeln!(
                    source,
                    "assert(decode(&bytes, {}) == .Err(.{expected}));",
                    error.valid_up_to()
                )
                .unwrap();
                if error.error_len().is_none() {
                    let valid = error.valid_up_to();
                    let count = std::str::from_utf8(&bytes[..valid])
                        .unwrap()
                        .chars()
                        .count();
                    writeln!(source, "assert(complete_prefix(&bytes) == .Ok(Prefix {{ byte_len: {valid}, scalars: {count} }}));").unwrap();
                } else {
                    source.push_str("assert(complete_prefix(&bytes) == .Err(.Invalid));");
                }
            }
        }
        source.push_str("assert(decode(&bytes, bytes.len) == .Err(.End));");
        source.push_str("assert(decode(&bytes, bytes.len + 1) == .Err(.OffsetOutOfRange)); }\n");
    }
    source.push_str("return 0; }");
    compare(&source);
}

#[test]
fn comparison_widening_preserves_checked_operand_arithmetic() {
    compare(
        r#"
        fn less(offset: u32, count: usize) -> bool = offset < count;
        pub fn main() -> i32 {
            assert(less(4294967295, 4294967296));
            assert(4294967295u32 > -1i64);
            return 42;
        }
    "#,
    );
    compare(
        r#"
        fn less(offset: u8, count: usize) -> bool = (offset + 1) < count;
        pub fn main() -> i32 { if less(255, 1000) { return 0; } return 1; }
    "#,
    );
}

#[test]
fn byte_strings_lower_as_fixed_arrays_including_large_and_odd_sized_values() {
    for size in [0, 1, 7, 8, 15, 16, 31, 32, 33, 39, 64, 129, 4097] {
        let contents = (0..size)
            .map(|index| (index * 17 + 253) as u8)
            .collect::<Vec<_>>();
        let mut literal = String::new();
        for byte in &contents {
            write!(literal, "\\x{byte:02x}").unwrap();
        }
        compare(&format!(
            r#"
            fn matches_pattern(bytes: &[u8]) -> bool {{
                for (i in 0..bytes.len) {{
                    let expected = ((i * 17 + 253) & 255) as u8;
                    if (bytes[i] != expected) return false;
                }}
                return true;
            }}
            pub fn main() -> i32 {{
                let bytes = b"{literal}";
                assert(bytes.len == {size} && matches_pattern(&bytes));
                return 0;
            }}
        "#
        ));
    }
    compare(
        r#"
        pub fn main() -> i32 {
            var bytes: [u8; _] = b"SG\0\n\r\t\\\"\x80\xFF";
            let expected = [83u8, 71, 0, 10, 13, 9, 92, 34, 128, 255];
            assert(bytes == expected);
            bytes[0] = 0;
            assert(bytes[0] == 0);
            return 0;
        }
    "#,
    );
}

#[test]
fn explicit_integer_conversions_preserve_low_bits_and_operand_traps() {
    compare(
        r#"
        fn low(word: u64) -> i8 = core::trunc_cast::<i8>(word);
        fn signed(word: u32) -> i32 = core::bit_cast::<i32>(word);
        pub fn main() -> i32 {
            assert(low(0xffff_ffff_ffff_ff80) == -128i8);
            assert(core::trunc_cast::<u8>(-257i16) == 255);
            assert(core::trunc_cast::<u16>(0xabcd_e012u32) == 0xe012);
            assert(core::trunc_cast::<i32>(0x0000_0000_ffff_ffffu64) == -1);
            assert(core::bit_cast::<u8>(-1i8) == 255);
            assert(core::bit_cast::<u16>(-1i16) == 65535);
            assert(signed(0x8000_0000) == -0x80000000i32);
            assert(core::bit_cast::<isize>(0xffff_ffff_ffff_ffffu64) == -1);
            assert(core::checked_cast::<u8>(42u16) == 42);
            return 0;
        }
    "#,
    );
    compare("pub fn main() -> i32 = core::trunc_cast::<i32>(7u64 / 0);");
    compare("pub fn main() -> i32 = core::bit_cast::<i32>(7u32 / 0);");
    compare("pub fn main() -> i32 = (0xffu8 as i8) as i32;");
}

#[test]
fn byte_literals_preserve_the_escaped_bits() {
    compare(
        r#"
        fn main() -> i32 {
            assert(b'A' == 65 && b'\xFF' == 255 && b'\0' == 0);
            assert(b'\'' == 39 && b'\\' == 92 && b'"' == 34);
            assert(b'\t' == 9 && b'\n' == 10 && b'\r' == 13);
            return 0;
        }
    "#,
    );
}

#[test]
fn optimization_island_speed_fn_on_noopt_base_matches_model() {
    // `square` is compiled at Speed while everything else is None.
    compare_islands(
        r#"
        fn square(x: i32) -> i32 { return x * x; }
        pub fn main() -> i32 {
            let n = square(12345);
            return n % 1000;
        }
    "#,
        &[("square", Optimization::Speed)],
    );
}

#[test]
fn optimization_island_none_fn_on_speed_base_matches_model() {
    // `cube` is compiled at None while everything else is Speed.
    compare_islands(
        r#"
        fn cube(x: i32) -> i32 { return x * x * x; }
        pub fn main() -> i32 {
            let n = cube(42);
            return n % 1000;
        }
    "#,
        &[("cube", Optimization::None)],
    );
}

#[test]
fn optimization_island_multiple_fns_matches_model() {
    compare_islands(
        r#"
        fn add(a: i32, b: i32) -> i32 { return a + b; }
        fn mul(a: i32, b: i32) -> i32 { return a * b; }
        pub fn main() -> i32 {
            return mul(add(10, 20), add(3, 4));
        }
    "#,
        &[("add", Optimization::Speed), ("mul", Optimization::None)],
    );
}

#[test]
fn optimization_island_trap_preserved_in_island_fn() {
    // The division trap occurs inside the islanded `divide` function.
    compare_islands(
        r#"
        fn divide(a: i32, b: i32) -> i32 { return a / b; }
        pub fn main() -> i32 {
            return divide(10, 0);
        }
    "#,
        &[("divide", Optimization::Speed)],
    );
}

#[cfg(feature = "llvm")]
use segel_native::llvm_backend;

#[cfg(feature = "llvm")]
fn compare_llvm(source: &str) {
    let module =
        segel_frontend::check(source).unwrap_or_else(|failure| panic!("{failure:?}\n{source}"));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits {
            fuel: 2_000_000,
            ..Limits::default()
        },
    );
    let temp = tempfile::tempdir().unwrap();
    let exe = temp.path().join("program");
    llvm_backend::emit_executable(&module, &exe).unwrap();
    run_checked(&exe, &expected);
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_backend_scalar_return_matches_model() {
    compare_llvm("pub fn main() -> i32 { return 42; }");
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_backend_binary_arithmetic_matches_model() {
    compare_llvm("pub fn main() -> i32 { return 3 + 4 * 2 - 1; }");
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_backend_if_and_while_matches_model() {
    compare_llvm(
        r#"
        pub fn main() -> i32 {
            var x = 0;
            var i = 0;
            while (i < 5) {
                x = x + i;
                i = i + 1;
            }
            return x;
        }
    "#,
    );
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_backend_assert_trap_matches_model() {
    compare_llvm("pub fn main() -> i32 { assert(false); return 0; }");
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_backend_cast_matches_model() {
    compare_llvm("pub fn main() -> i32 { return (300u16 as u8) as i32; }");
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_backend_function_call_matches_model() {
    compare_llvm(
        r#"
        fn add(a: i32, b: i32) -> i32 { return a + b; }
        fn mul(a: i32, b: i32) -> i32 { return a * b; }
        pub fn main() -> i32 {
            return mul(add(10, 20), add(3, 4));
        }
    "#,
    );
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_backend_enum_variant_matches_model() {
    compare_llvm(
        r#"
        enum Color { Red, Green, Blue }
        fn pick_red() -> Color = .Red;
        fn pick_green() -> Color = .Green;
        pub fn main() -> i32 {
            let c1: Color = pick_red();
            let c2: Color = pick_green();
            assert(c1 != c2 && c1 == .Red);
            return 42;
        }
    "#,
    );
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_backend_enum_call_chain_matches_model() {
    compare_llvm(
        r#"
        enum Color { Red, Green, Blue }
        fn pick(which: u32) -> Color {
            if (which == 0) return .Red;
            return .Blue;
        }
        pub fn main() -> i32 {
            let c: Color = pick(0);
            assert(c == .Red && pick(7) == .Blue);
            return 42;
        }
    "#,
    );
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_backend_packed_struct_matches_model() {
    compare_llvm(
        r#"
        struct Point { x: u16, y: u16 }
        fn make_point(x: u16, y: u16) -> Point { return Point { x: x, y: y }; }
        pub fn main() -> i32 {
            let p = make_point(3, 4);
            return ((p.x as u32) + (p.y as u32)) as i32;
        }
    "#,
    );
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_backend_struct_set_field_matches_model() {
    compare_llvm(
        r#"
        struct Point { x: u16, y: u16 }
        pub fn main() -> i32 {
            var p = Point { x: 1, y: 2 };
            p.x = 10;
            p.y = 20;
            return ((p.x as u32) + (p.y as u32)) as i32;
        }
    "#,
    );
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_backend_nonpacked_struct_matches_model() {
    compare_llvm(
        r#"
        struct Big { a: u32, b: u32, c: u32, d: u32, e: u32 }
        fn sum(big: Big) -> u32 {
            return big.a + big.b + big.c + big.d + big.e;
        }
        pub fn main() -> i32 {
            var b = Big { a: 1, b: 2, c: 3, d: 4, e: 5 };
            return sum(b) as i32;
        }
    "#,
    );
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_backend_array_element_access_matches_model() {
    compare_llvm(
        r#"
        pub fn main() -> i32 {
            var data: [u32; 5] = [10, 20, 30, 40, 50];
            return data[2] as i32;
        }
    "#,
    );
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_backend_array_set_element_matches_model() {
    compare_llvm(
        r#"
        pub fn main() -> i32 {
            var data: [u32; 5] = [10, 20, 30, 40, 50];
            data[2] = 99;
            return data[2] as i32;
        }
    "#,
    );
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_backend_array_fill_matches_model() {
    compare_llvm(
        r#"
        pub fn main() -> i32 {
            var data: [u32; 4] = [7; 4];
            return (data[0] + data[1] + data[2] + data[3]) as i32;
        }
    "#,
    );
}

#[cfg(feature = "llvm")]
fn compare_hybrid(source: &str, llvm_fns: &[&str]) {
    let module =
        segel_frontend::check(source).unwrap_or_else(|failure| panic!("{failure:?}\n{source}"));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits {
            fuel: 2_000_000,
            ..Limits::default()
        },
    );
    let temp = tempfile::tempdir().unwrap();
    let exe = temp.path().join("program");
    let mut function_backend = std::collections::BTreeMap::new();
    for fn_name in llvm_fns {
        function_backend.insert(fn_name.to_string(), segel_native::Backend::Llvm);
    }
    let options = segel_native::BuildOptions {
        optimization: Optimization::None,
        backend: segel_native::Backend::Cranelift,
        function_optimization: std::collections::BTreeMap::new(),
        function_backend,
        llvm_island: None,
        use_ir_lowering: false,
    };
    segel_native::executable_with_options(&module, options, &exe).unwrap();
    run_checked(&exe, &expected);
}

#[cfg(feature = "llvm")]
#[test]
fn hybrid_split_add_llvm_matches_model() {
    compare_hybrid(
        r#"
        fn add(a: i32, b: i32) -> i32 { return a + b; }
        pub fn main() -> i32 { return add(20, 22); }
    "#,
        &["add"],
    );
}

#[cfg(feature = "llvm")]
#[test]
fn hybrid_split_mul_llvm_matches_model() {
    compare_hybrid(
        r#"
        fn mul(a: i32, b: i32) -> i32 { return a * b; }
        pub fn main() -> i32 { return mul(6, 7); }
    "#,
        &["mul"],
    );
}

#[cfg(feature = "llvm")]
#[test]
fn hybrid_main_on_llvm_matches_model() {
    compare_hybrid(
        r#"
        pub fn main() -> i32 {
            var x: i32 = 0;
            var i: i32 = 0;
            while (i < 10) {
                x = x + i;
                i = i + 1;
            }
            return x;
        }
    "#,
        &["main"],
    );
}

#[cfg(feature = "llvm")]
#[test]
fn hybrid_multiple_fns_split_matches_model() {
    compare_hybrid(
        r#"
        fn add(a: i32, b: i32) -> i32 { return a + b; }
        fn mul(a: i32, b: i32) -> i32 { return a * b; }
        pub fn main() -> i32 {
            return add(mul(3, 4), mul(5, 6));
        }
    "#,
        &["add", "mul"],
    );
}

fn shared_profiles() -> Vec<BuildOptions> {
    let mut modes = Vec::new();
    for optimization in [Optimization::None, Optimization::Speed] {
        modes.push(BuildOptions {
            use_ir_lowering: true,
            ..BuildOptions::new(optimization)
        });
        if cfg!(feature = "llvm") {
            modes.push(BuildOptions {
                backend: segel_native::Backend::Llvm,
                ..BuildOptions::new(optimization)
            });
        }
    }
    modes
}

fn compare_shared(source: &str, modes: Vec<BuildOptions>) {
    let checked =
        segel_frontend::check(source).unwrap_or_else(|error| panic!("{error:?}\n{source}"));
    let expected = evaluate(
        checked.program(),
        checked.entry().unwrap(),
        &[],
        Limits::default(),
    );
    compare_lowered(source, &checked, expected, modes);
}

fn compare_lowered(
    source: &str,
    checked: &segel_frontend::Module,
    expected: Result<Value, Failure>,
    modes: Vec<BuildOptions>,
) {
    use segel_native::{
        interpreter::{ExecResult, Interpreter, RuntimeValue},
        lower_to_ir,
    };
    let entry = checked.entry().unwrap();
    let ir = lower_to_ir(checked).unwrap_or_else(|error| panic!("{error}\n{source}"));
    let expected_ir = match &expected {
        Ok(value) => ExecResult::Return(RuntimeValue::from_core(value).unwrap()),
        Err(Failure::Trap { kind, span }) => ExecResult::Trap {
            kind: *kind,
            span: *span,
        },
        other => panic!("unexpected oracle result {other:?}"),
    };
    for optimize in [false, true] {
        let mut ir = ir.clone();
        if optimize {
            segel_ir::optimize::functions(&mut ir, |_| true);
            ir.verify().unwrap();
        }
        let vm = Interpreter::new(ir, 2_000_000, 256);
        assert_eq!(vm.call(entry, vec![]), expected_ir, "{source}");
    }
    let temp = tempfile::tempdir().unwrap();
    let exe = temp.path().join("program");
    for mode in modes {
        executable_with_options(checked, mode.clone(), &exe)
            .unwrap_or_else(|error| panic!("{error}\n{mode:?}\n{source}"));
        run_checked(&exe, &expected);
    }
}

#[test]
fn native_and_model_traps_follow_relocated_unchanged_functions() {
    let head = "fn adjustment(n: i32) -> i32 = n + 1;";
    let edited_head = "fn adjustment(n: i32) -> i32 = n + 12345;";
    let rest = "\nfn divide(n: i32) -> i32 = 42 / n;\npub fn main() -> i32 = divide(adjustment(0) - adjustment(0));";
    let mut module = segel_frontend::check(&format!("{head}{rest}")).unwrap();
    let result = module
        .recheck_bodies(&[segel_frontend::BodyCandidate {
            index: 0,
            declaration_start: 0,
            source: edited_head,
        }])
        .unwrap()
        .unwrap();
    assert!(result.relocated);
    let fresh = segel_frontend::check(&format!("{edited_head}{rest}")).unwrap();
    let expected = evaluate(
        fresh.program(),
        fresh.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert!(matches!(
        expected,
        Err(Failure::Trap {
            kind: segel_core::Trap::DivisionByZero,
            ..
        })
    ));
    let actual = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, actual);
    let mut modes = shared_profiles();
    modes.push(BuildOptions::default());
    let directory = tempfile::tempdir().unwrap();
    let executable = directory.path().join("moved");
    for mode in modes {
        executable_with_options(&module, mode, &executable).unwrap();
        run_checked(&executable, &expected);
    }
}

#[test]
fn shared_scalar_checks_preserve_width_signedness_and_first_trap() {
    for body in [
        "let x: i8 = -128; return (-x) as i32;",
        "let x: u8 = 255; return (x + 1) as i32;",
        "let x: i8 = -128; return (x % -1) as i32;",
        "let x: i8 = -128; return (x / 0) as i32;",
        "let x: u16 = 65000; return (x * 2) as i32;",
        "let x: u64 = 0xffff_ffff_ffff_ffff; return (x * x) as i32;",
        "let x: u8 = 255; return (x as i8) as i32;",
        "let x: i8 = -1; return (x as u16) as i32;",
        "let x: i16 = 255; return (x as u8) as i32;",
        "let x: u64 = 0xffff_ffff_ffff_ffff; return (x as i64) as i32;",
        "let x: u8 = 1; return (x << 256) as i32;",
        "let x: i16 = -1000; assert((x >> 9) == -2); return (x / 9) as i32;",
        "let a = false && 1 / 0 == 0; let b = true || 1 / 0 == 0; assert(!a && b); return 42;",
        "let x: i8 = -128; return core::saturating_sub(x, 101) as i32;",
        "let x: u64 = 0xffff_ffff_ffff_ffff; assert(core::saturating_add(x, x) == x); return 42;",
        "let x: u8 = 200; return core::rotate_left(x, 264) as i32;",
        "let x: u8 = 200; return core::pop_count(x) as i32;",
    ] {
        compare_shared(
            &format!("pub fn main() -> i32 {{ {body} }}"),
            shared_profiles(),
        );
    }
}

#[test]
fn shared_arrays_check_width_and_address_before_right_operand() {
    for body in [
        "var a: [u16; 257] = [5; 257]; let b: [u16; 257] = [5; 257]; a[256] = 42; assert(a != b); a[256] = 5; assert(a == b); return 42;",
        "let a: [u16; 0] = []; let b: [u16; 0] = []; assert(a == b); return 42;",
        "var data: [u16; 3] = [7; 3]; data[1] += 20; assert(data[0] == 7 && data[2] == 7); return data[1] as i32;",
        "var data: [u16; 0] = [8; 0]; return data[0] as i32;",
        "var data: [u16; 1] = [7]; data[1] += (1u16 / 0); return 0;",
        "var data: [u16; 1] = [65535]; data[0] += 1; return 0;",
        "var data: [u64; 3] = [1, 2, 3]; data[2] = 42; return data[2] as i32;",
        "var data: [bool; 3] = [true; 3]; data[2] = false; assert(data[0] && !data[2]); return 42;",
        "var data = b\"1234\"; return core::load_be::<u32>(data, 1) as i32;",
        "var index = 0usize; if (true) { index = 8; } let values = [42]; return values[index];",
    ] {
        compare_shared(
            &format!("pub fn main() -> i32 {{ {body} }}"),
            shared_profiles(),
        );
    }
    compare_shared(
        r#"
        fn lookup(index: i8) -> i32 {
            let wide = core::bit_cast::<usize>(index as i64);
            let values: [i32; 256] = [42; 256];
            return values[wide];
        }
        pub fn main() -> i32 = lookup(-1);
        "#,
        shared_profiles(),
    );
    for body in [
        "if (i < data.len) { return core::load_be::<u16>(data, i) as i32; }",
        "if (i < data.len) { i += 1; return data[i] as i32; }",
    ] {
        compare_shared(
            &format!(
                "fn read(data: &[u8]) -> i32 {{ var i = 0usize; {body} return 0; }}
                 pub fn main() -> i32 {{ let data = b\"A\"; return read(&data); }}"
            ),
            shared_profiles(),
        );
    }
}

#[test]
fn shared_returns_run_postconditions_and_while_edges() {
    for source in [
        "fn f(x: i32) -> i32 ensures(result > 0) { if (x > 0) return x; return -1; } pub fn main() -> i32 = f(0);",
        "fn step(x: i32) -> i32 { while (x < 0) { return -x; } return x; } pub fn main() -> i32 = step(42);",
        "pub fn main() -> i32 { var i = 0; var sum = 0; while (i < 100) { i += 1; if (i == 25) break; if (i == 3) continue; sum += i; } return sum; }",
    ] {
        compare_shared(source, shared_profiles());
    }
}

#[test]
fn shared_integer_kernel_matches_reference_for_10000_seeded_inputs() {
    let source = r#"
        fn mix(value: u64) -> u64 {
            let x: i16 = core::bit_cast::<i16>(core::trunc_cast::<u16>(value));
            let y: i16 = core::bit_cast::<i16>(core::trunc_cast::<u16>(value >> 32));
            let shift = (value & 15) as usize;
            let low = core::bit_cast::<u16>(core::saturating_add(x, y)) as u64;
            let high = core::bit_cast::<u16>(core::wrapping_mul(x, y)) as u64;
            let signed = core::bit_cast::<u16>((x >> shift) / 7) as u64;
            let word = core::rotate_left(value, shift);
            if (x < y) { return word ^ (high << 16) ^ low ^ signed; }
            return (word >> shift) ^ high ^ (low << 32) ^ signed;
        }
    "#;
    compare_seeded_kernel(source, 10_000, 0x6ace43f5ddcf343b, &["mix", "main"]);
}

#[test]
fn shared_aggregate_kernel_matches_reference_for_2048_seeded_inputs() {
    let source = r#"
        struct Record { amount: i16, marked: bool }
        fn update(records: &mut [Record], input: u64) -> Option<Record> {
            let slot = (input & 1) as usize;
            let saved = records[slot];
            if ((input & 4) == 0) return .None;
            let delta = core::bit_cast::<i16>(core::trunc_cast::<u16>(input >> 32));
            records[slot].amount = core::saturating_add(saved.amount, delta);
            let other = slot ^ 1;
            records[other].marked = !records[other].marked;
            return .Some(saved);
        }
        fn bits(record: Record) -> u64 {
            var total = core::bit_cast::<u16>(record.amount) as u64;
            if (record.marked) { total = total | 65536; }
            return total;
        }
        fn mix(input: u64) -> u64 {
            var records = [
                Record { amount: 314, marked: true },
                Record { amount: -32760, marked: true },
                Record { amount: 32760, marked: false },
                Record { amount: -117, marked: false }
            ];
            let saved = update(&mut records[1..3], input);
            let prefix = match (saved) {
                .Some(record) => bits(record),
                .None => 131071u64,
            };
            assert(records[0].amount == 314 && records[0].marked);
            assert(records[3].amount == -117 && !records[3].marked);
            return (prefix << 36) | (bits(records[2]) << 18) | bits(records[1]);
        }
    "#;
    compare_seeded_kernel(source, 2_048, 0x7d6352a14bf15983, &["update", "mix"]);
}

fn compare_seeded_kernel(source: &str, count: u64, seed: u64, llvm_functions: &[&str]) {
    use segel_core::Type;
    use segel_native::interpreter::{ExecResult, Interpreter, RuntimeValue};

    let checked = segel_frontend::check(source).unwrap();
    let function = checked
        .program()
        .functions
        .iter()
        .position(|function| function.name == "mix")
        .unwrap();
    let ir = segel_native::lower_to_ir(&checked).unwrap();
    let plain = Interpreter::new(ir.clone(), 10_000, 32);
    let mut ir = ir;
    segel_ir::optimize::functions(&mut ir, |_| true);
    let optimized = Interpreter::new(ir, 10_000, 32);
    let mut checksum = 0u64;
    let mut state = seed;
    for _ in 0..count {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let expected = evaluate(
            checked.program(),
            function,
            &[Value::Int(Type::U64, state)],
            Limits::default(),
        )
        .unwrap();
        let Value::Int(Type::U64, bits) = expected else {
            panic!("{expected:?}");
        };
        let expected = ExecResult::Return(RuntimeValue::U64(bits));
        assert_eq!(
            plain.call(function, vec![RuntimeValue::U64(state)]),
            expected,
            "input {state:#018x}"
        );
        assert_eq!(
            optimized.call(function, vec![RuntimeValue::U64(state)]),
            expected,
            "input {state:#018x}"
        );
        checksum = checksum.rotate_left(1) ^ bits;
    }
    let source = format!(
        "{source}
        pub fn main() -> i32 {{
            var state: u64 = {seed};
            var checksum: u64 = 0;
            for (i in 0..{count}) {{
                state = state ^ (state << 13);
                state = state ^ (state >> 7);
                state = state ^ (state << 17);
                checksum = core::rotate_left(checksum, 1) ^ mix(state);
            }}
            assert(checksum == {checksum});
            return 0;
        }}
    "
    );
    let checked =
        segel_frontend::check(&source).unwrap_or_else(|error| panic!("{error:?}\n{source}"));
    let temp = tempfile::tempdir().unwrap();
    let exe = temp.path().join("program");
    let mut profiles = shared_profiles();
    if cfg!(feature = "llvm") {
        for &name in llvm_functions {
            let mut options = BuildOptions::new(Optimization::Speed);
            options
                .function_backend
                .insert(name.into(), segel_native::Backend::Llvm);
            profiles.push(options);
        }
    }
    for options in profiles {
        executable_with_options(&checked, options.clone(), &exe)
            .unwrap_or_else(|error| panic!("{options:?}: {error}"));
        run_checked(&exe, &Ok(Value::Int(Type::I32, 0)));
    }
}

#[test]
fn shared_large_fixed_arrays_link_in_freestanding_executables() {
    let bytes = "abcdefgh".repeat(128);
    let source = format!(
        r#"
        pub fn main() -> i32 {{
            var bytes = b"{bytes}";
            var zeros: [u8; 512] = [0; 512];
            for (i in 0..512usize) {{
                zeros[i] = bytes[i + 512];
            }}
            assert(zeros[511] == bytes[1023]);
            return zeros[510] as i32;
        }}
    "#
    );
    compare_shared(&source, shared_profiles());
}

#[test]
fn scoped_buffers_release_on_every_control_flow_exit() {
    let source = r#"
        fn returning(data: &[u8], early: bool) -> i32 ensures(result == 42) {
            with core::alloc(131072) as buf {
                assert(data[0] == 41);
                assert(buf[4096] == 0);
                buf[4096] = 42;
                if (early) {
                    let snapshot = buf[4096] as i32;
                    free(buf);
                    return snapshot;
                }
                return buf[4096] as i32;
            }
        }

        pub fn main() -> i32 {
            let data = b")";
            for (i in 0..48) {
                assert(returning(&data, (i & 1) == 0) == 42);
                while (true) {
                    with core::alloc(131072) as buf {
                        assert(buf[65536] == 0);
                        buf[65536] = 1;
                        break;
                    }
                }
                with core::alloc(131072) as buf {
                    assert(buf[1337] == 0);
                    buf[1337] = 99;
                    if ((i & 1) == 1) continue;
                    free(buf);
                }
            }
            return 42;
        }
    "#;
    let typed = source
        .replace("core::alloc(131072)", "core::alloc<u64>(16384)")
        .replace("[65536]", "[8192]");
    for source in [source, &typed] {
        check_scoped_release(source);
    }
}

fn check_scoped_release(source: &str) {
    use segel_native::interpreter::{ExecResult, Interpreter, RuntimeValue};

    let checked = segel_frontend::check(source).unwrap();
    let expected = evaluate(
        checked.program(),
        checked.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected.unwrap(), Value::Int(segel_core::Type::I32, 42));
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("cleanup");
    let mut modes = shared_profiles();
    modes.extend([Optimization::None, Optimization::Speed].map(BuildOptions::new));
    if cfg!(feature = "llvm") {
        let mut mixed = BuildOptions::default();
        mixed
            .function_backend
            .insert("returning".into(), segel_native::Backend::Llvm);
        modes.push(mixed);
    }
    for mode in modes {
        executable_with_options(&checked, mode.clone(), &exe).unwrap();
        let output = Command::new("bash")
            .args(["-c", "ulimit -v 12000 && exec \"$1\"", "cleanup"])
            .arg(&exe)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(42), "{mode:?} {output:?}");
        assert!(output.stderr.is_empty());
    }
    for optimized in [false, true] {
        let mut ir = segel_native::lower_to_ir(&checked).unwrap();
        if optimized {
            segel_ir::optimize::functions(&mut ir, |_| true);
        }
        let vm = Interpreter::new(ir, 2_000_000, 256).with_memory_limit(140_000);
        assert_eq!(
            vm.call(checked.entry().unwrap(), vec![]),
            ExecResult::Return(RuntimeValue::I32(42))
        );
    }
}

#[test]
fn typed_scoped_storage_preserves_snapshots_and_checks_byte_limits() {
    compare(include_str!("../../../examples/typed-scratch.sg"));
    compare(
        r#"
        pub fn main() -> i32 {
            with core::alloc<bool>(0) as empty { assert(empty.len == 0); }
            with core::alloc<i16>(2) as words {
                words[0] = -42;
                assert(words[1] == 0);
                return -words[0] as i32;
            }
        }
    "#,
    );
    compare(
        r#"
        pub fn main() -> i32 {
            with core::alloc<u64>(131073) as words { return words[0] as i32; }
        }
    "#,
    );
    compare(
        r#"
        pub fn main() -> i32 {
            with core::alloc<u64>(18446744073709551615) as words { return words[0] as i32; }
        }
    "#,
    );
}

#[test]
fn typed_boxes_transfer_across_calls_and_release_on_every_normal_exit() {
    let source = r#"
        enum Fault { Stop }
        fn make(value: u64) -> Box<u64> {
            with core::box<u64>(value) as item { return item; }
        }
        fn transfer(item: Box<u64>) -> Box<u64> = item;
        fn read(item: Box<u64>, adjustment: u64) -> i32 {
            with core::open_box(item) as cell {
                cell[0] += adjustment;
                return cell[0] as i32;
            }
        }
        fn stop() -> Result<u64, Fault> = .Err(.Stop);
        fn propagate() -> Result<i32, Fault> {
            let pending = make(7);
            return .Ok(read(pending, stop()?));
        }
        fn leave(early: bool) -> () {
            let temporary = make(9);
            if early { core::drop_box(temporary); return; }
        }
        pub fn main() -> i32 {
            assert(propagate() == .Err(.Stop));
            leave(true);
            leave(false);
            for i in 0usize..2 {
                let scratch = make(9);
                if i == 0 { continue; }
                break;
            }
            var item = make(41);
            item = transfer(item);
            with core::box<u64>(17) as replacement {
                item = replacement;
                assert(false);
            } else {
                assert(true);
            }
            return read(item, 1);
        }
    "#;
    let module = segel_frontend::check(source)
        .unwrap()
        .with_heap_budget(Some(8));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    modes.push(BuildOptions::default());
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("transfer".to_owned(), segel_native::Backend::Llvm)].into(),
            use_ir_lowering: true,
            ..BuildOptions::new(Optimization::Speed)
        });
    }
    compare_lowered(source, &module, expected, modes);
}

#[test]
fn native_box_allocation_recovers_from_address_space_exhaustion() {
    let source = r#"
        fn fill(depth: u32) -> i32 {
            with core::box<u64>(depth as u64) as item {
                if depth == 8192 { return 1; }
                let outcome = fill(depth + 1);
                core::drop_box(item);
                return outcome;
            } else {
                return 42;
            }
        }
        fn fill_slice(depth: u32) -> i32 {
            with core::box<[u64]>(16384) as items {
                if depth == 128 { return 1; }
                let outcome = fill_slice(depth + 1);
                core::drop_box(items);
                return outcome;
            } else {
                return 42;
            }
        }
        pub fn main() -> i32 {
            assert(fill(0) == 42);
            assert(fill_slice(0) == 42);
            with core::box<[u64]>(16384) as items {
                with &items as view { assert(view.len == 16384); }
            }
            with core::box<u64>(42) as item {
                with core::open_box(item) as cell { return cell[0] as i32; }
            }
        }
    "#;
    let module = segel_frontend::check(source).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let executable = tmp.path().join("box-pressure");
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [
                ("fill".to_owned(), segel_native::Backend::Llvm),
                ("fill_slice".to_owned(), segel_native::Backend::Llvm),
            ]
            .into(),
            use_ir_lowering: true,
            ..BuildOptions::default()
        });
    }
    for mode in modes {
        executable_with_options(&module, mode.clone(), &executable).unwrap();
        let output = Command::new("bash")
            .args([
                "-c",
                "ulimit -v 6000 && ulimit -s 2048 && exec \"$1\"",
                "pressure",
            ])
            .arg(&executable)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(42), "{mode:?} {output:?}");
        assert!(output.stderr.is_empty(), "{mode:?} {output:?}");
    }
}

#[test]
fn box_loans_restore_ownership_on_fallthrough_loop_control_and_return() {
    let source = r#"
        fn add(cell: &mut [u64], n: u64) -> () { cell[0] += n; }
        fn read(item: Box<u64>) -> u64 {
            with &item as cell {
                let second: &[u64] = &item;
                assert(cell[0] == second[0]);
                return second[0];
            }
        }
        pub fn main() -> i32 {
            with core::box<u64>(39) as item {
                for i in 0usize..3 {
                    let cell = &mut item;
                    add(cell, 1);
                    if i < 2 { continue; }
                    break;
                }
                with &item as cell { assert(cell[0] == 42); }
                return read(item) as i32;
            }
        }
    "#;
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("add".to_owned(), segel_native::Backend::Llvm)].into(),
            use_ir_lowering: true,
            ..BuildOptions::default()
        });
    }
    compare_shared(source, modes);
}

#[test]
fn boxes_hold_nested_structs_and_wide_enums_with_layout_sized_charges() {
    let source = r#"
        struct Pair { tag: u8, count: u64 }
        struct Record { data: Pair, status: Option<u64> }
        enum Entry { Missing, Ready(Record) }
        fn make(data: Record) -> Box<Entry> {
            with core::box<Entry>(.Ready(data)) as item { return item; }
        }
        fn tally(data: &[Entry]) -> i32 {
            return match data[0] {
                .Missing => 0,
                .Ready(record) => (record.data.tag as i32) + (record.data.count as i32),
            };
        }
        fn attempt() -> i32 {
            var data = Record { data: Pair { tag: 1, count: 41 }, status: .Some(5) };
            var item = make(data);
            data.data.count = 0;
            with &item as cell { assert(tally(cell) == 42); }
            with core::box<u8>(1) as extra {
                core::drop_box(extra);
                return -1;
            } else {
                assert(true);
            }
            with &mut item as cell { cell[0] = .Missing; }
            with &item as cell { assert(tally(cell) == 0); }
            core::drop_box(item);
            with core::box<Record>(data) as record {
                with core::open_box(record) as cell {
                    assert(cell[0].status == .Some(5));
                    cell[0].data.count = 40;
                    return (cell[0].data.tag as i32) + (cell[0].data.count as i32);
                }
            }
        }
        pub fn main() -> i32 = attempt() + 1;
    "#;
    // The wide enum occupies a tag word plus the 32-byte Record.
    let module = segel_frontend::check(source)
        .unwrap()
        .with_heap_budget(Some(40));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("make".to_owned(), segel_native::Backend::Llvm)].into(),
            use_ir_lowering: true,
            ..BuildOptions::default()
        });
    }
    compare_lowered(source, &module, expected, modes);
}

#[test]
fn boxed_slices_move_grow_and_recover_without_losing_the_original() {
    let source = r#"
        fn empty() -> Box<[u16]> {
            with core::box<[u16]>(0) as buffer { return buffer; }
        }
        fn grow(original: Box<[u16]>, n: usize) -> Box<[u16]> {
            with core::box<[u16]>(n) as bigger {
                with &original as from {
                    let to = &mut bigger;
                    for i in 0usize..from.len { to[i] = from[i]; }
                }
                return bigger;
            } else {
                return original;
            }
        }
        pub fn main() -> i32 {
            let small = empty();
            var middle = grow(small, 2);
            with &mut middle as cell {
                assert(cell.len == 2);
                assert(cell[1] == 0);
                cell[1] = 42;
            }
            let large = grow(middle, 4);
            let recovered = grow(large, 10);
            let overflow = grow(recovered, 18446744073709551615);
            with core::open_box(overflow) as cell {
                assert(cell.len == 4);
                assert(cell[0] == 0 && cell[2] == 0 && cell[3] == 0);
                return cell[1] as i32;
            }
        }
    "#;
    // Two live boxes of lengths 2 and 4 occupy (8 + 4) + (8 + 8) bytes.
    let module = segel_frontend::check(source)
        .unwrap()
        .with_heap_budget(Some(28));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("grow".to_owned(), segel_native::Backend::Llvm)].into(),
            use_ir_lowering: true,
            ..BuildOptions::default()
        });
    }
    compare_lowered(source, &module, expected, modes);
}

#[test]
fn boxed_slice_cannot_index_into_its_header() {
    compare_shared(
        "pub fn main() -> i32 {
            with core::box<[u8]>(0) as buffer {
                with &buffer as bytes { return bytes[0] as i32; }
            }
        }",
        shared_profiles(),
    );
}

#[test]
fn owning_enum_payloads_move_and_drop_through_matches_and_propagation() {
    let source = r#"
        enum Fault { Denied }
        enum Payload { Numbers(Box<[u16]>), Scalar(Box<u64>), Empty }
        fn optional(count: usize) -> Option<Box<[u8]>> {
            with core::box<[u8]>(count) as buffer {
                return .Some(buffer);
            } else {
                return .None;
            }
        }
        fn fallible(count: usize) -> Result<Box<[u8]>, Fault> {
            match optional(count) {
                .Some(buffer) => { return .Ok(buffer); }
                .None => { return .Err(.Denied); }
            }
        }
        fn stop() -> Result<i32, Fault> = .Err(.Denied);
        fn step(fail: bool) -> Result<i32, Fault> {
            var replaced = optional(2);
            replaced = .None;
            let owner = fallible(2)?;
            with &owner as bytes {
                assert(bytes.len == 2);
                if fail { return .Ok(stop()?); }
            }
            let pending = fallible(0);
            match pending {
                .Ok(_) => { assert(false); }
                .Err(_) => { assert(true); }
            }
            return .Ok(42);
        }
        fn ignored() -> () {
            match optional(2) { .Some(_) => {}, .None => { assert(false); } }
            core::drop_box(optional(2));
            let pending = optional(2);
        }
        fn rejected() -> Result<Box<[u8]>, Box<[u8]>> {
            with core::box<[u8]>(2) as saved {
                with &mut saved as bytes { bytes[1] = 17; }
                return .Err(saved);
            }
        }
        fn forward_error() -> Result<Box<[u8]>, Box<[u8]>> {
            let owner = rejected()?;
            return .Ok(owner);
        }
        fn explicit() -> () {
            with core::box<u64>(3) as cell {
                let packet: Payload = .Scalar(cell);
                match packet { _ => {} }
            }
            with core::box<[u16]>(1) as words {
                let packet: Payload = .Numbers(words);
                match packet { _ => {} }
            }
        }
        fn length(buffer: Box<[u8]>) -> usize {
            with &buffer as bytes { return bytes.len; }
        }
        pub fn main() -> i32 {
            ignored();
            explicit();
            for i in 0usize..3 {
                let measured = match optional(i) {
                    .Some(buffer) => length(buffer),
                    .None => 100,
                };
                assert(measured == i);
            }
            match forward_error() {
                .Ok(_) => { assert(false); }
                .Err(owner) => { with &owner as bytes { assert(bytes[1] == 17); } }
            }
            assert(step(true) == .Err(.Denied));
            return match step(false) { .Ok(v) => v, .Err(_) => 0 };
        }
    "#;
    let module = segel_frontend::check(source)
        .unwrap()
        .with_heap_budget(Some(10));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("optional".to_owned(), segel_native::Backend::Llvm)].into(),
            use_ir_lowering: true,
            ..BuildOptions::default()
        });
    }
    compare_lowered(source, &module, expected, modes);
}

#[test]
fn scoped_enum_storage_uses_the_first_variant_and_preserves_snapshots() {
    let source = r#"
        struct Pair { marker: u8, count: u64 }
        enum Entry { Ready(Pair), Missing }
        struct Record { tiny: Option<u8>, entry: Entry }

        fn change(records: &mut [Record]) -> i32 {
            records[0].tiny = .None;
            records[0].entry = .Missing;
            return 40;
        }
        fn score(old: Record, bonus: i32) -> i32 {
            assert(old.tiny == .Some(0));
            return match old.entry {
                .Ready(p) => (p.marker as i32) + (p.count as i32) + bonus,
                .Missing => 0,
            };
        }
        pub fn main() -> i32 {
            with core::alloc<Record>(2) as records {
                let total = score(records[0], change(&mut records[0..1]));
                assert(records[0].tiny == .None);
                assert(records[0].entry == .Missing);
                assert(records[1].entry == .Ready(Pair { marker: 0, count: 0 }));
                assert(total == 40);
                with core::alloc<Entry>(2) as items {
                    assert(items[1] == .Ready(Pair { marker: 0, count: 0 }));
                    items[0] = .Missing;
                    assert(items[0] == .Missing);
                }
                return total + 2;
            }
        }
    "#;
    compare(source);
    if cfg!(feature = "llvm") {
        compare_shared(
            source,
            vec![BuildOptions {
                function_backend: [("change".to_owned(), segel_native::Backend::Llvm)].into(),
                use_ir_lowering: true,
                ..BuildOptions::new(Optimization::Speed)
            }],
        );
    }
}

#[test]
fn utf8_scalar_encoding_and_backward_cursor_match_rust() {
    let mut source = include_str!("../../../stdlib/utf8.sg").to_owned();
    source.push_str(
        r#"
        fn verify(value: u32, expected: &[u8]) -> () {
            var bytes = [b'!'; 6];
            let end = expected.len + 1;
            assert(encode(&mut bytes, 1, value) == .Ok(end));
            for i in 0usize..expected.len { assert(bytes[i + 1] == expected[i]); }
            assert(bytes[0] == b'!' && bytes[end] == b'!');
            assert(previous(&bytes, end) == .Ok(Previous { value: value, start: 1 }));
            assert(previous(&bytes, 1) == .Ok(Previous { value: 33, start: 0 }));
            if expected.len > 1 { assert(previous(&bytes, end - 1) == .Err(.Incomplete)); }
        }
        pub fn main() -> i32 {
        "#,
    );
    let boundary_cases = [
        0, 0x7f, 0x80, 0x7ff, 0x800, 0xd7ff, 0xe000, 0xffff, 0x10000, 0x10ffff,
    ];
    for value in boundary_cases
        .into_iter()
        .chain((0..=0x10ffff).step_by(8191))
    {
        if let Some(scalar) = char::from_u32(value) {
            write!(source, "verify({value}, b\"").unwrap();
            for byte in scalar.encode_utf8(&mut [0; 4]).as_bytes() {
                write!(source, "\\x{byte:02x}").unwrap();
            }
            writeln!(source, "\");").unwrap();
        }
    }
    source.push_str(
        r#"
        var bytes = [b'!'; 4];
        assert(encode(&mut bytes, 1, 0x1f514) == .Err(.Capacity));
        assert(encode(&mut bytes, 0, 0xd800) == .Err(.InvalidScalar));
        assert(encode(&mut bytes, 0, 0xdfff) == .Err(.InvalidScalar));
        assert(encode(&mut bytes, 0, 0x110000) == .Err(.InvalidScalar));
        assert(encode(&mut bytes, 5, 0) == .Err(.OffsetOutOfRange));
        let unchanged = [b'!'; 4];
        assert(bytes == unchanged);
        assert(previous(b"", 0) == .Err(.End));
        assert(previous(b"A", 2) == .Err(.OffsetOutOfRange));
        assert(previous(b"\x80", 1) == .Err(.Invalid));
        assert(previous(b"A\x80", 2) == .Err(.Invalid));
        assert(previous(b"\xf0\x80\x80\x80\x80", 5) == .Err(.Invalid));
        assert(previous(b"\xe2\x82", 2) == .Err(.Incomplete));
        return 42;
        }
        "#,
    );
    let module = segel_frontend::check(&source).unwrap();
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits {
            fuel: 2_000_000,
            ..Limits::default()
        },
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("encode".to_owned(), segel_native::Backend::Llvm)].into(),
            use_ir_lowering: true,
            ..BuildOptions::new(Optimization::Speed)
        });
    }
    compare_lowered(&source, &module, expected, modes);
}

#[test]
fn utf8_buffer_edits_match_rust_and_reject_invalid_edits_without_writing() {
    use segel_frontend::{ProjectSource, check_project};

    fn bytes(data: &[u8]) -> String {
        let mut literal = String::from("b\"");
        for byte in data {
            write!(literal, "\\x{byte:02x}").unwrap();
        }
        literal.push('"');
        literal
    }

    let mut source = String::from(
        r#"
        use text::replace;
        use text::EditError;

        fn edit(old: &[u8], start: usize, end: usize, insert: &[u8], expected: &[u8]) -> () {
            with core::alloc(24, 0xff) as buffer {
                for i in 0usize..old.len { buffer[i] = old[i]; }
                assert(replace(&mut *buffer, old.len, start, end, insert) == .Ok(expected.len));
                for i in 0usize..expected.len { assert(buffer[i] == expected[i]); }
                for i in core::max(old.len, expected.len)..buffer.len { assert(buffer[i] == 0xff); }
            }
        }

        fn reject(old: &[u8], used: usize, start: usize, end: usize, insert: &[u8], reason: EditError) -> () {
            var buffer: [u8; 6] = [0xff; 6];
            for i in 0usize..old.len { buffer[i] = old[i]; }
            assert(replace(&mut buffer, used, start, end, insert) == .Err(reason));
            for i in 0usize..old.len { assert(buffer[i] == old[i]); }
            for i in old.len..buffer.len { assert(buffer[i] == 0xff); }
        }

        pub fn main() -> i32 {
        "#,
    );
    for text in ["", "end", "a¢雪💡", "e\u{301}\0"] {
        let boundaries = text
            .char_indices()
            .map(|(index, _)| index)
            .chain([text.len()])
            .collect::<Vec<_>>();
        for (index, &start) in boundaries.iter().enumerate() {
            for &end in &boundaries[index..] {
                for insert in ["", "!", "β🔔"] {
                    let mut expected = text.to_owned();
                    expected.replace_range(start..end, insert);
                    writeln!(
                        source,
                        "{{ let old = {}; let insert = {}; let expected = {}; edit(&old, {start}, {end}, &insert, &expected); }}",
                        bytes(text.as_bytes()),
                        bytes(insert.as_bytes()),
                        bytes(expected.as_bytes()),
                    )
                    .unwrap();
                }
            }
        }
    }
    source.push_str(
        r#"
        let abc = b"abc";
        let empty = b"";
        let incomplete = b"\xf0\x9f";
        let overlong = b"\xc0\x80";
        let multibyte = b"a\xc2\xa2";
        let hello = b"hello";
        reject(&abc, 7, 0, 0, &empty, .Range);
        reject(&abc, 3, 2, 1, &empty, .Range);
        reject(&abc, 3, 0, 4, &empty, .Range);
        reject(&incomplete, 2, 0, 0, &empty, .InvalidText);
        reject(&abc, 3, 0, 0, &overlong, .InvalidText);
        reject(&multibyte, 3, 2, 3, &empty, .Boundary);
        reject(&multibyte, 3, 1, 2, &empty, .Boundary);
        reject(&abc, 3, 1, 2, &hello, .Capacity);
        return 42;
        }
        "#,
    );

    let module = check_project(
        &[
            ProjectSource {
                module: "app",
                source: &source,
            },
            ProjectSource {
                module: "utf8",
                source: include_str!("../../../stdlib/utf8.sg"),
            },
            ProjectSource {
                module: "text",
                source: include_str!("../../../stdlib/text.sg"),
            },
        ],
        "app",
    )
    .unwrap();
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits {
            fuel: 2_000_000,
            ..Limits::default()
        },
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("text::replace".to_owned(), segel_native::Backend::Llvm)].into(),
            use_ir_lowering: true,
            ..BuildOptions::new(Optimization::Speed)
        });
    }
    compare_lowered(&source, &module, expected, modes);
}

#[test]
fn scoped_allocation_initializer_runs_once_on_success_and_cleans_up_on_failure() {
    let source = r#"
        enum Fault { Stop }
        fn bump(counter: &mut [u32]) -> Option<u32> {
            counter[0] += 1;
            return .None;
        }
        fn reject() -> Result<u64, Fault> = .Err(.Stop);
        fn probe() -> Result<(), Fault> {
            with core::alloc<u64>(8, reject()?) as words { assert(false); }
            return .Ok(());
        }
        pub fn main() -> i32 {
            var counter: [u32; 1] = [0];
            with core::alloc<Option<u32>>(3, bump(&mut counter)) as values {
                assert(values[0] == .None && values[2] == .None);
                assert(counter[0] == 1);
            }
            with core::alloc<Option<u32>>(0, bump(&mut counter)) as empty {
                assert(empty.len == 0);
                assert(counter[0] == 2);
            }
            with core::alloc<Option<u32>>(100000, bump(&mut counter)) as unused {
                assert(false);
            } else {
                assert(counter[0] == 2);
            }
            assert(probe() == .Err(.Stop));
            with core::alloc<u64>(8, 21) as words {
                return (words[0] + words[7]) as i32;
            } else {
                return -1;
            }
        }
    "#;
    let module = segel_frontend::check(source)
        .unwrap()
        .with_heap_budget(Some(64));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    compare_lowered(source, &module, expected, shared_profiles());
}

#[test]
fn recoverable_typed_storage_branches_on_allocation_failure() {
    let source = r#"
        fn attempt(count: usize) -> i32 {
            with core::alloc<u64>(count) as words {
                if words.len == 0 { return 0; }
                words[0] = 7;
                return words[0] as i32;
            } else {
                return 42;
            }
        }
        pub fn main() -> i32 {
            assert(attempt(0) == 0);
            assert(attempt(1) == 7);
            assert(attempt(131072) == 7);
            assert(attempt(131073) == 42);
            return attempt(18446744073709551615);
        }
    "#;
    compare(source);
    if cfg!(feature = "llvm") {
        compare_shared(
            source,
            vec![BuildOptions {
                function_backend: [("attempt".to_owned(), segel_native::Backend::Llvm)].into(),
                use_ir_lowering: true,
                ..BuildOptions::new(Optimization::Speed)
            }],
        );
    }
    compare(
        r#"
        pub fn main() -> i32 {
            with core::alloc<u64>(1 / 0) as words {
                return words[0] as i32;
            } else {
                return 42;
            }
        }
    "#,
    );
}

#[test]
fn native_allocator_failure_is_recoverable_under_memory_pressure() {
    let source = r#"
        fn probe(depth: i32) -> i32 {
            if depth == 0 { return 1; }
            with core::alloc<u64>(131072) as words {
                let result = probe(depth - 1);
                assert(words[0] == 0);
                return result;
            } else {
                return 42;
            }
        }
        pub fn main() -> i32 = probe(32);
    "#;
    let checked = segel_frontend::check(source).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let exe = tmp.path().join("pressure");
    for mode in shared_profiles()
        .into_iter()
        .chain([BuildOptions::default()])
    {
        executable_with_options(&checked, mode.clone(), &exe).unwrap();
        let output = Command::new("bash")
            .args(["-c", "ulimit -v 12000 && exec \"$1\"", "pressure"])
            .arg(&exe)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(42), "{mode:?} {output:?}");
        assert!(output.stderr.is_empty(), "{mode:?} {output:?}");
    }
}

#[test]
fn project_heap_budget_recovers_and_reclaims_storage_across_calls() {
    let source = r#"
        enum Fault { Stop }
        fn stop() -> Result<(), Fault> = .Err(.Stop);
        fn reserve(count: usize) -> i32 {
            with core::alloc<u64>(count) as bytes {
                assert(bytes.len == count);
                return 1;
            } else {
                return 0;
            }
        }
        fn interrupted() -> Result<(), Fault> {
            with core::alloc<u64>(4) as words {
                words[0] = 7;
                stop()?;
                return .Ok(());
            }
        }
        pub fn main() -> i32 {
            with core::alloc<u64>(4) as outer {
                assert(reserve(5) == 0);
                assert(reserve(4) == 1);
                assert(reserve(4) == 1);
                assert(reserve(0) == 1);
                assert(interrupted() == .Err(.Stop));
                assert(reserve(4) == 1);
                free(outer);
                assert(reserve(8) == 1);
            }
            return 42;
        }
    "#;
    let checked = segel_frontend::check(source)
        .unwrap()
        .with_heap_budget(Some(64));
    let expected = evaluate(
        checked.program(),
        checked.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    modes.push(BuildOptions::default());
    compare_lowered(source, &checked, expected, modes);

    let source = "pub fn main() -> i32 { with core::alloc<u16>(1) as b { return b[0] as i32; } }";
    let checked = segel_frontend::check(source)
        .unwrap()
        .with_heap_budget(Some(1));
    let expected = evaluate(
        checked.program(),
        checked.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert!(matches!(
        expected,
        Err(Failure::Trap {
            kind: segel_core::Trap::IoError(segel_core::IoError::Other),
            ..
        })
    ));
    let mut modes = shared_profiles();
    modes.push(BuildOptions::default());
    compare_lowered(source, &checked, expected, modes);
}

#[test]
fn owned_buffer_errors_have_the_allocation_or_access_site() {
    for source in [
        "pub fn main() -> i32 { with core::alloc(18446744073709551615) as b { return b[0] as i32; } }",
        "pub fn main() -> i32 { with core::alloc(0) as b { return b[0] as i32; } }",
        "pub fn main() -> i32 { with core::alloc(1 / 0) as b { return b[0] as i32; } }",
    ] {
        compare(source);
        compare_shared(source, shared_profiles());
    }
}

#[test]
fn owned_buffers_pass_ranged_reborrows_and_release_on_propagation() {
    let source = r#"
        fn write(bytes: &mut [u8]) -> u8 {
            core::store_be::<u16>(bytes, 0, 0x2a00);
            return bytes[0];
        }
        fn choose(pass: bool) -> Result<u8, u8> {
            if (pass) { return .Ok(0); }
            return .Err(42);
        }
        fn run(pass: bool) -> Result<u8, u8> {
            with core::alloc(16) as bytes {
                with core::alloc(0) as empty {
                    assert(empty.len == 0);
                    free(empty);
                    let _skip = choose(pass)?;
                    let value = write(&mut *bytes[3..5]);
                    assert(bytes[3] == 42);
                    return .Ok(value);
                }
            }
        }
        pub fn main() -> i32 {
            assert(match (run(false)) { .Ok(_) => false, .Err(value) => value == 42 });
            return match (run(true)) { .Ok(value) => value as i32, .Err(_) => 0 };
        }
    "#;
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        for selected in ["run", "write"] {
            let mut options = BuildOptions::default();
            options
                .function_backend
                .insert(selected.into(), segel_native::Backend::Llvm);
            modes.push(options);
        }
    }
    compare_shared(source, modes);
}

#[test]
fn shared_fixed_frame_keeps_bulk_fill_live_through_a_loop() {
    compare_shared(
        r#"
        fn kernel(count: usize) -> u32 {
            var words: [u32; 256] = [0; 256];
            var sum: u32 = 0;
            for (i in 0..count) {
                let slot = i & 255;
                words[slot] += 1;
                sum += words[slot];
            }
            return sum;
        }
        pub fn main() -> i32 { assert(kernel(1024) == 2560); return 42; }
    "#,
        shared_profiles(),
    );
}

#[test]
fn shared_views_preserve_mutations_bounds_and_mixed_abi() {
    let source = r#"
        fn step(a: i32, b: i32, c: i32, d: i32, e: i32, bytes: &mut [u8], limit: usize) -> i32 {
            if (limit == 0) return a + b + c + d + e;
            bytes[0] += 1;
            return step(a, b, c, d, e, &mut *bytes[1..bytes.len], limit - 1);
        }
        pub fn main() -> i32 {
            var data = b"abcde";
            with core::split_at_mut(&mut data[1..5], 2) as (left, right) {
                assert(step(1, 2, 3, 4, 5, left, 2) == 15);
                assert(step(2, 4, 6, 8, 10, right, 2) == 30);
            }
            assert(data[0] == b'a' && data[1] == b'c' && data[2] == b'd');
            assert(data[3] == b'e' && data[4] == b'f');
            return 42;
        }
    "#;
    let mut profiles = shared_profiles();
    if cfg!(feature = "llvm") {
        for name in ["step", "main"] {
            let mut options = BuildOptions::new(Optimization::Speed);
            options
                .function_backend
                .insert(name.into(), segel_native::Backend::Llvm);
            profiles.push(options);
        }
    }
    compare_shared(source, profiles);
    for expression in [
        "read(&bytes[2..1], 1 / 0)",
        "read(&bytes[0..18446744073709551615], 1 / 0)",
        "read(&bytes[1..2], 0)",
        "read(&bytes[2..2], 0)",
        "read(&bytes[1 / 0..1 << 64], 0)",
        "read(&bytes[2..1 / 0], 0)",
    ] {
        compare_shared(
            &format!(
                r#"
            fn read(data: &[u8], ignored: i32) -> i32 = core::load_le::<u16>(data, 0) as i32;
            pub fn main() -> i32 {{ let bytes = [1u8, 2, 3]; return {expression}; }}
        "#
            ),
            shared_profiles(),
        );
    }
    compare_shared(
        include_str!("../../../examples/buffer-window.sg"),
        shared_profiles(),
    );
    compare_shared(
        include_str!("../../../examples/split-buffer.sg"),
        shared_profiles(),
    );
}

#[test]
fn narrow_struct_elements_and_nested_fields_use_exact_memory_widths() {
    compare(
        r#"
        struct Pair { lo: u8, hi: u8 }
        struct Container { pair: Pair, marker: u64 }
        fn make(lo: u8, hi: u8) -> Container {
            return Container { pair: Pair { lo: lo, hi: hi }, marker: 0xFEDCBA9876543210 };
        }
        fn read(value: Container) -> Pair = value.pair;
        pub fn main() -> i32 {
            var first = make(17, 19);
            let second = first;
            first.pair.lo = 23;
            assert(read(first).lo == 23);
            assert(read(second).lo == 17 && second.marker == 0xFEDCBA9876543210);
            var small = [read(first), read(second), Pair { lo: 31, hi: 41 }];
            small[1] = Pair { lo: 5, hi: 7 };
            assert(small[0].lo == 23 && small[2].hi == 41);
            let repeated = [read(second); 5];
            assert(repeated[0].hi == 19 && repeated[4].lo == 17);
            var wide = [first; 2];
            wide[1].pair = small[1];
            assert(wide[1].marker == first.marker && wide[1].pair.hi == 7);
            return (wide[0].pair.lo as i32) + (wide[1].pair.lo as i32);
        }
    "#,
    );
}

#[test]
fn packed_enum_payload_has_value_semantics_across_calls() {
    compare(
        r#"
        struct Payload { value: u16, other: u16 }
        enum Reading { Full(Payload), Empty }
        fn make(value: u16) -> Reading = .Full(Payload { value: value, other: 99 });
        fn unpack(reading: Reading) -> i32 {
            return match (reading) {
                .Full(payload) => payload.value as i32,
                .Empty => 0,
            };
        }
        pub fn main() -> i32 {
            let old = make(21);
            let fresh = make(42);
            assert(old == make(21) && old != fresh);
            assert(unpack(fresh) == 42);
            return unpack(old);
        }
    "#,
    );
}

#[test]
fn wide_enum_snapshots_match_across_native_and_interpreted_call_boundaries() {
    let source = r#"
        struct Inner { marker: u8, value: u64 }
        struct Payload { marker: u8, inner: Inner }
        enum Reading { Full(Payload), Empty, Raw(u64) }
        fn make(value: u64) -> Reading = .Full(Payload {
            marker: 7, inner: Inner { marker: 3, value: value }
        });
        fn unpack(reading: Reading) -> i32 {
            return match (reading) {
                .Full(payload) => payload.inner.value as i32,
                .Empty => 0,
                .Raw(value) => value as i32,
            };
        }
        fn advance(reading: Reading) -> Reading = .Raw((unpack(reading) + 1) as u64);
        fn nested(reading: Reading, ok: bool) -> Result<Option<Reading>, Reading> {
            if ok { return .Ok(.Some(reading)); }
            return .Err(reading);
        }
        fn relay(reading: Reading, ok: bool) -> Result<Reading, Reading> {
            let value = nested(reading, ok)?;
            return .Ok(match value { .Some(present) => present, .None => .Empty });
        }
        pub fn main() -> i32 {
            var reading = make(21);
            let old = reading;
            let fresh = make(42);
            reading = .Empty;
            reading = .Raw(7);
            assert(old == make(21) && old != fresh && old != reading);
            assert(unpack(fresh) == 42);
            assert(unpack(reading) == 7);
            reading = advance(reading);
            assert(unpack(reading) == 8);
            let error = match relay(old, false) { .Ok(_) => 0, .Err(value) => unpack(value) };
            let success = match relay(old, true) { .Ok(value) => unpack(value), .Err(_) => 0 };
            assert(error == success);
            return success;
        }
    "#;
    compare(source);
    if cfg!(feature = "llvm") {
        compare_shared(
            source,
            vec![BuildOptions {
                function_backend: [
                    ("make".to_owned(), segel_native::Backend::Llvm),
                    ("relay".to_owned(), segel_native::Backend::Llvm),
                ]
                .into(),
                use_ir_lowering: true,
                ..BuildOptions::new(Optimization::Speed)
            }],
        );
    }
}

#[test]
fn shared_packed_structs_preserve_field_order_and_mixed_calls() {
    let source = r#"
        struct Point { val: i16, valid: bool }
        fn invert(point: Point) -> Point {
            var result_point = point;
            result_point.val -= 1;
            result_point.valid = !result_point.valid;
            return result_point;
        }
        pub fn main() -> i32 {
            let point = Point { valid: false, val: -42 };
            let adjusted = invert(point);
            assert(adjusted.valid && !point.valid);
            assert((adjusted.val as i32) == -43);
            return 42;
        }
    "#;
    let mut profiles = shared_profiles();
    if cfg!(feature = "llvm") {
        for name in ["invert", "main"] {
            let mut mode = BuildOptions::new(Optimization::Speed);
            mode.function_backend
                .insert(name.into(), segel_native::Backend::Llvm);
            profiles.push(mode);
        }
    }
    compare_shared(source, profiles);
    compare_shared(
        r#"
        struct Pair { first: i32, second: i32 }
        fn fail() -> i32 = 1 / 0;
        fn overflow() -> i32 { let x = 2147483647i32; return x + 1; }
        pub fn main() -> i32 { let pair = Pair { second: fail(), first: overflow() }; return pair.second; }
    "#,
        shared_profiles(),
    );
}

#[test]
fn shared_packed_struct_arrays_and_slices_keep_exact_element_stride() {
    let source = r#"
        struct Pair { signed: i8, other: u8 }
        fn adjust(data: &mut [Pair]) -> Pair {
            let saved = data[0];
            data[1].signed += 1;
            data[0] = Pair { other: 99, signed: 11 };
            return saved;
        }
        pub fn main() -> i32 {
            var pairs = [Pair { signed: -5, other: 23 }; 4];
            let anchors = [Pair { signed: 3, other: 41 }, Pair { signed: -31, other: 57 }];
            pairs[2] = anchors[1];
            let previous = adjust(&mut pairs[1..3]);
            assert(previous.signed == -5 && previous.other == 23);
            assert(pairs[0].signed == -5 && pairs[0].other == 23);
            assert(pairs[1].signed == 11 && pairs[1].other == 99);
            assert(pairs[2].signed == -30 && pairs[2].other == 57);
            assert(pairs[3].signed == -5 && pairs[3].other == 23);
            return 42;
        }
    "#;
    let mut profiles = shared_profiles();
    if cfg!(feature = "llvm") {
        for name in ["adjust", "main"] {
            let mut mode = BuildOptions::new(Optimization::Speed);
            mode.function_backend
                .insert(name.into(), segel_native::Backend::Llvm);
            profiles.push(mode);
        }
    }
    compare_shared(source, profiles);
    compare_shared(
        r#"
        struct Pair { left: i16, right: i16 }
        fn fail() -> i16 = 1 / 0;
        pub fn main() -> i32 {
            var pairs = [Pair { left: 1, right: 2 }; 1];
            pairs[1].left = fail();
            return 0;
        }
        "#,
        shared_profiles(),
    );
}

#[test]
fn shared_nested_struct_snapshots_survive_moves_and_mixed_abi() {
    let source = r#"
        struct Amount { kind: u8, value: u64 }
        struct Flags { open: bool, code: u8 }
        struct Packet { marker: u8, amount: Amount, flags: Flags, tail: u64 }
        fn new_packet(value: u64, code: u8) -> Packet {
            return Packet { tail: 65535, flags: Flags { open: true, code: code },
                            amount: Amount { kind: 99, value: value }, marker: 17 };
        }
        fn advance(a: u64, b: u64, c: u64, d: u64, e: u64, packet: Packet, count: u64) -> Packet {
            if (count == 0) {
                assert(a == 1 && b == 2 && c == 3 && d == 4 && e == 5);
                return packet;
            }
            var output = packet;
            output.amount.value += 1;
            output.flags.open = !output.flags.open;
            return advance(a, b, c, d, e, output, count - 1);
        }
        fn adjust(packets: &mut [Packet], input: Packet) -> Packet {
            let saved = packets[0];
            packets[1].amount.value += input.amount.value;
            packets[0] = input;
            return saved;
        }
        pub fn main() -> i32 {
            var records = [new_packet(10, 32); 4];
            let explicit = [new_packet(1, 2), new_packet(3, 4)];
            records[1] = explicit[0];
            let input = advance(1, 2, 3, 4, 5, explicit[1], 3);
            let previous = adjust(&mut records[1..3], input);
            assert(previous.amount.value == 1 && previous.amount.kind == 99);
            assert(previous.flags.open && previous.flags.code == 2);
            assert(records[0].amount.value == 10 && records[0].tail == 65535);
            assert(records[1].amount.value == 6 && !records[1].flags.open);
            assert(records[2].amount.value == 16 && records[2].marker == 17);
            assert(records[3].amount.value == 10 && records[3].flags.code == 32);
            let amount = records[2].amount;
            records[2].amount.value += 1;
            assert(amount.value == 16 && records[2].amount.value == 17);
            var last = previous;
            for (i in 4..10u64) {
                let item = new_packet(i, 22);
                assert(last.amount.value + 1 == item.amount.value || i == 4);
                last = item;
            }
            assert(last.amount.value == 9);
            let keep = last;
            last = advance(1, 2, 3, 4, 5, last, 2);
            assert(keep.amount.value == 9 && last.amount.value == 11);
            return 42;
        }
    "#;
    let checked = segel_frontend::check(source).unwrap();
    let ir = segel_native::lower_to_ir(&checked).unwrap();
    assert!(
        ir.functions[checked.entry().unwrap()]
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
            .any(|inst| matches!(inst, segel_ir::Instruction::CallInto { .. }))
    );
    let mut profiles = shared_profiles();
    if cfg!(feature = "llvm") {
        for name in ["new_packet", "advance", "adjust", "main"] {
            let mut mode = BuildOptions::new(Optimization::Speed);
            mode.function_backend
                .insert(name.into(), segel_native::Backend::Llvm);
            profiles.push(mode);
        }
    }
    compare_shared(source, profiles);
    compare_shared(
        r#"
        struct Member { a: u8, wide: u64 }
        struct Parent { member: Member, tail: bool }
        fn fail() -> u64 = 1 / 0;
        pub fn main() -> i32 {
            var parents = [Parent { member: Member { a: 3, wide: 7 }, tail: true }; 1];
            parents[1].member.wide = fail();
            return 0;
        }
        "#,
        shared_profiles(),
    );
}

#[test]
fn shared_enums_agree_through_recursive_mixed_calls_and_propagation() {
    let source = r#"
        enum Fault { Missing, Rejected }
        struct Code { number: i16, valid: bool }
        fn parse(allow: bool) -> Result<Code, Fault> {
            if (allow) return .Ok(Code { number: -32768, valid: true });
            return .Err(.Rejected);
        }
        fn recur(a: u64, b: u64, c: u64, d: u64, e: u64,
                 input: Result<Code, Fault>, depth: u64) -> Result<Code, Fault> {
            if (depth == 0) {
                assert(a == 1 && b == 2 && c == 3 && d == 4 && e == 5);
                return input;
            }
            return recur(a, b, c, d, e, input, depth - 1);
        }
        fn promote(allow: bool) -> Result<i32, Fault> ensures(allow || !allow) {
            let code = recur(1, 2, 3, 4, 5, parse(allow), 3)?;
            assert(code.valid && code.number == -32768);
            return .Ok(42);
        }
        pub fn main() -> i32 {
            assert(promote(false) == .Err(.Rejected));
            assert(promote(false) != .Err(.Missing));
            match (promote(true)) {
                .Err(_) => { return 1 / 0; }
                .Ok(n) => {
                    let code = parse(true);
                    return match (code) {
                        .Ok(value) => n + (value.number as i32) + 32768,
                        _ => 1 / 0,
                    };
                }
            }
        }
    "#;
    let mut profiles = shared_profiles();
    if cfg!(feature = "llvm") {
        for name in ["parse", "recur", "promote", "main"] {
            let mut options = BuildOptions::new(Optimization::Speed);
            options
                .function_backend
                .insert(name.into(), segel_native::Backend::Llvm);
            profiles.push(options);
        }
    }
    compare_shared(source, profiles);
    compare_shared(
        include_str!("../../../examples/frame.sg"),
        shared_profiles(),
    );
    compare_shared(
        r#"
        enum Error { Bad }
        fn reject() -> Result<i16, Error> = .Err(.Bad);
        fn test() -> Result<i32, Error> ensures(false) = .Ok((reject()? as i32) / 0);
        pub fn main() -> i32 {
            let outcome = test();
            return match (outcome) { .Ok(n) => n, _ => 1 / 0 };
        }
        "#,
        shared_profiles(),
    );
}

#[test]
fn nested_owners_move_replace_and_release_under_exact_budget() {
    let source = r#"
        struct Leaf { data: Box<[u8]>, count: i32 }
        struct State { extra: Option<Box<u64>>, leaf: Leaf }
        fn make() -> State {
            with core::box<[u8]>(4) as data {
                with core::box<u64>(8) as cell {
                    let leaf = Leaf { data: data, count: 40 };
                    let extra: Option<Box<u64>> = .Some(cell);
                    return State { leaf: leaf, extra: extra };
                }
            }
        }
        fn update(input: State) -> State {
            var state = input;
            state.leaf.count += 2;
            return state;
        }
        pub fn main() -> i32 {
            for i in 0usize..5 {
                var state = make();
                state = make();
                state = update(state);
                assert(state.leaf.count == 42);
                core::drop_box(state);
                core::drop_box(make());
            }
            let final_state = make();
            return final_state.leaf.count + 2;
        }
    "#;
    let module = segel_frontend::check(source)
        .unwrap()
        .with_heap_budget(Some(40));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("update".to_owned(), segel_native::Backend::Llvm)].into(),
            use_ir_lowering: true,
            ..BuildOptions::default()
        });
    }
    compare_lowered(source, &module, expected, modes);
}

#[test]
fn independent_nested_box_loans_share_a_struct_root() {
    let source = include_str!("../../../examples/box-fields.sg");
    let module = segel_frontend::check(source)
        .unwrap()
        .with_heap_budget(Some(14));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("sum".to_owned(), segel_native::Backend::Llvm)].into(),
            use_ir_lowering: true,
            ..BuildOptions::default()
        });
    }
    compare_lowered(source, &module, expected, modes);
}

#[test]
fn failed_growth_preserves_bytes_and_allows_retry_in_place() {
    let source = concat!(
        include_str!("../../../stdlib/owned_bytes.sg"),
        r#"
        pub fn main() -> i32 {
            with core::box<[u8]>(2) as data {
                var b = Buffer { data: data, used: 0, failed: false };
                b = append(b, b"a");
                b = append(b, b"bc");
                assert(b.failed && b.used == 1);
                with &b.data as bytes { assert(bytes.len == 2 && bytes[0] == 97 && bytes[1] == 0); }
                b = append(b, b"*");
                assert(!b.failed && b.used == 2);
                let bytes = &b.data;
                return bytes[1] as i32;
            }
        }
    "#
    );
    let module = segel_frontend::check(source)
        .unwrap()
        .with_heap_budget(Some(21));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    compare_lowered(source, &module, expected, shared_profiles());
}

#[test]
fn receiver_chains_cleanup_on_later_argument_or_field_propagation() {
    let source = include_str!("../../../examples/owned-methods.sg").replace(
        "assert(attempt(true)",
        "assert(partial() == .Err(.Stop)); assert(nested() == .Err(.Stop)); assert(attempt(true)",
    ) + r#"
        fn partial() -> Result<i32, Fault> {
            let counter = Counter { cell: cell(), step: stop()? };
            return .Ok(counter.read());
        }
        fn combine(x: Counter, y: Counter, n: i32) -> i32 = x.read() + y.read() + n;
        fn nested() -> Result<i32, Fault> {
            return .Ok(counter().combine(counter().advance(1), stop()?));
        }
    "#;
    let module = segel_frontend::check(&source)
        .unwrap()
        .with_heap_budget(Some(8));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("advance".to_owned(), segel_native::Backend::Llvm)].into(),
            use_ir_lowering: true,
            ..BuildOptions::default()
        });
    }
    compare_lowered(&source, &module, expected, modes);
}

#[test]
fn generic_ownership_and_fallible_storage_share_concrete_abis() {
    use segel_frontend::{ProjectSource, check_project};
    let sources = [
        ProjectSource {
            module: "app",
            source: include_str!("../../../stdlib/examples/generic-storage.sg"),
        },
        ProjectSource {
            module: "storage",
            source: include_str!("../../../stdlib/storage.sg"),
        },
    ];
    let storage = check_project(&sources, "app")
        .unwrap()
        .with_heap_budget(Some(48));
    assert_eq!(
        storage
            .symbols()
            .iter()
            .filter(|s| s.is_specialization())
            .count(),
        2
    );
    assert_eq!(storage.program().structs.len(), 1);
    let functions = segel_frontend::check(include_str!("../../../examples/generic-functions.sg"))
        .unwrap()
        .with_heap_budget(Some(8));
    for (module, island) in [
        (storage, "storage::reserve$u16"),
        (functions, "choose$boxi32"),
    ] {
        let expected = evaluate(
            module.program(),
            module.entry().unwrap(),
            &[],
            Limits::default(),
        );
        assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
        let mut modes = shared_profiles();
        if cfg!(feature = "llvm") {
            modes.push(BuildOptions {
                function_backend: [(island.to_owned(), segel_native::Backend::Llvm)].into(),
                use_ir_lowering: true,
                ..BuildOptions::default()
            });
        }
        compare_lowered(island, &module, expected, modes);
    }
}

#[test]
fn generic_vectors_grow_and_keep_the_original_prefix_on_failure() {
    use segel_frontend::{ProjectSource, check_project};
    let modules = [
        ProjectSource {
            module: "app",
            source: include_str!("../../../stdlib/examples/vector.sg"),
        },
        ProjectSource {
            module: "vector",
            source: include_str!("../../../stdlib/vector.sg"),
        },
    ];
    let checked = check_project(&modules, "app")
        .unwrap()
        .with_heap_budget(Some(64));
    let expected = evaluate(
        checked.program(),
        checked.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("vector::extend$e0".to_owned(), segel_native::Backend::Llvm)]
                .into(),
            use_ir_lowering: true,
            ..BuildOptions::default()
        });
    }
    compare_lowered("grow vector of tagged records", &checked, expected, modes);
    compare_shared(
        include_str!("../../../examples/generic-types.sg"),
        shared_profiles(),
    );
}

#[test]
fn generic_nominal_owner_moves_and_ignored_variants_release_storage() {
    let source = r#"
        struct Packet<T> { value:T }
        enum Event<T> { Sent(T), End }
        fn consume<T>(x:Packet<T>)->() {}
        fn main()->i32 {
            for i in 0..10 {
                with core::box<i32>(i) as value {
                    consume::<Box<i32>>(Packet::<Box<i32>>{value:value});
                } else {return -1;}
                with core::box<i32>(i) as value {
                    let event:Event<Box<i32>> = .Sent(value);
                    match event { .Sent(_) => {} .End => {return -2;} }
                } else {return -3;}
            }
            return 42;
        }
    "#;
    let checked = segel_frontend::check(source)
        .unwrap()
        .with_heap_budget(Some(4));
    let expected = evaluate(
        checked.program(),
        checked.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    compare_lowered(source, &checked, expected, shared_profiles());
}

#[test]
fn updating_receivers_preserve_entry_contracts_and_release_interrupted_owners() {
    let source = r#"
        enum Error { Stop }
        fn next(mut self:i32)->i32 ensures(result>self) { self+=1; return self; }
        fn add(mut self:Box<i32>,n:i32)->Box<i32> {
            with &mut self as data { data[0]+=n; }
            return self;
        }
        fn delta(stop:bool)->Result<i32,Error> {
            if stop {return .Err(.Stop);}
            return .Ok(1);
        }
        fn attempt(stop:bool)->Result<i32,Error> {
            with core::box<i32>(40) as owner {
                var x=owner;
                x.add(delta(stop)?);
                let view=&x;
                return .Ok(view[0]);
            } else {return .Ok(-1);}
        }
        fn main()->i32 {
            assert(attempt(true)==.Err(.Stop));
            var x=match attempt(false) { .Ok(v)=>v, .Err(_)=>0 };
            x.next();
            return x;
        }
    "#;
    let module = segel_frontend::check(source)
        .unwrap()
        .with_heap_budget(Some(4));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("add".to_owned(), segel_native::Backend::Llvm)].into(),
            use_ir_lowering: true,
            ..BuildOptions::default()
        });
    }
    compare_lowered(source, &module, expected, modes);
}

#[test]
fn nested_owning_variants_destroy_only_the_active_payload() {
    let source = include_str!("../../../examples/nested-ownership.sg");
    let replacement = r#"
        struct Wide { x:u64, y:u64 }
        enum Storage { Single(Box<i32>), Pair(Option<Box<i32>>), Plain(Wide), Empty }
        fn make(n:i32)->Storage {
            with core::box<i32>(n) as owner {
                if n==0 {return .Single(owner);}
                return .Pair(.Some(owner));
            }
        }
        fn main()->i32 {
            var s:Storage=.Empty;
            for i in 0..8 {
                s=make(0);
                s=make(i);
                s=.Plain(Wide{x:1,y:2});
                core::drop_box(s);
                s=.Empty;
            }
            s=make(42);
            match s {
                .Pair(p)=>{match p { .Some(b)=>{let v=&b;return v[0];} .None=>{return -1;} }}
                _=>{return -2;}
            }
        }
    "#;
    for (source, island) in [(source, "packet"), (replacement, "make")] {
        let module = segel_frontend::check(source)
            .unwrap()
            .with_heap_budget(Some(8));
        let expected = evaluate(
            module.program(),
            module.entry().unwrap(),
            &[],
            Limits::default(),
        );
        assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
        let mut modes = shared_profiles();
        if cfg!(feature = "llvm") {
            modes.push(BuildOptions {
                function_backend: [(island.to_owned(), segel_native::Backend::Llvm)].into(),
                use_ir_lowering: true,
                ..BuildOptions::default()
            });
        }
        compare_lowered(source, &module, expected, modes);
    }
}

#[test]
fn owned_strings_validate_before_mutation_and_recover_from_failure() {
    use segel_frontend::{ProjectSource, check_project};
    let extra = r#"
        use vector::try_vector;
        use vector::extend;
        use string::from_utf8;
        use string::finish_utf8;
        fn main()->i32 {
            match from_utf8(b"\xed\xa0\x80") {
                .Err(e)=>{assert(e==.Invalid);}
                .Ok(_)=>{return -1;}
            }
            match from_utf8(b"012345678901234567890123456789") {
                .Err(e)=>{assert(e==.Allocation);}
                .Ok(_)=>{return -2;}
            }
            match try_vector::<u8>(8) {
                .None=>{return -3;}
                .Some(data)=>{
                    var buffer=data;
                    buffer.extend::<u8>(b"\xf0\x9f");
                    match finish_utf8(buffer) {
                        .Ok(_)=>{return -4;}
                        .Err(saved)=>{
                            var next=saved;
                            next.extend::<u8>(b"\x99\x82");
                            match finish_utf8(next) {
                                .Err(_)=>{return -5;}
                                .Ok(text)=>{
                                    assert(text.scalars==1 && text.buffer.used==4);
                                    return 42;
                                }
                            }
                        }
                    }
                }
            }
        }
    "#;
    for (app, island) in [
        (
            include_str!("../../../stdlib/examples/string.sg"),
            "string::append_valid",
        ),
        (extra, "string::finish_utf8"),
    ] {
        let sources = [
            ProjectSource {
                module: "app",
                source: app,
            },
            ProjectSource {
                module: "string",
                source: include_str!("../../../stdlib/string.sg"),
            },
            ProjectSource {
                module: "utf8",
                source: include_str!("../../../stdlib/utf8.sg"),
            },
            ProjectSource {
                module: "vector",
                source: include_str!("../../../stdlib/vector.sg"),
            },
        ];
        let checked = check_project(&sources, "app")
            .unwrap()
            .with_heap_budget(Some(31));
        let expected = evaluate(
            checked.program(),
            checked.entry().unwrap(),
            &[],
            Limits::default(),
        );
        assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
        let mut modes = shared_profiles();
        if cfg!(feature = "llvm") {
            modes.push(BuildOptions {
                function_backend: [(island.to_owned(), segel_native::Backend::Llvm)].into(),
                use_ir_lowering: true,
                ..BuildOptions::default()
            });
        }
        compare_lowered(app, &checked, expected, modes);
    }
}

#[test]
fn float_bits_rounding_and_checked_casts_agree_across_calls() {
    let source = r#"
        fn bits(x: f32) -> u32 = core::bit_cast::<u32>(x);
        fn wide(x: f32) -> f64 = x as f64;
        fn small(x: f64) -> i8 = x as i8;
        fn unsigned(x: f64) -> u64 = x as u64;
        fn round(n: u64) -> f32 = n as f32;
        fn test(x: f32, y: f64) -> i32 {
            assert(x == 0.0 && bits(x) == 0x80000000);
            assert(bits(core::sqrt(x)) == 0x80000000);
            assert(bits(core::abs(x)) == 0);
            assert(bits(1.0 / x) == 0xff800000);
            let nan = x / x;
            assert(nan != nan && !(nan == nan) && !(nan <= x) && !(nan > x));
            assert(bits(nan) == 0x7fc00000);
            let raw = core::bit_cast::<f32>(0xff812345u32);
            assert(bits(-raw) == 0x7f812345);
            assert(bits(core::abs(raw)) == 0x7f812345);
            assert(core::bit_cast::<u64>(wide(raw)) == 0x7ff8000000000000);
            assert(core::bit_cast::<u64>(core::sqrt(-y)) == 0x7ff8000000000000);
            assert(round(16_777_217) == 16_777_216.0);
            assert(round(0xffff_ffff_ffff_ffff) == 18446744073709551616f32);
            assert(small(-128.999) == -128 && small(127.999) == 127);
            assert(unsigned(-0.999) == 0);
            assert(unsigned(18446744073709549568.0) == 0xffff_ffff_ffff_f800);
            assert(bits((16_777_216f32 + 1.0) - 16_777_216.0) == 0);
            assert(bits(core::bit_cast::<f32>(1u32) * 2.0) == 2);
            assert(bits(1e300f64 as f32) == 0x7f800000);
            let left = [x], right = [0.0f32];
            assert(left == right && bits(left[0]) != bits(right[0]));
            return 42;
        }
        fn main() -> i32 = test(-0.0, 1.0);
    "#;
    let checked = segel_frontend::check(source).unwrap();
    let expected = evaluate(
        checked.program(),
        checked.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    compare_lowered(source, &checked, expected, shared_profiles());
    #[cfg(feature = "llvm")]
    compare_hybrid(source, &["test"]);
}

#[test]
fn invalid_float_casts_trap_at_the_conversion_before_later_operations() {
    for (source_ty, input, target) in [
        ("f32", "0.0 / 0.0", "i32"),
        ("f64", "1.0 / 0.0", "u64"),
        ("f64", "-129.0", "i8"),
        ("f32", "-1.0", "u8"),
        ("f64", "18446744073709551616.0", "u64"),
        ("f32", "2147483648.0", "i32"),
    ] {
        let source = format!(
            "fn narrow(x: {source_ty}) -> i32 {{ let n = x as {target}; return 1/0; }}
            fn main() -> i32 = narrow({input});"
        );
        let checked = segel_frontend::check(&source).unwrap();
        let expected = evaluate(
            checked.program(),
            checked.entry().unwrap(),
            &[],
            Limits::default(),
        );
        assert!(matches!(
            expected,
            Err(Failure::Trap {
                kind: segel_core::Trap::ConversionOutOfRange,
                ..
            })
        ));
        compare_lowered(&source, &checked, expected, shared_profiles());
    }
}

#[test]
fn consuming_the_only_owning_field_transfers_cleanup_under_an_exact_budget() {
    let source = r#"
        struct Inner { data: Box<[u8]> }
        struct Outer { tag: usize, item: Inner }
        fn unwrap(x: Outer) -> Inner = core::take_field(x.item);
        fn fail() -> Result<i32,u8> = .Err(1);
        fn consume(x: Inner, n: i32) -> Result<i32,u8> = .Ok(n);
        fn step(early: bool) -> Result<i32,u8> {
            with core::box<[u8]>(4) as b {
                with &mut b as bytes { bytes[2] = 42; }
                let x = Outer {tag: 3, item: Inner { data: b }};
                if early { return consume(core::take_field(x.item),fail()?); }
                let inner = unwrap(x);
                let owner = core::take_field(inner.data);
                let bytes = &owner;
                return .Ok(bytes[2] as i32);
            } else { return .Err(2); }
        }
        fn main() -> i32 {
            for i in 0..12 {
                assert(step(true) == .Err(1));
                assert(step(false) == .Ok(42));
            }
            return 42;
        }
    "#;
    let checked = segel_frontend::check(source)
        .unwrap()
        .with_heap_budget(Some(12));
    let expected = evaluate(
        checked.program(),
        checked.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("unwrap".to_owned(), segel_native::Backend::Llvm)].into(),
            ..BuildOptions::default()
        });
    }
    compare_lowered(source, &checked, expected, modes);
}

#[test]
fn prefix_views_check_the_length_and_exclude_spare_capacity() {
    for (used, index) in [(5, 0), (1, 1)] {
        let source = format!(
            "struct sealed Prefix view(bytes[..used]) {{ bytes:Box<[u8]>, used:usize }}
            fn main()->i32 {{
                with core::box<[u8]>(4) as owner {{
                    let p=Prefix {{ bytes:owner, used:{used} }};
                    let view=&p;
                    return view[{index}] as i32;
                }}
            }}"
        );
        let checked = segel_frontend::check(&source).unwrap();
        let expected = evaluate(
            checked.program(),
            checked.entry().unwrap(),
            &[],
            Limits::default(),
        );
        assert!(matches!(
            expected,
            Err(Failure::Trap {
                kind: segel_core::Trap::IndexOutOfBounds,
                ..
            })
        ));
        compare_lowered(&source, &checked, expected, shared_profiles());
    }
}

#[test]
fn text_slicing_checks_both_endpoints_including_empty_interior_ranges() {
    use segel_frontend::{ProjectSource, check_project};
    for range in ["1..2", "0..1", "1..1", "0..3"] {
        let source = format!(
            r#"
            use string::String;
            use string::from_utf8;
            fn main()->i32 {{
                match from_utf8(b"\xc3\xa9") {{
                    .Err(_) => {{ return -1; }}
                    .Ok(s) => {{
                        let text = &s;
                        let part: &String = &text[{range}];
                        return part.len as i32;
                    }}
                }}
            }}"#
        );
        let checked = check_project(
            &[
                ProjectSource {
                    module: "app",
                    source: &source,
                },
                ProjectSource {
                    module: "string",
                    source: include_str!("../../../stdlib/string.sg"),
                },
                ProjectSource {
                    module: "utf8",
                    source: include_str!("../../../stdlib/utf8.sg"),
                },
                ProjectSource {
                    module: "vector",
                    source: include_str!("../../../stdlib/vector.sg"),
                },
            ],
            "app",
        )
        .unwrap();
        let expected = evaluate(
            checked.program(),
            checked.entry().unwrap(),
            &[],
            Limits::default(),
        );
        let trap = if range == "0..3" {
            segel_core::Trap::IndexOutOfBounds
        } else {
            segel_core::Trap::AssertionFalse
        };
        assert!(matches!(expected,Err(Failure::Trap{kind,..}) if kind==trap));
        compare_lowered(&source, &checked, expected, shared_profiles());
    }
}

#[test]
fn field_exchange_preserves_siblings_and_releases_interrupted_transfers() {
    let source = r#"
        struct Pair { first:Box<i32>, second:Box<i32> }
        fn cell(n:i32)->Box<i32> { with core::box<i32>(n) as b { return b; } }
        fn maybe(ok:bool)->Result<Box<i32>,i32> {
            if ok { return .Ok(cell(21)); }
            return .Err(1);
        }
        fn sum(a:Box<i32>, b:Box<i32>)->i32 {
            let x=&a; let y=&b;
            return x[0]+y[0];
        }
        fn attempt(mode:i32)->Result<i32,i32> {
            var pair=Pair { first:cell(19), second:cell(23) };
            let answer=sum(core::replace_field(pair.first,maybe(mode!=0)?),
                           core::replace_field(pair.second,maybe(mode==2)?));
            let a=&pair.first; let b=&pair.second;
            assert(a[0]+b[0]==42);
            return .Ok(answer);
        }
        pub fn main()->i32 {
            for mode in 0..3 {
                assert((attempt(mode)==.Err(1))==(mode!=2));
            }
            return match attempt(2) { .Ok(answer)=>answer, .Err(_)=>-1 };
        }
    "#;
    let module = segel_frontend::check(source)
        .unwrap()
        .with_heap_budget(Some(16));
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    let mut modes = shared_profiles();
    if cfg!(feature = "llvm") {
        modes.push(BuildOptions {
            function_backend: [("attempt".to_owned(), segel_native::Backend::Llvm)].into(),
            use_ir_lowering: true,
            ..BuildOptions::default()
        });
    }
    compare_lowered(source, &module, expected, modes);
}

#[test]
fn field_exchange_evaluates_replacement_before_reading_the_previous_value() {
    for modifier in ["", "noncopy"] {
        let source = format!(
            "struct {modifier} Pair {{ x:i32,y:i32 }}
            pub fn main()->i32 {{
                var p=Pair{{x:19,y:2}};
                let old=core::replace_field(p.x,core::replace_field(p.x,21));
                assert(p.x==19 && old==21);
                return p.x+p.y+old;
            }}"
        );
        compare_shared(&source, shared_profiles());
    }
}

#[test]
fn floating_equality_descends_into_active_generic_payloads_and_arrays() {
    let source = include_str!("../../../examples/float-equality.sg");
    let module = segel_frontend::check(source).unwrap();
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    compare_lowered(source, &module, expected, shared_profiles());
    #[cfg(feature = "llvm")]
    compare_hybrid(source, &["equal"]);
}

#[test]
fn arithmetic_nan_bits_are_canonical_at_observation_boundaries() {
    let source = r#"
        struct Sample { x: f32, y:f32 }
        fn bits(x:f32)->u32 = core::bit_cast::<u32>(x);
        fn chain(x:f32)->f32 = (x + 1.0) * (x - 2.0) / (x + 3.0);
        fn verify(x:f32, y:f64)->i32 {
            assert(bits(chain(x)) == 0x7fc00000);
            assert(bits(-(x + 1.0)) == 0xffc00000);
            assert(core::bit_cast::<u64>((y+y) * (y-y)) == 0x7ff8000000000000);
            assert(!((x-1.0) == (x-1.0)) && ((x+x)*x != 1.0));
            var s=Sample{x:x*x,y:x};
            assert(bits(core::replace_field(s.x,x/2.0)) == 0x7fc00000);
            assert(bits(s.x) == 0x7fc00000 && bits(s.y) == 0xff812345);
            let a=[x+1.0,x/x];
            var b=[x;2];
            b[0]=a[0]+x;
            assert(bits(a[1]) == 0x7fc00000 && bits(b[0]) == 0x7fc00000);
            let tagged:Option<f32> = .Some(x-x);
            match tagged {
                .None=>{return -1;}
                .Some(z)=>{assert(bits(z)==0x7fc00000);}
            }
            return 42;
        }
        fn main()->i32 = verify(core::bit_cast::<f32>(0xff812345u32),
                                core::bit_cast::<f64>(0xfff0000000000011u64));
    "#;
    let module = segel_frontend::check(source).unwrap();
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    compare_lowered(source, &module, expected, shared_profiles());
    #[cfg(feature = "llvm")]
    compare_hybrid(source, &["chain", "bits"]);
}

#[cfg(feature = "llvm")]
#[test]
fn llvm_only_normalizes_the_observable_arithmetic_result() {
    let module = segel_frontend::check(
        "fn polynomial(x:f64)->f64 = (x+1.0)*(x-2.0); fn main()->i32 = polynomial(4.0) as i32;",
    )
    .unwrap();
    let ir = segel_native::lower_to_ir(&module).unwrap();
    let llvm = segel_native::llvm_backend::generate_ir_from_ir(&ir, None).unwrap();
    assert_eq!(llvm.matches("fcmp uno").count(), 1, "{llvm}");
    assert!(!llvm.contains(" fast "));
}

#[test]
fn packed_assignment_preserves_sibling_exchanges_in_the_right_operand() {
    let source = r#"
        struct Pair { x:i32, y:i32 }
        fn update(p:Pair)->i32 {
            var r=p;
            r.x += core::replace_field(r.y,20);
            assert(r.x==22 && r.y==20);
            r.y = core::replace_field(r.x,20);
            assert(r.x==20 && r.y==22);
            r.x += core::replace_field(r.x,11);
            assert(r.x==40);
            return r.x+r.y-20;
        }
        fn main()->i32 = update(Pair{x:10,y:12});
    "#;
    let module = segel_frontend::check(source).unwrap();
    let expected = evaluate(
        module.program(),
        module.entry().unwrap(),
        &[],
        Limits::default(),
    );
    assert_eq!(expected, Ok(Value::Int(segel_core::Type::I32, 42)));
    compare_lowered(source, &module, expected, shared_profiles());
    #[cfg(feature = "llvm")]
    compare_hybrid(source, &["update"]);
}
