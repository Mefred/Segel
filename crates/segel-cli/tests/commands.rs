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
}
