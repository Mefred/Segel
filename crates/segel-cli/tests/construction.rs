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
fn shared_ir_batches_follow_published_graph_revisions() {
    let test = |revision, optimized| {
        json!({
            "revision": revision, "op": "test_ir", "function": "decode", "optimized": optimized,
            "cases": [{"args": [5]}]
        })
    };
    let replace = |revision, source| {
        json!({
            "revision": revision, "op": "apply", "edits": [
                {"op":"replace_body", "function":"decode", "body":{
                    "op":"return", "value":{"op":"hole", "id":"body", "ty":"i32"}
                }},
                {"op":"fill_source", "function":"decode", "hole":"body", "source":source}
            ]
        })
    };
    let replies = exchange(vec![
        json!({"revision":0,"op":"apply","edits":[{"op":"declare","interface":{
            "id":"decode","parameters":[{"name":"x","ty":"i32"}],"result":"i32"
        }}]}),
        test(1, false),
        replace(1, "x + 1"),
        test(2, false),
        test(2, true),
        replace(2, "true"),
        test(2, true),
        replace(2, "x + 2"),
        test(2, false),
        test(3, false),
        test(3, true),
        json!({"revision":3,"op":"probe","function":"decode","cases":[{
            "arguments":[{"kind":"int","value":["i32",5]}],
            "expected":{"kind":"int","value":["i32",7]}
        }]}),
        json!({"revision":3,"op":"apply","edits":[
            {"op":"declare","interface":{"id":"caller","parameters":[],"result":"i32"}},
            {"op":"fill_source","function":"caller","hole":"body","source":"decode(5)"}
        ]}),
        json!({"revision":4,"op":"test_ir","function":"caller","cases":[{}]}),
        json!({"revision":4,"op":"test_ir","function":"caller","optimized":true,"cases":[{}]}),
        replace(4, "x * 9"),
        json!({"revision":5,"op":"test_ir","function":"caller","cases":[{}]}),
        json!({"revision":5,"op":"test_ir","function":"caller","optimized":true,"cases":[{}]}),
    ]);
    assert_eq!(replies[1]["error"]["code"], "unresolved_holes");
    let returned = |index: usize| replies[index]["result"]["cases"][0]["result"].clone();
    let value = |n| json!({"status":"return","value":{"type":"i32","value":n}});
    for index in [3, 4, 6] {
        assert_eq!(returned(index), value(6), "{}", replies[index]);
    }
    assert_eq!(replies[5]["error"]["code"], "rejected");
    assert_eq!(replies[8]["error"]["code"], "stale_revision");
    for index in [9, 10] {
        assert_eq!(returned(index), value(7), "{}", replies[index]);
    }
    assert_eq!(replies[11]["result"]["assertions_passed"], 1);
    for index in [13, 14] {
        assert_eq!(returned(index), value(7), "{}", replies[index]);
    }
    for index in [16, 17] {
        assert_eq!(returned(index), value(45), "{}", replies[index]);
    }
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

#[test]
fn parses_local_source_fragments_and_reports_bounded_witnesses() {
    let apply = |revision, edits| json!({"revision":revision,"op":"apply","edits":edits});
    let fragment = |function, source| json!({"op":"fill_source","function":function,"hole":"body","source":source});
    let probe = |revision, fields: Value| {
        let mut request = json!({"revision":revision,"op":"probe","function":"increase"});
        request
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        request
    };
    let replies = exchange(vec![
        apply(
            0,
            vec![
                json!({"op":"declare","interface":{"id":"increase","result":"u8",
                                              "parameters":[{"name":"x","ty":"u8"}]}}),
                json!({"op":"declare","interface":{"id":"minimum","result":"i8","parameters":[]}}),
            ],
        ),
        probe(1, json!({"boundaries":true})),
        apply(1, vec![fragment("increase", "x + 1; x")]),
        apply(
            1,
            vec![fragment("increase", "x + 1"), fragment("minimum", "-128i8")],
        ),
        json!({"revision":2,"op":"probe","function":"minimum","cases":[
            {"arguments":[],"expected":{"kind":"int","value":["i8",128]}}
        ]}),
        probe(
            2,
            json!({"cases":[{"arguments":[{"kind":"int","value":["u8",5]}],
                                 "expected":{"kind":"int","value":["u8",7]}}]}),
        ),
        probe(2, json!({"boundaries":true})),
        probe(
            2,
            json!({"cases":[{"arguments":[{"kind":"int","value":["u8",256]}]}]}),
        ),
    ]);
    assert_eq!(replies[1]["error"]["code"], "unresolved_holes");
    assert_eq!(replies[2]["error"]["code"], "invalid_source_fragment");
    assert_eq!(replies[3]["result"]["open_holes"], 0);
    assert_eq!(replies[4]["result"]["assertions_passed"], 1);
    assert_eq!(replies[5]["result"]["outcome"], "mismatch");
    assert_eq!(
        replies[5]["result"]["witness"]["observed"]["value"]["value"],
        json!(["u8", 6])
    );
    assert_eq!(replies[6]["result"]["outcome"], "trap");
    assert_eq!(
        replies[6]["result"]["witness"]["arguments"][0]["value"],
        json!(["u8", 255])
    );
    assert_eq!(
        replies[6]["result"]["witness"]["observed"]["trap"],
        "arithmetic_overflow"
    );
    assert_eq!(replies[7]["error"]["code"], "invalid_probe_value");
}

#[test]
fn checks_fold_scope_and_snapshots_its_bound() {
    let replies = exchange(vec![
        json!({"revision":0,"op":"apply","edits":[
            {"op":"declare","interface":{"id":"fold","parameters":[],"result":"u32"}},
            {"op":"replace_body","function":"fold","body":{
                "op":"fold_range","accumulator":{"name":"sum","ty":"u32"},
                "initial":{"op":"int","value":3},
                "index":{"name":"index","ty":"u32"},
                "end":{"op":"value","name":"sum"},
                "updates":[{"op":"hole","id":"step","ty":"u32"}],
                "next":{"op":"return","value":{"op":"hole","id":"output","ty":"u32"}}
            }}
        ]}),
        json!({"revision":1,"op":"context","function":"fold","hole":"step"}),
        json!({"revision":1,"op":"context","function":"fold","hole":"output"}),
        json!({"revision":1,"op":"apply","edits":[
            {"op":"fill_source","function":"fold","hole":"step","source":"sum + index + 1"},
            {"op":"fill_source","function":"fold","hole":"output","source":"sum"}
        ]}),
        json!({"revision":2,"op":"probe","function":"fold","cases":[
            {"arguments":[],"expected":{"kind":"int","value":["u32",9]}}
        ]}),
    ]);
    assert_eq!(replies[0]["result"]["open_holes"], 2);
    assert_eq!(
        replies[1]["result"]["hole"]["values"],
        json!([
            {"name":"index","ty":"u32"}, {"name":"sum","ty":"u32"}
        ])
    );
    assert_eq!(
        replies[2]["result"]["hole"]["values"],
        json!([{"name":"sum","ty":"u32"}])
    );
    assert_eq!(replies[3]["result"]["open_holes"], 0);
    assert_eq!(replies[4]["result"]["assertions_passed"], 1);
}

#[test]
fn pages_only_callables_with_the_requested_result_type() {
    let mut edits = vec![json!({"op":"declare","interface":{
        "id":"main","parameters":[],"result":"i32"
    }})];
    for index in 0..35 {
        edits.push(json!({"op":"declare","interface":{
            "id":format!("candidate_{index:02}"),"parameters":[],"result":"i32"
        }}));
        edits.push(json!({"op":"declare","interface":{
            "id":format!("ignored_{index:02}"),"parameters":[],"result":"bool"
        }}));
    }
    let replies = exchange(vec![
        json!({"revision":0,"op":"apply","edits":edits}),
        json!({"revision":1,"op":"context","function":"main","hole":"body"}),
        json!({"revision":1,"op":"context","function":"main","hole":"body","after":"candidate_31"}),
    ]);
    let ids = |index: usize| -> Vec<&str> {
        replies[index]["result"]["calls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|call| call["id"].as_str().unwrap())
            .collect()
    };
    let first = ids(1);
    assert_eq!(first.len(), 32);
    assert_eq!(first[0], "candidate_00");
    assert_eq!(replies[1]["result"]["after"], "candidate_31");
    assert_eq!(
        ids(2),
        ["candidate_32", "candidate_33", "candidate_34", "main"]
    );
    assert_eq!(replies[2]["result"]["after"], Value::Null);
}

#[test]
fn scalar_fragments_use_the_same_binary_intrinsics_as_source() {
    let replies = exchange(vec![
        json!({"revision":0,"op":"apply","edits":[
            {"op":"declare","interface":{"id":"rewrite","result":"u16",
                                          "parameters":[{"name":"word","ty":"u16"}]}},
            {"op":"fill_source","function":"rewrite","hole":"body",
             "source":"core::insert_bits(core::rotate_right(word, 4), 7, 4, 3)"}
        ]}),
        json!({"revision":1,"op":"probe","function":"rewrite","cases":[
            {"arguments":[{"kind":"int","value":["u16",0x8123]}],
             "expected":{"kind":"int","value":["u16",0x3872]}}
        ]}),
    ]);
    assert_eq!(replies[0]["result"]["open_holes"], 0);
    assert_eq!(replies[1]["result"]["assertions_passed"], 1);
}

#[test]
fn typed_struct_holes_are_inspectable_and_keep_nominal_identity() {
    let pair = json!({"struct":0});
    let replies = exchange(vec![
        json!({"revision":0,"op":"apply","edits":[
            {"op":"declare_struct","struct":{"id":"Pair","fields":[{"name":"first","ty":"u8"},{"name":"second","ty":"u32"}]}},
            {"op":"declare","interface":{"id":"pair","result":pair,"parameters":[]}}
        ]}),
        json!({"revision":1,"op":"context","function":"pair","hole":"body"}),
        json!({"revision":1,"op":"inspect_struct","struct":0}),
        json!({"revision":1,"op":"apply","edits":[
            {"op":"declare_struct","struct":{"id":"Other","fields":[{"name":"first","ty":"u8"},{"name":"second","ty":"u32"}]}},
            {"op":"fill_source","function":"pair","hole":"body","source":"Other {first: 1, second: 9}"}
        ]}),
        json!({"revision":1,"op":"apply","edits":[
            {"op":"fill_source","function":"pair","hole":"body","source":"Pair {second: 17, first: 1}"}
        ]}),
        json!({"revision":2,"op":"probe","function":"pair","cases":[{"arguments":[],"expected":
            {"kind":"struct","value":{"ty":0,"fields":[{"kind":"int","value":["u8",1]},{"kind":"int","value":["u32",17]}]}}
        }]}),
        json!({"revision":2,"op":"snapshot"}),
    ]);
    assert_eq!(replies[1]["result"]["expected_struct"]["name"], "Pair");
    assert_eq!(replies[2]["result"]["fields"][1]["offset"], 4);
    assert_eq!(replies[3]["error"]["diagnostic"]["code"], "S0102");
    assert_eq!(replies[5]["result"]["assertions_passed"], 1);
    assert_eq!(replies[6]["result"]["structs"].as_array().unwrap().len(), 1);
    let reopened = exchange(vec![
        json!({"revision":0,"op":"open","snapshot":replies[6]["result"]}),
        json!({"revision":1,"op":"snapshot"}),
    ]);
    assert_eq!(reopened[1]["result"], replies[6]["result"]);
}

#[test]
fn legacy_struct_spellings_load_and_export_canonical_names() {
    let replies = exchange(vec![
        json!({"revision":0,"op":"open","snapshot":{
            "format":1,
            "records":[{"id":"Byte","fields":[{"name":"value","ty":"u8"}]}],
            "functions":[{
                "interface":{"id":"byte","result":{"record":0},"parameters":[]},
                "body":{"op":"return","value":{"op":"record","record":"Byte",
                        "fields":[{"name":"value","value":{"op":"int","value":7}}]}}
            }]
        }}),
        json!({"revision":1,"op":"inspect_record","record":0}),
        json!({"revision":1,"op":"apply","edits":[
            {"op":"declare_record","record":{"id":"Empty","fields":[]}}
        ]}),
        json!({"revision":2,"op":"probe","function":"byte","cases":[{
            "arguments":[],"expected":{"kind":"record","value":{
                "ty":0,"fields":[{"kind":"int","value":["u8",7]}]
            }}
        }]}),
        json!({"revision":2,"op":"snapshot"}),
    ]);
    assert_eq!(replies[1]["result"]["name"], "Byte");
    assert_eq!(replies[3]["result"]["assertions_passed"], 1);
    let exported = &replies[4]["result"];
    assert!(exported.get("records").is_none());
    assert_eq!(exported["structs"][1]["id"], "Empty");
    let function = &exported["functions"][0];
    assert_eq!(function["interface"]["result"], json!({"struct":0}));
    assert_eq!(function["body"]["value"]["op"], "struct");
    assert_eq!(function["body"]["value"]["struct"], "Byte");
}

#[test]
fn byte_buffers_are_visible_in_hole_context_and_loads_fill_from_source() {
    let replies = exchange(vec![
        json!({"revision":0,"op":"apply","edits":[
            {"op":"declare","interface":{"id":"main","result":"i32","parameters":[]}},
            {"op":"replace_body","function":"main","body":{
                "op":"byte_buffer","name":"bytes","length":5,
                "next":{"op":"store_word","array":"bytes","word":"u16","order":"big",
                        "index":{"op":"int","value":1},"value":{"op":"int","value":0x2a00},
                        "next":{"op":"return","value":{"op":"hole","id":"read","ty":"i32"}}}
            }}
        ]}),
        json!({"revision":1,"op":"context","function":"main","hole":"read"}),
        json!({"revision":1,"op":"apply","edits":[
            {"op":"fill_source","function":"main","hole":"read","source":"core::load_le(bytes, 1)"}
        ]}),
        json!({"revision":2,"op":"probe","function":"main","cases":[
            {"arguments":[],"expected":{"kind":"int","value":["i32",42]}}
        ]}),
    ]);
    assert_eq!(replies[0]["result"]["open_holes"], 1);
    assert_eq!(
        replies[1]["result"]["hole"]["buffers"],
        json!([{"name":"bytes","length":5}])
    );
    assert_eq!(replies[2]["result"]["ready_to_build"], true);
    assert_eq!(replies[3]["result"]["assertions_passed"], 1);
}

#[test]
fn initialized_byte_buffers_share_source_length_checks_and_preserve_snapshots() {
    let replace = |revision, initial| {
        json!({"revision":revision,"op":"apply","edits":[
            {"op":"replace_body","function":"main","body":{"op":"byte_buffer",
                "name":"bytes","length":2,"initial":initial,"next":{"op":"return","value":{
                    "op":"cast","ty":"i32","value":{"op":"load_word","array":"bytes","index":{"op":"int","value":0},
                        "word":"u16","order":"little"}
                }}}}
        ]})
    };
    let replies = exchange(vec![
        json!({"revision":0,"op":"apply","edits":[
            {"op":"declare","interface":{"id":"main","result":"i32","parameters":[]}}
        ]}),
        replace(1, vec![42]),
        replace(1, vec![42, 0]),
        json!({"revision":2,"op":"probe","function":"main","cases":[
            {"arguments":[],"expected":{"kind":"int","value":["i32",42]}}
        ]}),
        json!({"revision":2,"op":"snapshot"}),
    ]);
    assert_eq!(replies[1]["error"]["diagnostic"]["code"], "S0110");
    assert_eq!(replies[2]["result"]["ready_to_build"], true);
    assert_eq!(replies[3]["result"]["assertions_passed"], 1);
    assert_eq!(
        replies[4]["result"]["functions"][0]["body"]["initial"],
        json!([42, 0])
    );
}

#[test]
fn explicit_cast_modes_survive_conversion_from_source_fragments() {
    let fill = |source| {
        json!({"revision":1,"op":"apply","edits":[
            {"op":"fill_source","function":"main","hole":"body","source":source}
        ]})
    };
    let replies = exchange(vec![
        json!({"revision":0,"op":"apply","edits":[
            {"op":"declare","interface":{"id":"main","result":"i32","parameters":[]}}
        ]}),
        fill("core::bit_cast::<i32>(1u8)"),
        fill("core::bit_cast::<i32>(core::trunc_cast::<u32>(0xffffffff_0000002au64))"),
        json!({"revision":2,"op":"probe","function":"main","cases":[
            {"arguments":[],"expected":{"kind":"int","value":["i32",42]}}
        ]}),
        json!({"revision":2,"op":"snapshot"}),
    ]);
    assert_eq!(replies[1]["error"]["diagnostic"]["code"], "S0132");
    assert_eq!(replies[2]["result"]["ready_to_build"], true);
    assert_eq!(replies[3]["result"]["assertions_passed"], 1);
    let snapshot = &replies[4]["result"];
    let value = &snapshot["functions"][0]["body"]["value"]["value"];
    assert_eq!(value["mode"], "bit_preserve");
    assert_eq!(value["value"]["mode"], "truncate");
    let reopened = exchange(vec![
        json!({"revision":0,"op":"open","snapshot":snapshot}),
        json!({"revision":1,"op":"snapshot"}),
    ]);
    assert_eq!(reopened[1]["result"], *snapshot);
}

#[test]
fn float_probes_preserve_bits_and_accept_contextual_literals() {
    let test = |optimized| {
        json!({
            "revision":1,"op":"test_ir","function":"scale","optimized":optimized,
            "cases":[{"args":[0x80000000u32],"expect":{
                "status":"return","value":{"type":"f64","value":0x8000000000000000u64}
            }}]
        })
    };
    let replies = exchange(vec![
        json!({"revision":0,"op":"apply","edits":[
            {"op":"declare","interface":{"id":"scale","parameters":[{"name":"x","ty":"f32"}],"result":"f64"}},
            {"op":"fill_source","function":"scale","hole":"body","source":"(x * 0.5) as f64"}
        ]}),
        json!({"revision":1,"op":"probe","function":"scale","boundaries":true,"cases":[{
            "arguments":[{"kind":"f32","value":0xff812345u32}],
            "expected":{"kind":"f64","value":0x7ff8000000000000u64}
        }]}),
        test(false),
        test(true),
    ]);
    assert_eq!(replies[1]["result"]["assertions_passed"], 1, "{replies:?}");
    assert_eq!(replies[1]["result"]["generated"], 5);
    for reply in &replies[2..] {
        assert_eq!(reply["result"]["passed"], true, "{reply}");
    }
}
