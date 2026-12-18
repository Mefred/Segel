use std::{path::Path, process::Command};

#[test]
fn evaluates_example() {
    let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/sum.sg");
    let output = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("eval")
        .arg(input)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(output.stdout, b"115\n");
}

#[test]
fn session_caches_checks_and_commits_only_checked_edits() {
    use std::{io::Write, process::Stdio};

    use serde_json::{Value, json};

    let source = "// é\npub fn main() -> i32 = 42;";
    let at = source.find("42").unwrap();
    let changes = |expected: &str, replacement: &str| json!([{"start": at, "end": at + 2, "expected": expected, "replacement": replacement}]);
    let requests = [
        json!({"protocol": 1, "op": "open", "source": source}),
        json!({"protocol": 1, "op": "symbols", "version": 1}),
        json!({"protocol": 1, "op": "check", "version": 1}),
        json!({"protocol": 1, "op": "open", "source": source}),
        json!({"protocol": 1, "op": "edit", "version": 0, "edits": changes("42","43")}),
        json!({"protocol": 1, "op": "edit", "version": 1, "edits": changes("42","true")}),
        json!({"protocol": 1, "op": "edit", "version": 1, "edits": changes("42","43")}),
        json!({"protocol": 1, "op": "edit", "version": 2, "edits": changes("42","44")}),
        json!({"protocol": 1, "op": "edit", "version": 2, "edits": [{"start": 4, "end": 5, "expected": "", "replacement": ""}]}),
        json!({"protocol": 1, "op": "symbols", "version": 2}),
        json!({"protocol": 2, "op": "check", "version": 2}),
    ];
    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for line in &requests {
        writeln!(input, "{line}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), requests.len());
    let body = &replies[1]["symbols"][0]["body_span"];
    let (start, end) = (
        body["start"].as_u64().unwrap() as usize,
        body["end"].as_u64().unwrap() as usize,
    );
    assert_eq!(&source[start..end], "= 42;");
    assert_eq!(replies[2]["valid"], true);
    assert_eq!(replies[3]["version"], 1);
    assert_eq!(replies[4]["code"], "stale_version");
    assert_eq!(replies[5]["candidate_diagnostic"]["code"], "S0102");
    assert_eq!(replies[5]["version"], 1);
    assert_eq!(replies[6]["version"], 2);
    assert_eq!(replies[7]["code"], "text_mismatch");
    assert_eq!(replies[8]["code"], "invalid_range");
    assert_eq!(replies[9]["symbols"][0]["name"], "main");
    assert_eq!(replies[10]["code"], "unsupported_protocol");
}

#[test]
fn project_session_keeps_box_loans_revision_checked() {
    use serde_json::{Value, json};
    use std::{fs, io::Write, process::Stdio};

    let directory = tempfile::tempdir().unwrap();
    let manifest = directory.path().join("project.sgproject");
    let executable = directory.path().join("app");
    fs::write(
        &manifest,
        r#"{"format":1,"root":"app","heap_budget":8,"modules":[{"name":"app","path":"app.sg"},{"name":"storage","path":"storage.sg"}]}"#,
    )
    .unwrap();
    fs::write(
        directory.path().join("storage.sg"),
        "pub fn make() -> Box<i64> { with core::box<i64>(40) as item { return item; } }",
    )
    .unwrap();
    fs::write(
        directory.path().join("app.sg"),
        "use storage::make; struct Holder { data: Box<i64> } pub fn main() -> i32 { with core::open_box(make()) as cell { return cell[0] as i32; } }",
    )
    .unwrap();
    let test = |version, value| {
        json!({
            "protocol":1,"version":version,"op":"test_ir","optimized":true,
            "function":"app::main","cases":[{"expect":{"status":"return","value":{"type":"i32","value":value}}}]
        })
    };
    let replace = |version, body| {
        json!({
            "protocol":1,"version":version,"op":"replace_body","function":"app::main",
            "form":"statements","body":body
        })
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .arg(&manifest)
        .arg("--native-output")
        .arg(&executable)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for request in [
        test(1, 40),
        replace(
            1,
            "var item = make(); with &mut item as cell { cell[0] += 2; } let read = &item; return read[0] as i32;",
        ),
        test(2, 42),
        replace(
            2,
            "let item = make(); let read = &item; core::drop_box(item); return read[0] as i32;",
        ),
        test(2, 42),
        replace(
            2,
            "let item = make(); var h = Holder { data: item }; let cell = &mut h.data; cell[0] += 2; return cell[0] as i32;",
        ),
        test(3, 42),
        replace(
            3,
            "let item = make(); let h = Holder { data: item }; let cell = &h.data; core::drop_box(h); return cell[0] as i32;",
        ),
        test(3, 42),
        json!({"protocol":1,"version":3,"op":"build_native"}),
    ] {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let replies: Vec<Value> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for index in [0, 2, 4, 6, 8] {
        assert_eq!(replies[index]["passed"], true, "{replies:?}");
    }
    assert_eq!(replies[1]["rechecked_functions"], 1, "{replies:?}");
    assert_eq!(replies[3]["candidate_diagnostic"]["code"], "S0112");
    assert_eq!(replies[3]["version"], 2);
    assert_eq!(replies[5]["rechecked_functions"], 1, "{replies:?}");
    assert_eq!(replies[7]["candidate_diagnostic"]["code"], "S0112");
    assert_eq!(replies[7]["version"], 3);
    assert_eq!(
        Command::new(executable)
            .status()
            .unwrap_or_else(|e| panic!("{e}: {replies:?}"))
            .code(),
        Some(42),
        "{replies:?}"
    );
}

#[test]
fn named_body_replacement_keeps_declaration_boundaries_and_refreshes_ir() {
    use serde_json::{Value, json};
    use std::{io::Write, process::Stdio};

    let replace = |version, function, body| json!({"protocol":1,"op":"replace_body","version":version,"function":function,"body":body});
    let test = |version, optimized, value| {
        json!({"protocol":1,"op":"test_ir","version":version,"function":"caller","optimized":optimized,
            "cases":[{"args":[4],"expect":{"status":"return","value":{"type":"i32","value":value}}}]})
    };
    let requests = [
        json!({"protocol":1,"op":"open","source":
            "fn leaf(x: i32) -> i32 = x;\nfn caller(x: i32) -> i32 = leaf(x);"}),
        test(1, false, 4),
        test(1, true, 4),
        replace(1, "leaf", "= 81; fn added() -> i32 = 5;"),
        replace(1, "leaf", "{ return false; }"),
        test(1, false, 4),
        replace(1, "leaf", "\nfn leaf( x:i32 )->i32 { return x + 16; }\n"),
        replace(1, "leaf", "= 75;"),
        replace(2, "absent", "= 0;"),
        test(2, false, 20),
        test(2, true, 20),
        json!({"protocol":1,"op":"context","version":2,"names":["leaf","caller"],"bodies":true,"callees":true}),
        json!({"protocol":1,"op":"test_ir","version":2,"function":"caller","first_failure":true,
            "observe":{"return_limit":1},
            "cases":[{"args":[0]},
                     {"args":[4],"expect":{"status":"return","value":{"type":"i32","value":99}}},
                     {"args":[8]}]}),
        json!({"protocol":1,"op":"test_ir","version":2,"function":"caller","first_failure":true,
            "cases":[{"args":[0]},{"args":[4]}]}),
        json!({"protocol":1,"op":"replace_body","version":2,"function":"caller","body":"x","form":"expression"}),
        json!({"protocol":1,"op":"context","version":3,"names":["caller"],"callees":true}),
    ];
    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for request in requests {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for index in [1, 2, 5, 9, 10] {
        assert_eq!(replies[index]["passed"], true, "{}", replies[index]);
    }
    assert_eq!(replies[3]["code"], "expected_single_body");
    assert_eq!(replies[4]["candidate_diagnostic"]["code"], "S0102");
    assert_eq!(replies[6]["rechecked_functions"], 1);
    assert_eq!(replies[7]["code"], "stale_version");
    assert_eq!(replies[8]["code"], "unknown_function");
    assert_eq!(replies[11]["functions"][0]["body"], "{ return x + 16; }");
    assert_eq!(replies[11]["functions"][1]["body"], "= leaf(x);");
    assert_eq!(replies[11]["functions"][1]["callees"][0]["name"], "leaf");
    assert_eq!(replies[12]["passed"], false);
    assert_eq!(replies[12]["tested"], 2);
    assert_eq!(replies[12]["failure"]["index"], 1);
    assert_eq!(
        replies[12]["failure"]["case"]["result"]["value"]["value"],
        20
    );
    let observations = &replies[12]["failure"]["case"]["observations"];
    assert_eq!(
        observations["returns"],
        json!([{"function":"leaf","value":{"type":"i32","value":20}}])
    );
    assert_eq!(observations["returns_truncated"], true);
    assert_eq!(replies[13]["passed"], true);
    assert_eq!(replies[13]["tested"], 2);
    assert!(replies[13]["failure"].is_null());
    assert_eq!(replies[14]["version"], 3);
    assert_eq!(replies[15]["functions"][0]["callees"], json!([]));
}

#[test]
fn checks_and_evaluates_the_packet_project() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/packet-project/project.sgproject");
    for (command, expected) in [("check", b"".as_slice()), ("eval", b"0\n".as_slice())] {
        let output = Command::new(env!("CARGO_BIN_EXE_segel"))
            .arg(command)
            .arg(&manifest)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        assert_eq!(output.stdout, expected);
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "llvm"))]
#[test]
fn project_native_build_reuses_only_unchanged_llvm_partitions() {
    use serde_json::{Value, json};
    use std::{
        fs,
        io::{BufRead, BufReader, Write},
        process::Stdio,
    };

    let project = tempfile::tempdir().unwrap();
    let manifest = project.path().join("native.sgproject");
    let executable = project.path().join("program");
    fs::write(
        &manifest,
        r#"{"format":1,"root":"app","modules":[
            {"name":"app","path":"app.sg"},{"name":"hot","path":"hot.sg"},
            {"name":"tail","path":"tail.sg"}]}"#,
    )
    .unwrap();
    for (name, source) in [
        (
            "app.sg",
            "use hot::run; use tail::cold; fn main() -> i32 = run(5) + cold();",
        ),
        (
            "hot.sg",
            "fn helper(x: i32) -> i32 = x + 2; pub fn run(x: i32) -> i32 = helper(x);",
        ),
        ("tail.sg", "pub fn cold() -> i32 = 3;"),
    ] {
        fs::write(project.path().join(name), source).unwrap();
    }
    let mut session = Command::new(env!("CARGO_BIN_EXE_segel"))
        .args([
            "session",
            manifest.to_str().unwrap(),
            "--native-output",
            executable.to_str().unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = session.stdin.take().unwrap();
    let mut output = BufReader::new(session.stdout.take().unwrap());
    let mut request = |request: Value| {
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };
    let build = |version, no_opt| json!({"protocol":1,"version":version,"op":"build_native","llvm_island":"hot::run","no_opt":no_opt});
    let edit = |version, function, body| json!({"protocol":1,"version":version,"op":"replace_body","function":function,"body":body});
    let run = || Command::new(&executable).status().unwrap().code().unwrap();
    assert_eq!(request(build(1, false))["llvm_object_hits"], 0);
    assert_eq!(run(), 10);
    let original = fs::read(&executable).unwrap();
    assert_eq!(request(build(1, false))["llvm_object_hits"], 1);
    assert_eq!(fs::read(&executable).unwrap(), original);
    assert_eq!(request(edit(1, "tail::cold", "= 9;"))["version"], 2);
    let found = request(json!({"protocol":1,"version":2,"op":"find","prefix":"hot::"}));
    assert_eq!(found["functions"], json!(["hot::helper", "hot::run"]));
    assert_eq!(found["function_count"], 2);
    assert_eq!(request(build(1, false))["code"], "stale_version");
    assert_eq!(request(build(2, false))["llvm_object_hits"], 1);
    assert_eq!(run(), 16);
    assert_eq!(request(edit(2, "hot::helper", "= x + 4;"))["version"], 3);
    assert_eq!(request(build(3, false))["llvm_object_hits"], 0);
    assert_eq!(run(), 18);
    assert_eq!(request(build(3, true))["llvm_object_hits"], 0);
    assert_eq!(request(build(3, true))["llvm_object_hits"], 1);
    assert_eq!(request(build(3, false))["llvm_object_hits"], 1);
    assert_eq!(run(), 18);
    drop(input);
    assert!(session.wait().unwrap().success());
}

#[test]
fn project_sessions_refresh_imported_constants_and_keep_failed_edits_atomic() {
    use serde_json::{Value, json};
    use std::{fs, io::Write, process::Stdio};

    let directory = tempfile::tempdir().unwrap();
    let manifest = directory.path().join("project.sgproject");
    fs::write(
        &manifest,
        r#"{
        "format":1,"root":"app", "modules":[
            {"name":"app","path":"app.sg"}, {"name":"layout","path":"layout.sg"}],
        "capabilities":{"timing":{"sleep":true}}
    }"#,
    )
    .unwrap();
    let source = "pub const SIZE: usize = 4;";
    fs::write(directory.path().join("layout.sg"), source).unwrap();
    fs::write(directory.path().join("app.sg"),
        "use layout::SIZE; fn spare() -> i32 = 1; pub fn main() -> i32 effects(io) { let bytes = [2u8; SIZE]; return bytes.len as i32; }").unwrap();
    let at = source.find('4').unwrap();
    let update = |version, expected, replacement| {
        json!({
            "protocol":1,"version":version,"op":"edit_project","edits":[
                {"module":"layout","start":at,"end":at+1,"expected":expected,"replacement":replacement}]
        })
    };
    let test = |version, value| {
        json!({
            "protocol":1,"version":version,"op":"test_ir","optimized":true,"function":"app::main",
            "cases":[{"expect":{"status":"return","value":{"type":"i32","value":value}}}]
        })
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .arg(&manifest)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for request in [
        test(1, 4),
        json!({"protocol":1,"version":1,"op":"replace_body","function":"app::main",
               "form":"statements","body":"let bytes = [3u8; SIZE]; return bytes.len as i32 + 1;"}),
        test(2, 5),
        update(2, "4", "7"),
        test(3, 8),
        update(3, "7", "1 / 0"),
        test(3, 8),
        json!({"protocol":1,"version":3,"op":"context","names":["layout::SIZE","app::main"]}),
    ] {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for index in [0, 2, 4, 6] {
        assert_eq!(replies[index]["passed"], true, "{replies:?}");
    }
    assert_eq!(replies[1]["rechecked_functions"], 1);
    assert_eq!(replies[3]["rechecked_functions"], 2);
    assert_eq!(replies[5]["version"], 3);
    assert_eq!(
        replies[5]["candidate_diagnostic"]["code"], "S0140",
        "{replies:?}"
    );
    assert_eq!(
        replies[7]["constants"][0],
        json!({"name":"layout::SIZE","value":{"kind":"int","value":["usize",7]}})
    );
}

#[test]
fn project_sessions_retrieve_focused_context_and_commit_cross_module_edits_atomically() {
    use serde_json::{Value, json};
    use std::{io::Write, process::Stdio};

    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/stream-project/project.sgproject");
    let app = include_str!("../../../examples/stream-project/main.sg");
    let library = include_str!("../../../examples/stream-project/ascii.sg");
    let rename = |module, start| {
        json!({
            "module": module, "start": start, "end": start + "uppercase".len(),
            "expected": "uppercase", "replacement": "transform"
        })
    };
    let provider = rename("ascii", library.find("uppercase").unwrap());
    let uses: Vec<_> = app
        .match_indices("uppercase")
        .map(|(start, _)| rename("app", start))
        .collect();
    let batch =
        |version, edits| json!({"protocol":1,"op":"edit_project","version":version,"edits":edits});
    let context = |version, names, bodies| json!({"protocol":1,"op":"context","version":version,"names":names,"bodies":bodies});
    let mut session = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .arg(&manifest)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = session.stdin.take().unwrap();
    for request in [
        context(1, vec!["ascii::uppercase", "app::main"], true),
        batch(1, vec![provider.clone()]),
        context(1, vec!["ascii::uppercase"], false),
        batch(1, [vec![provider], uses].concat()),
        context(1, vec!["ascii::uppercase"], false),
        context(2, vec!["ascii::transform", "app::filter"], true),
        json!({"protocol":1,"op":"check","version":2}),
        json!({"protocol":1,"op":"probe_streams","version":2,"input":[97,98,255],"chunk":1}),
        json!({"protocol":1,"op":"probe_streams","version":2,"input":[97],"chunk":0}),
        json!({"protocol":1,"op":"replace_body","version":2,"function":"ascii::transform","body":"{}"}),
        json!({"protocol":1,"op":"probe_streams","version":3,"input":[97,98,255],"chunk":1}),
    ] {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = session.wait_with_output().unwrap();
    assert!(output.status.success());
    let replies: Vec<Value> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let original = &replies[0]["functions"][0];
    assert_eq!(
        original["header"],
        "pub fn uppercase(bytes: &mut [u8]) -> ()"
    );
    assert_eq!(original["module"], "ascii");
    let offset = original["body_span"]["start"].as_u64().unwrap() as usize;
    assert_eq!(offset, library.find('{').unwrap());
    assert!(
        replies[0]["functions"][1]["header"]
            .as_str()
            .unwrap()
            .contains("effects(io)")
    );
    assert_eq!(replies[1]["status"], "rejected");
    assert_eq!(replies[1]["version"], 1);
    assert_eq!(replies[1]["candidate_diagnostic"]["module"], "app");
    assert!(replies[2]["functions"][0].get("body").is_none());
    assert_eq!(replies[3]["version"], 2);
    assert_eq!(replies[4]["code"], "stale_version");
    assert_eq!(
        replies[5]["functions"][0]["header"],
        "pub fn transform(bytes: &mut [u8]) -> ()"
    );
    assert!(
        replies[5]["functions"][1]["body"]
            .as_str()
            .unwrap()
            .contains("transform(")
    );
    assert_eq!(replies[6]["valid"], true);
    assert_eq!(
        replies[7]["probe"]["outcome"],
        json!({"status":"return","value":0})
    );
    assert_eq!(replies[7]["probe"]["output"], json!([65, 66, 255]));
    assert_eq!(replies[7]["probe"]["consumed"], 3);
    assert_eq!(replies[7]["probe"]["read_calls"], 4);
    assert_eq!(replies[7]["probe"]["write_calls"], 3);
    assert_eq!(replies[8]["code"], "probe_input_limit");
    assert_eq!(replies[9]["rechecked_functions"], 1);
    assert_eq!(replies[10]["probe"]["output"], json!([97, 98, 255]));
}

#[test]
fn ir_inspection_and_session_tests_follow_the_checked_revision() {
    use serde_json::{Value, json};
    use std::{io::Write, process::Stdio};

    let source = "fn double(x: i32) -> i32 = x + x;";
    let start = source.find("x + x").unwrap();
    let request = |version, optimized, expected| {
        json!({
            "protocol": 1, "op": "test_ir", "version": version, "function": "double", "optimized": optimized,
            "cases": [
                {"args": [21], "expect": {"status": "return", "value": {"type": "i32", "value": expected}}},
                {"args": [2147483647], "expect": {"status": "trap", "value": {
                    "kind": "arithmetic_overflow", "span": {"start": start + 2, "end": start + 3}
                }}}
            ]
        })
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for request in [
        json!({"protocol": 1, "op": "open", "source": source}),
        request(1, false, 42),
        request(1, true, 42),
        json!({"protocol": 1, "op": "edit", "version": 1,
            "edits": [{"start": start + 2, "end": start + 3, "expected": "+", "replacement": "-"}]}),
        request(1, false, 42),
        request(2, false, 0),
    ] {
        writeln!(stdin, "{request}").unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies[1]["passed"], true, "{replies:?}");
    assert_eq!(replies[2]["passed"], true, "{replies:?}");
    assert_eq!(replies[4]["code"], "stale_version");
    assert_eq!(replies[5]["cases"][0]["matched"], true);
    assert_eq!(replies[5]["cases"][1]["matched"], false);

    let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/sum.sg");
    let output = Command::new(env!("CARGO_BIN_EXE_segel"))
        .args(["emit-ir", "--json", "--opt", "--function=main"])
        .arg(input)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let ir: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(ir["functions"].as_array().unwrap().len(), 1);
    assert_eq!(ir["functions"][0]["function"]["name"], "main");
    assert!(ir["functions"][0]["optimization"]["constants_folded"].is_number());
    assert_eq!(ir["callees"].as_array().unwrap().len(), 1);
    assert_eq!(ir["callees"][0]["id"], 0);
    assert_eq!(ir["callees"][0]["name"], "square");
    assert_eq!(ir["heap_limit"], 1 << 20);
}

#[test]
fn ir_batch_round_trips_wide_enum_arguments_and_observes_failed_locals() {
    use serde_json::{Value, json};
    use std::{io::Write, process::Stdio};

    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("wide.sg");
    std::fs::write(
        &source,
        "
        struct Pair { left: u64, right: u64, status: Option<u8> }
        fn round_trip(value: Option<Result<Pair, u8>>, fail: bool) -> Option<Result<Pair, u8>> {
            var saved = value;
            assert(!fail);
            return saved;
        }
    ",
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("test-ir")
        .arg(source)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let arg = json!({"variant":"Some","payload":{"variant":"Ok","payload":{
        "left":9,"right":11,"status":{"variant":"Some","payload":5}
    }}});
    let value = json!({"variant":"Some","payload":{"variant":"Ok","payload":{
        "left":{"type":"u64","value":9},"right":{"type":"u64","value":11},
        "status":{"variant":"Some","payload":{"type":"u8","value":5}}
    }}});
    write!(
        child.stdin.take().unwrap(),
        "{}",
        json!({
            "function":"round_trip", "optimized":false, "observe":{"locals_on_failure":true},
            "cases":[
                {"args":[arg,false],"expect":{"status":"return_variant","value":{
                    "name":"Option", "variant":value["variant"], "payload":value["payload"]
                }}},
                {"args":[arg,true]}
            ]
        })
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{:?}", output.stderr);
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["cases"][0]["matched"], true, "{reply}");
    assert_eq!(reply["cases"][1]["result"]["status"], "trap", "{reply}");
    let witness = &reply["cases"][1]["observations"]["failure"]["locals"];
    assert!(
        witness.as_array().unwrap().iter().any(|local| {
            local["value"]["variant"] == value["variant"]
                && local["value"]["payload"] == value["payload"]
        }),
        "{reply}"
    );
}

#[test]
fn ir_batch_accepts_and_reports_mutated_slices_of_copyable_variants() {
    use serde_json::{Value, json};
    use std::{io::Write, process::Stdio};

    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("change.sg");
    std::fs::write(
        &source,
        "
        struct Pair { left: u64, right: u64 }
        fn take_first(values: &mut [Option<Pair>]) -> Option<Pair> {
            let old = values[0];
            values[0] = .None;
            return old;
        }
    ",
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("test-ir")
        .arg(source)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    write!(child.stdin.take().unwrap(), "{}", json!({
        "function":"take_first",
        "optimized":true,
        "cases":[{
            "args":[[{"variant":"Some","payload":{"left":9,"right":11}},{"variant":"None"}]],
            "expect":{"status":"return_variant","value":{"name":"Option","variant":"Some","payload":{
                "left":{"type":"u64","value":9},"right":{"type":"u64","value":11}
            }}},
            "expect_mutated":[{"argument":0,"values":[{"variant":"None"},{"variant":"None"}]}]
        }]
    })).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["cases"][0]["matched"], true, "{reply}");
}

#[test]
fn manifest_heap_budget_is_shared_by_ir_tests_and_native_builds() {
    use serde_json::{Value, json};
    use std::{io::Write, process::Stdio};

    let directory = tempfile::tempdir().unwrap();
    let manifest = directory.path().join("app.sgproject");
    std::fs::write(
        &manifest,
        r#"{"format":1,"root":"app","heap_budget":0,"modules":[{"name":"app","path":"app.sg"}]}"#,
    )
    .unwrap();
    std::fs::write(
        directory.path().join("app.sg"),
        r#"
        pub fn main() -> i32 {
            with core::alloc<u32>(0) as empty { assert(empty.len == 0); }
            with core::alloc<u64>(1) as words { return words[0] as i32; } else { return 9; }
        }
    "#,
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("test-ir")
        .arg(&manifest)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    write!(child.stdin.take().unwrap(), "{}", json!({
        "function":"app::main", "cases":[{"expect":{"status":"return","value":{"type":"i32","value":9}}}]
    })).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    let reply: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(reply["cases"][0]["matched"], true, "{reply}");

    let mut session = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .arg(&manifest)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = session.stdin.take().unwrap();
    let test = |version, value| {
        json!({
            "protocol":1, "version":version, "op":"test_ir", "function":"app::main", "optimized":true,
            "cases":[{"expect":{"status":"return","value":{"type":"i32","value":value}}}]
        })
    };
    for request in [
        json!({"protocol":1,"version":1,"op":"find"}),
        test(1, 9),
        json!({"protocol":1,"version":1,"op":"replace_body","function":"app::main",
               "form":"statements","body":"with core::alloc<u64>(1) as words { return words[0] as i32; } else { return 10; }"}),
        test(2, 10),
        json!({"protocol":1,"version":2,"op":"context","names":["app::main"],"bodies":false}),
    ] {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = session.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let budget = json!({"live_byte_limit":0,"allocation_byte_limit":1048576});
    assert_eq!(replies[0]["heap"], budget, "{replies:?}");
    assert_eq!(replies[1]["cases"][0]["matched"], true, "{replies:?}");
    assert_eq!(replies[2]["rechecked_functions"], 1, "{replies:?}");
    assert_eq!(replies[3]["cases"][0]["matched"], true, "{replies:?}");
    assert_eq!(replies[4]["heap"], budget, "{replies:?}");

    let executable = directory.path().join("check-quota");
    let build = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("build")
        .arg(manifest)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(9));
}

#[test]
fn incremental_project_body_edits_reuse_imported_signatures_and_interpreters() {
    use serde_json::{Value, json};
    use std::{fs, io::Write, process::Stdio};

    let directory = tempfile::tempdir().unwrap();
    let manifest = directory.path().join("case.sgproject");
    let main = "use lib::called;\nfn main() -> i32 = called(4) + 10;";
    let library = "pub fn called(x: i32) -> i32 = x + 3;\nfn another(x: i32) -> i32 = 10 / x;";
    fs::write(directory.path().join("app.sg"), main).unwrap();
    fs::write(directory.path().join("lib.sg"), library).unwrap();
    fs::write(&manifest, r#"{"format":1,"root":"app","modules":[{"name":"app","path":"app.sg"},{"name":"lib","path":"lib.sg"}]}"#).unwrap();
    let edit = |module, start, old: &str, new| {
        json!({
            "module": module, "start": start, "end": start + old.len(), "expected": old, "replacement": new
        })
    };
    let apply =
        |version, edits| json!({"protocol":1,"version":version,"op":"edit_project","edits":edits});
    let probe = |version, optimized, expected| {
        json!({
            "protocol":1,"version":version,"op":"test_ir","function":"app::main","optimized":optimized,
            "cases":[{"expect":{"status":"return","value":{"type":"i32","value":expected}}}]
        })
    };
    let left = main.rfind("10").unwrap();
    let right = library.find("+ 3").unwrap() + 2;
    let division = main.len() + 1 + library.find('/').unwrap();
    let trap = |version, optimized, displacement| {
        let start = division + displacement;
        json!({
            "protocol":1,"version":version,"op":"test_ir","function":"lib::another",
            "optimized":optimized,
            "cases":[{"args":[0],"expect":{"status":"trap","value":{
                "kind":"division_by_zero","span":{"start":start,"end":start + 1}
            }}}]
        })
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .arg(&manifest)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for request in [
        probe(1, false, 17),
        probe(1, true, 17),
        apply(
            1,
            vec![edit("app", left, "10", "20"), edit("lib", right, "3", "q")],
        ),
        probe(1, true, 17),
        apply(
            1,
            vec![edit("app", left, "10", "20"), edit("lib", right, "3", "7")],
        ),
        probe(2, false, 31),
        probe(2, true, 31),
        apply(2, vec![edit("app", left, "20", "210")]),
        probe(3, true, 221),
        trap(3, false, 1),
        trap(3, true, 1),
        apply(
            3,
            vec![edit("app", left, "210", "2"), edit("lib", right, "7", "11")],
        ),
        probe(4, true, 17),
        trap(4, false, 0),
        trap(4, true, 0),
    ] {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for index in [0, 1, 3, 5, 6, 8, 9, 10, 12, 13, 14] {
        assert_eq!(replies[index]["passed"], true, "{replies:?}");
    }
    assert_eq!(replies[2]["version"], 1);
    assert_eq!(replies[2]["status"], "rejected");
    assert_eq!(replies[2]["candidate_diagnostic"]["module"], "lib");
    assert_eq!(replies[4]["rechecked_functions"], 2);
    assert_eq!(replies[7]["rechecked_functions"], 1);
    assert_eq!(replies[11]["rechecked_functions"], 2);
}

#[test]
fn hosted_nominal_body_edits_preserve_warmed_interpreters() {
    use serde_json::{Value, json};
    use std::{fs, io::Write, process::Stdio};

    let dir = tempfile::tempdir().unwrap();
    let manifest = dir.path().join("case.sgproject");
    let app = r#"
        use data::Packet;
        use data::Fault;
        use data::decode;
        fn main(out: &mut host::Writer) -> i32 effects(io) {
            let response: Result<Packet, Fault> = decode(4);
            let value = match (response) { .Ok(packet) => packet.value, .Err(_) => 0 };
            with core::alloc(1) as bytes {
                bytes[0] = value as u8;
                return match (host::write(out, &*bytes)) { .Ok(_) => 0, .Err(_) => 1 };
            }
        }
    "#;
    let lib = r#"
        pub struct Packet { value: i32 }
        pub enum Fault { Bad }
        pub fn decode(value: i32) -> Result<Packet, Fault> = .Ok(Packet { value: value + 10 });
        fn untouched() -> i32 = 5;
    "#;
    fs::write(dir.path().join("app.sg"), app).unwrap();
    fs::write(dir.path().join("data.sg"), lib).unwrap();
    fs::write(&manifest, r#"{"format":1,"root":"app","streams":["stdout"],"modules":[{"name":"app","path":"app.sg"},{"name":"data","path":"data.sg"}]}"#).unwrap();
    let edit = |module, start: usize, old: &str, new| json!({"module":module,"start":start,"end":start + old.len(),"expected":old,"replacement":new});
    let apply =
        |version, edits| json!({"protocol":1,"version":version,"op":"edit_project","edits":edits});
    let probe = |version, optimized, byte| {
        json!({"protocol":1,"version":version,"op":"test_ir","function":"app::main","optimized":optimized,
               "cases":[{"args":["stdout"],"host":{},"expect":{"status":"return","value":{"type":"i32","value":0}},
                         "expect_stdout":[byte]}]})
    };
    let change = app.find("value as u8").unwrap();
    let constant = lib.rfind("10").unwrap();
    let introduction = app.find("let response").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .arg(&manifest)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for request in [
        probe(1, false, 14),
        probe(1, true, 14),
        apply(
            1,
            vec![
                edit("app", change, "value as u8", "(value + 1) as u8"),
                edit("data", constant, "10", "200"),
            ],
        ),
        probe(2, false, 205),
        probe(2, true, 205),
        apply(2, vec![edit("data", constant, "200", "true")]),
        probe(2, true, 205),
        apply(
            2,
            vec![edit(
                "app",
                introduction,
                "",
                "let marker: Option<u16> = .None; ",
            )],
        ),
        probe(3, true, 205),
    ] {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for index in [0, 1, 3, 4, 6, 8] {
        assert_eq!(replies[index]["passed"], true, "{replies:?}");
    }
    assert_eq!(replies[2]["rechecked_functions"], 2);
    assert_eq!(replies[5]["status"], "rejected");
    assert_eq!(replies[5]["candidate_diagnostic"]["module"], "data");
    assert_eq!(replies[7]["rechecked_functions"], 3);
    assert_eq!(replies[7]["status"], "ok");
}

#[test]
fn ir_batch_limits_apply_to_each_invocation_and_leave_the_session_budget_intact() {
    use serde_json::{Value, json};
    use std::{io::Write, process::Stdio};

    let source = r#"
        fn recurse(n: i32) -> i32 {
            if (n == 0) return 42;
            return recurse(n - 1);
        }
        fn allocate() -> i32 {
            with core::alloc(4096) as bytes {
                return bytes[0] as i32;
            }
        }
    "#;
    let test = |name, args: Value, limits: Value, expect: Value| {
        json!({"protocol":1,"version":1,"op":"test_ir","function":name,"optimized":true,
               "limits":limits,"cases":[{"args":args,"expect":expect},{"args":args,"expect":expect}]})
    };
    let returned = json!({"status":"return","value":{"type":"i32","value":42}});
    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for request in [
        json!({"protocol":1,"op":"open","source":source}),
        test(
            "recurse",
            json!([2]),
            json!({"fuel":1}),
            json!({"status":"out_of_fuel"}),
        ),
        test(
            "recurse",
            json!([2]),
            json!({"max_depth":1}),
            json!({"status":"max_depth_exceeded"}),
        ),
        test(
            "allocate",
            json!([]),
            json!({"memory_bytes":1024}),
            json!({"status":"memory_limit_exceeded"}),
        ),
        test(
            "recurse",
            json!([2]),
            json!({"fuel":1000001}),
            returned.clone(),
        ),
        test("recurse", json!([2]), json!(null), returned),
    ] {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for index in [1, 2, 3, 5] {
        assert_eq!(replies[index]["passed"], true, "{replies:?}");
    }
    assert_eq!(replies[1]["limits"]["fuel"], 1);
    assert_eq!(replies[4]["code"], "invalid_ir_test");
}

#[test]
fn ir_batch_accepts_binary_slices_and_checks_mutated_memory_before_traps() {
    use serde_json::{Value, json};
    use std::{io::Write, process::Stdio};

    let source = "fn update(data: &mut [u8], stop: bool) -> u8 { data[1] += 1; assert(!stop); return data[0]; }";
    let at = source.find("assert").unwrap();
    let end = at + "assert".len();
    let mutations = json!([{"argument": 0, "values": [
        {"type": "u8", "value": 17}, {"type": "u8", "value": 43}
    ]}]);
    let batch = json!({
        "protocol":1,"version":1,"op":"test_ir","function":"update","optimized":true,
        "cases":[
            {"args":[{"hex":"112a"},false],
             "expect":{"status":"return","value":{"type":"u8","value":17}},
             "expect_mutated":mutations},
            {"args":[[17,42],true],
             "expect":{"status":"trap","value":{"kind":"assertion_false","span":{"start":at,"end":end}}},
             "expect_mutated":mutations},
            {"args":[{"hex":"€"},false]}
        ]
    });
    let mut process = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = process.stdin.take().unwrap();
    writeln!(
        input,
        "{}",
        json!({"protocol":1,"op":"open","source":source})
    )
    .unwrap();
    writeln!(input, "{batch}").unwrap();
    drop(input);
    let output = process.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let reply: Value =
        serde_json::from_slice(output.stdout.split(|&byte| byte == b'\n').nth(1).unwrap()).unwrap();
    assert_eq!(reply["cases"][0]["matched"], true, "{reply:?}");
    assert_eq!(reply["cases"][1]["matched"], true, "{reply:?}");
    assert_eq!(reply["cases"][2]["result"]["status"], "invalid_invocation");
}

#[test]
fn ir_batch_accepts_packed_struct_arguments_by_named_field() {
    use serde_json::{Value, json};
    use std::{fs, io::Write, process::Stdio};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("point.sg");
    fs::write(
        &path,
        r#"
        struct Point { value: i16, flag: bool }
        fn toggle(input: Point) -> Point {
            var output = input;
            output.flag = !output.flag;
            return output;
        }
        fn toggle_first(points: &mut [Point]) -> Point {
            points[0] = toggle(points[0]);
            return points[0];
        }
    "#,
    )
    .unwrap();
    let mut process = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("test-ir")
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = process.stdin.take().unwrap();
    writeln!(
        stdin,
        "{}",
        json!({
            "function": "toggle_first",
            "cases": [{
                "args": [[{"value": -42, "flag": false}, {"value": 7, "flag": true}]],
                "expect": {"status": "return_aggregate", "value": {
                    "name": "Point", "fields": {
                        "value": {"type": "i16", "value": -42},
                        "flag": {"type": "bool", "value": true}
                    }
                }},
                "expect_mutated": [{"argument": 0, "values": [
                    {"value": {"type": "i16", "value": -42}, "flag": {"type": "bool", "value": true}},
                    {"value": {"type": "i16", "value": 7}, "flag": {"type": "bool", "value": true}}
                ]}]
            }]
        })
    )
    .unwrap();
    drop(stdin);
    let output = process.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["cases"][0]["matched"], true);
}

#[test]
fn ir_batch_returns_nested_structs_and_wide_slice_mutations() {
    use serde_json::{Value, json};
    use std::{fs, io::Write, process::Stdio};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wide.sg");
    fs::write(
        &path,
        r#"
        struct Member { kind: u8, amount: u64 }
        struct Record { active: bool, member: Member }
        fn replace_first(values: &mut [Record], replacement: Record) -> Record {
            let saved = values[0];
            values[0] = replacement;
            return saved;
        }
        "#,
    )
    .unwrap();
    let mut process = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("test-ir")
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let fields = |active, kind, amount: u64| {
        json!({
            "active": {"type": "bool", "value": active},
            "member": {"kind": {"type": "u8", "value": kind}, "amount": {"type": "u64", "value": amount}}
        })
    };
    writeln!(
        process.stdin.take().unwrap(),
        "{}",
        json!({
            "function": "replace_first", "optimized": true,
            "cases": [{
                "args": [[
                    {"active": true, "member": {"kind": 255, "amount": u64::MAX}},
                    {"active": false, "member": {"kind": 9, "amount": 890}}
                ], {"active": false, "member": {"kind": 4, "amount": 42}}],
                "expect": {"status": "return_aggregate", "value": {"name": "Record", "fields": fields(true, 255, u64::MAX)}},
                "expect_mutated": [{"argument": 0, "values": [fields(false, 4, 42), fields(false, 9, 890)]}]
            }]
        })
    ).unwrap();
    let output = process.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["cases"][0]["matched"], true);
}

#[test]
fn ir_batch_simulates_partial_stream_transfers_and_closed_output() {
    use serde_json::{Value, json};
    use std::{io::Write, process::Stdio};

    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/stream-project/project.sgproject");
    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("test-ir")
        .arg(manifest)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({
            "function": "app::main",
            "optimized": true,
            "cases": [
                {
                    "args": ["stdin", "stdout"],
                    "host": {"input": [97, 122, 255], "chunk": 2},
                    "expect": {"status": "return", "value": {"type": "i32", "value": 0}},
                    "expect_stdout": [65, 90, 255]
                },
                {
                    "args": ["stdin", "stdout"],
                    "host": {"input": [97], "stdout_closed": true},
                    "expect": {"status": "return", "value": {"type": "i32", "value": 4}},
                    "expect_stdout": []
                }
            ]
        })
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["passed"], true);
    assert_eq!(report["cases"][0]["host"]["consumed"], 3);
    assert_eq!(report["cases"][0]["host"]["output"], json!([65, 90, 255]));
    assert_eq!(report["cases"][0]["host"]["read_calls"], 3);
    assert_eq!(report["cases"][0]["host"]["write_calls"], 2);
    assert_eq!(report["cases"][1]["host"]["write_calls"], 1);
}

#[test]
fn ir_batch_accepts_and_returns_named_enum_variants() {
    use serde_json::{Value, json};
    use std::{fs, io::Write, process::Stdio};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("enum.sg");
    fs::write(
        &path,
        r#"
        enum Fault { None, Bad }
        fn translate(input: Result<i16, Fault>) -> Result<i32, Fault> {
            return .Ok((input? as i32) + 1);
        }
        "#,
    )
    .unwrap();
    let mut process = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("test-ir")
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        process.stdin.take().unwrap(),
        "{}",
        json!({
            "function": "translate",
            "optimized": true,
            "cases": [
                {"args": [{"variant": "Ok", "payload": -32768}], "expect": {
                    "status": "return_variant", "value": {
                        "name": "Result", "variant": "Ok", "payload": {"type": "i32", "value": -32767}
                    }
                }},
                {"args": [{"variant": "Err", "payload": {"variant": "Bad"}}], "expect": {
                    "status": "return_variant", "value": {
                        "name": "Result", "variant": "Err", "payload": {"variant": "Bad"}
                    }
                }}
            ]
        })
    )
    .unwrap();
    let output = process.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["cases"][0]["matched"], true);
    assert_eq!(report["cases"][1]["matched"], true);
}

#[test]
fn observed_ir_calls_report_the_same_failures_in_cli_and_session() {
    use serde_json::{Value, json};
    use std::{fs, io::Write, process::Stdio};

    let source = r#"
        fn divide(n: i32) -> i32 {
            let numerator = 42;
            if (n == 0) {
                let saved = 21;
                return numerator / n;
            }
            return numerator;
        }
        fn outer(n: i32) -> i32 = divide(n) + 1;
    "#;
    let batch = json!({
        "function": "outer",
        "optimized": true,
        "observe": {"trace_limit": 3, "coverage": true, "locals_on_failure": true},
        "cases": [{"args": [2]}, {"args": [0]}]
    });
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("observe.sg");
    fs::write(&path, source).unwrap();
    let mut cli = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("test-ir")
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(cli.stdin.take().unwrap(), "{batch}").unwrap();
    let output = cli.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();

    let mut session = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = session.stdin.take().unwrap();
    writeln!(
        stdin,
        "{}",
        json!({"protocol": 1, "op": "open", "source": source})
    )
    .unwrap();
    let mut request = batch.clone();
    request["protocol"] = json!(1);
    request["op"] = json!("test_ir");
    request["version"] = json!(1);
    writeln!(stdin, "{request}").unwrap();
    drop(stdin);
    let output = session.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let session_report: Value = serde_json::from_str(
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .last()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(session_report["cases"], report["cases"], "{session_report}");

    let success = &report["cases"][0];
    assert_eq!(success["result"]["value"]["value"], 43);
    assert!(success["observations"]["failure"].is_null());
    let trap = &report["cases"][1];
    assert_eq!(trap["result"]["value"]["kind"], "division_by_zero");
    let observations = &trap["observations"];
    assert_eq!(observations["trace_truncated"], true);
    assert_eq!(observations["trace"][2]["event"], "failure");
    assert_eq!(observations["failure"]["function"], "divide");
    assert_eq!(observations["failure"]["locals"][1]["value"]["value"], 42);
    assert_eq!(observations["failure"]["locals"][2]["value"]["value"], 21);
    assert!(
        observations["coverage"]
            .as_array()
            .unwrap()
            .iter()
            .any(|block| { block["function"] == "outer" && block["visits"] == 1 })
    );
}

#[test]
fn named_project_batch_accepts_checked_headers_and_rejects_partial_transactions() {
    use serde_json::{Value, json};
    use std::{
        fs,
        io::{BufRead, BufReader, Write},
        process::Stdio,
    };

    let directory = tempfile::tempdir().unwrap();
    let manifest = directory.path().join("demo.sgproject");
    fs::write(&manifest, r#"{"format":1,"root":"app","modules":[{"name":"app","path":"app.sg"},{"name":"wire","path":"wire.sg"}]}"#).unwrap();
    fs::write(directory.path().join("app.sg"),
        "use wire::word;\npub fn decode(first: i32, second: i32) -> i32 = word(first, second);\nfn main() -> i32 = decode(1, 2);").unwrap();
    fs::write(
        directory.path().join("wire.sg"),
        "pub fn word(first: i32, second: i32) -> i32 = first | (second << 8);",
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .arg(&manifest)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut send = |request: Value| {
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
        let mut reply = String::new();
        output.read_line(&mut reply).unwrap();
        serde_json::from_str::<Value>(&reply).unwrap()
    };
    let test = |version, value| {
        json!({"protocol":1,"op":"test_ir","version":version,"function":"app::main",
        "cases":[{"expect":{"status":"return","value":{"type":"i32","value":value}}}]})
    };
    let change = |function, body| json!({"function":function,"body":body});
    let edit = |version, bodies| json!({"protocol":1,"op":"replace_bodies","version":version,"bodies":bodies});
    let word = change(
        "wire::word",
        "pub fn word(first:i32, second:i32) // keep the checked declaration\n -> i32 { return (first << 8) | second; }",
    );
    let decode = change(
        "app::decode",
        "pub fn decode(first: i32, second: i32) -> i32 { let value = word(first, second); if (value < 500) { return 0; } return value - 500; }",
    );

    assert_eq!(send(test(1, 513))["passed"], true);
    let invalid = send(edit(
        1,
        vec![word.clone(), change("app::decode", "= missing;")],
    ));
    assert_eq!(invalid["status"], "rejected");
    assert_eq!(invalid["version"], 1);
    assert_eq!(send(test(1, 513))["passed"], true);
    let changed_header = change(
        "wire::word",
        "pub fn word(first: u32, second: i32) -> i32 = 4;",
    );
    assert_eq!(
        send(edit(1, vec![changed_header, decode.clone()]))["code"],
        "expected_named_body"
    );
    let appended = change("app::decode", "= 0; fn extra() -> i32 = 7;");
    assert_eq!(
        send(edit(1, vec![word.clone(), appended]))["code"],
        "expected_single_body"
    );
    assert_eq!(send(test(1, 513))["passed"], true);

    let batch = send(edit(1, vec![word.clone(), decode.clone()]));
    assert_eq!(batch["version"], 2, "{batch}");
    assert_eq!(batch["rechecked_functions"], 2);
    assert_eq!(send(test(2, 0))["passed"], true);
    assert_eq!(
        send(edit(2, vec![word.clone(), decode.clone()]))["version"],
        2
    );
    assert_eq!(send(edit(1, vec![word, decode]))["code"], "stale_version");
    let fragment =
        json!({"function":"app::decode","body":"return word(first, second);","form":"statements"});
    let updated = send(edit(2, vec![fragment]));
    assert_eq!(updated["rechecked_functions"], 1, "{updated}");
    assert_eq!(send(test(3, 258))["passed"], true);
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn type_context_resolves_imports_and_respects_scope_and_budget() {
    use serde_json::{Value, json};
    use std::{io::Write, process::Stdio};

    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .args(["session", "../../stdlib/normalize-text.sgproject"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for names in [
        json!([
            "app::Vector<u8>",
            "vector::extend",
            "utf8::Error",
            "string::String"
        ]),
        json!(["app::Error"]),
    ] {
        writeln!(
            input,
            "{}",
            json!({"protocol":1,"op":"context","version":1,"names":names})
        )
        .unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let replies: Vec<Value> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let reply = &replies[0];
    assert_eq!(reply["functions"][0]["name"], "vector::extend");
    assert_eq!(
        reply["types"][0],
        json!({"name":"app::Vector<u8>","copyable":false,"needs_drop":true,"declaration":"struct sealed Vector<u8> view(mut data[..used]) { data: Box<[u8]>, used: usize, capacity: usize, failed: bool }"})
    );
    assert_eq!(
        reply["types"][1]["declaration"],
        "enum Error { End, OffsetOutOfRange, Invalid, Incomplete }"
    );
    assert_eq!(
        reply["types"][2]["declaration"],
        "struct sealed String view(utf8 buffer) { buffer: Vector<u8>, scalars: usize, error: Option<StringError> }"
    );
    assert_eq!(replies[1]["code"], "unknown_function");

    let long_name = "a".repeat(120);
    let fields = (0..20)
        .map(|i| format!("{long_name}{i}: u8"))
        .collect::<Vec<_>>()
        .join(",");
    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(
        input,
        "{}",
        json!({"protocol":1,"op":"open","source":format!("struct Large {{ {fields} }}")})
    )
    .unwrap();
    writeln!(
        input,
        "{}",
        json!({"protocol":1,"op":"context","version":1,"names":vec!["Large";32]})
    )
    .unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    let reply: Value = serde_json::from_str(
        std::str::from_utf8(&output.stdout)
            .unwrap()
            .lines()
            .last()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(reply["code"], "context_too_large", "{reply}");
}

#[test]
fn generic_declaration_edits_refresh_every_instance_atomically() {
    use serde_json::{Value, json};
    use std::{io::Write, process::Stdio};
    let mut child = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let test = |version, function, ty, value: Value| {
        json!({"protocol":1,"op":"test_ir","version":version,
          "optimized":true,"function":function,"cases":[{"args":[],"expect":{"status":"return","value":{"type":ty,"value":value}}}]})
    };
    let edit = |version, function, body| json!({"protocol":1,"op":"replace_body","version":version,"function":function,"body":body});
    for request in [
        json!({"protocol":1,"op":"open","source":"fn pick<T>(x:T,y:T)->T=x; fn main()->i32=pick::<i32>(42,43); fn other()->bool=pick::<bool>(false,true); fn extra()->i32=0;"}),
        json!({"protocol":1,"op":"context","version":1,"names":["pick"],"bodies":true}),
        test(1, "main", "i32", json!(42)),
        edit(1, "pick", "= 1;"),
        test(1, "main", "i32", json!(42)),
        edit(1, "pick", "= y;"),
        test(2, "main", "i32", json!(43)),
        test(2, "other", "bool", json!(true)),
        edit(2, "extra", "= 21;"),
        edit(3, "main", "= extra() * 2;"),
        test(4, "main", "i32", json!(42)),
    ] {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let replies: Vec<Value> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies[1]["functions"][0]["body"], "=x;");
    assert_eq!(replies[3]["status"], "rejected");
    assert_eq!(replies[8]["rechecked_functions"], 1);
    for index in [2, 4, 6, 7, 10] {
        assert_eq!(replies[index]["passed"], true, "{replies:?}");
    }
}
