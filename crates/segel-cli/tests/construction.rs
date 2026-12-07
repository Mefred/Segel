use std::{
    io::Write,
    process::{Command, Stdio},
};

use serde_json::{Value, json};

fn exchange(requests: Vec<Value>) -> Vec<Value> {
    let mut process = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("construct")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = process.stdin.take().unwrap();
    for mut request in requests {
        request["protocol"] = json!(1);
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = process.wait_with_output().unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn publishes_sketches_and_rejects_bad_transactions_atomically() {
    let apply = |revision, edits| json!({"revision":revision,"op":"apply","edits":edits});
    let snapshot = |revision| json!({"revision":revision,"op":"snapshot"});
    let fill =
        |function, hole, value| json!({"op":"fill","function":function,"hole":hole,"value":value});
    let declare = |id| json!({"op":"declare","interface":{"id":id,"result":"i32","parameters":[]}});
    let constant = |value| json!({"op":"int","value":value});
    let call = json!({"op":"call","function":"decode","arguments":[]});
    let replace = |value| json!({"op":"replace_body","function":"decode","body":{"op":"return","value":value}});
    let replies = exchange(vec![
        apply(
            0,
            vec![
                declare("main"),
                declare("decode"),
                fill("main", "body", call),
            ],
        ),
        snapshot(1),
        json!({"revision":1,"op":"relationships","function":"decode"}),
        apply(
            1,
            vec![
                fill("decode", "body", constant(42)),
                declare("untouched"),
                fill("untouched", "body", json!({"op":"bool","value":true})),
            ],
        ),
        snapshot(1),
        apply(
            1,
            vec![replace(
                json!({"op":"binary","operator":"add","left":constant(1),
                                    "right":{"op":"hole","id":"rhs","ty":"i32"}}),
            )],
        ),
        json!({"revision":2,"op":"context","function":"decode","hole":"rhs"}),
        apply(1, vec![fill("decode", "rhs", constant(41))]),
        apply(2, vec![fill("decode", "rhs", constant(41))]),
        snapshot(3),
    ]);
    assert_eq!(replies[0]["result"]["open_holes"], 1);
    assert_eq!(replies[2]["result"]["affected"], json!(["main"]));
    assert_eq!(replies[3]["error"]["diagnostic"]["code"], "S0102");
    assert_eq!(replies[1], replies[4]);
    assert_eq!(replies[5]["result"]["open_holes"], 1);
    assert_eq!(replies[6]["result"]["hole"]["expected"], "i32");
    assert_eq!(replies[7]["error"]["code"], "stale_revision");
    assert_eq!(replies[8]["result"]["ready_to_build"], true);
    let state = &replies[9]["result"];
    let reopened = exchange(vec![
        json!({"revision":0,"op":"open","snapshot":state}),
        json!({"revision":1,"op":"snapshot"}),
    ]);
    assert_eq!(reopened[1]["result"], *state);
}

#[test]
fn filling_a_hole_preserves_its_contextual_type() {
    let replies = exchange(vec![
        json!({"revision":0,"op":"apply","edits":[
            {"op":"declare","interface":{"id":"guard","parameters":[],"result":"bool"}},
            {"op":"replace_body","function":"guard","body":{"op":"return","value":
                {"op":"binary","operator":"eq","left":{"op":"hole","id":"test","ty":"i32"},
                 "right":{"op":"hole","id":"compare","ty":"i32"}}}}
        ]}),
        json!({"revision":1,"op":"apply","edits":[
            {"op":"fill","function":"guard","hole":"test","value":{"op":"bool","value":true}},
            {"op":"fill","function":"guard","hole":"compare","value":{"op":"bool","value":true}}
        ]}),
        json!({"revision":1,"op":"validate"}),
    ]);
    assert_eq!(replies[0]["result"]["open_holes"], 2);
    assert_eq!(replies[1]["error"]["code"], "rejected");
    assert_eq!(replies[2]["result"]["open_holes"], 2);
}
