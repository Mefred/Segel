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
