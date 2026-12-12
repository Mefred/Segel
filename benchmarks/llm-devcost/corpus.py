"""Export small, compiler-verified training and evaluation sets from trusted fixtures."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
SOURCE_FIXTURES = {
    "train": ["examples/alloc-demo.sg", "examples/byte-buffer.sg", "examples/histogram.sg",
              "examples/noncopy.sg", "examples/search.sg", "examples/split-buffer.sg"],
    "evaluation": ["examples/arena-list.sg", "examples/packet-project/project.sgproject"],
}
REPAIRS = {
    "train": [
        ("mutation", "S0104",
         "fn main() -> i32 { let n = 1; n += 2; return n; }",
         "fn main() -> i32 { var n = 1; n += 2; return n; }"),
        ("non_boolean_condition", "S0102",
         "fn main() -> i32 { let ready = 1; if ready { return 1; } return 0; }",
         "fn main() -> i32 { let ready = 1; if ready != 0 { return 1; } return 0; }"),
        ("return_type", "S0102", "fn main() -> i32 { return false; }",
         "fn main() -> i32 { return 0; }"),
    ],
    "evaluation": [
        ("array_length", "S0110", "fn main() -> i32 { let a: [i32; 2] = [9]; return a[0]; }",
         "fn main() -> i32 { let a: [i32; 2] = [9, 0]; return a[0]; }"),
    ],
}

SYSTEM_REPAIRS = [
    ("integer_narrowing", "S0102", 15,
     "fn main() -> i32 { let input = 15u16; let byte: u8 = input; return byte as i32; }",
     "fn main() -> i32 { let input = 15u16; let byte = input as u8; return byte as i32; }"),
    ("mutable_slice_permission", "S0111", 9,
     "fn put(data: &mut [u8]) -> () { data[0] = 9; } "
     "fn main() -> i32 { let bytes: [u8; 2] = [0; 2]; put(&mut bytes); return bytes[0] as i32; }",
     "fn put(data: &mut [u8]) -> () { data[0] = 9; } "
     "fn main() -> i32 { var bytes: [u8; 2] = [0; 2]; put(&mut bytes); return bytes[0] as i32; }"),
    ("overlapping_exclusive_loans", "S0112", 7,
     "fn put(left: &mut [u8], right: &mut [u8]) -> () { left[0] = 3; right[0] = 4; } "
     "fn main() -> i32 { var bytes: [u8; 2] = [0; 2]; put(&mut bytes, &mut bytes); "
     "return (bytes[0] as i32) + (bytes[1] as i32); }",
     "fn put(left: &mut [u8], right: &mut [u8]) -> () { left[0] = 3; right[0] = 4; } "
     "fn main() -> i32 { var bytes: [u8; 2] = [0; 2]; "
     "with core::split_at_mut(&mut bytes, 1) as (left, right) { put(left, right); } "
     "return (bytes[0] as i32) + (bytes[1] as i32); }"),
    ("noncopy_use_after_move", "S0115", 9,
     "struct noncopy Key { value: i32 } fn consume(key: Key) -> i32 = key.value; "
     "fn main() -> i32 { let key = Key { value: 9 }; let _used = consume(key); return key.value; }",
     "struct noncopy Key { value: i32 } fn consume(key: Key) -> i32 = key.value; "
     "fn main() -> i32 { let key = Key { value: 9 }; let saved = key.value; "
     "assert(consume(key) == saved); return saved; }"),
    ("result_payload_construction", "S0102", 3,
     "enum Missing { Invalid } fn checked(x: i32) -> Result<i32, Missing> "
     "{ if (x < 0) return .Err(.Invalid); return x; } "
     "fn main() -> i32 = match (checked(3)) { .Ok(n) => n, .Err(_) => 0, };",
     "enum Missing { Invalid } fn checked(x: i32) -> Result<i32, Missing> "
     "{ if (x < 0) return .Err(.Invalid); return .Ok(x); } "
     "fn main() -> i32 = match (checked(3)) { .Ok(n) => n, .Err(_) => 0, };"),
    ("total_function_contract", "S0109", 5,
     "fn quotient(x: i32, y: i32) -> i32 requires(y > 0 && x / y > 0) = x / y; "
     "fn main() -> i32 = quotient(15, 3);",
     "fn quotient(x: i32, y: i32) -> i32 requires(y > 0 && x >= y) = x / y; "
     "fn main() -> i32 = quotient(15, 3);"),
    ("read_after_release", "S0116", 5,
     "fn main() -> i32 { with core::alloc(4) as buffer "
     "{ buffer[0] = 5; free(buffer); return buffer[0] as i32; } }",
     "fn main() -> i32 { with core::alloc(4) as buffer "
     "{ buffer[0] = 5; let saved = buffer[0]; free(buffer); return saved as i32; } }"),
    ("endian_word_type", "S0131", 66,
     'fn main() -> i32 { let bytes = b"AB"; let id = core::load_be::<bool>(bytes, 0); '
     'return (id & 255) as i32; }',
     'fn main() -> i32 { let bytes = b"AB"; let id = core::load_be::<u16>(bytes, 0); '
     'return (id & 255) as i32; }'),
    ("integer_widening_with_shadowing", "S0102", 59,
     "fn adjust(value: u16) -> i32 { let value: i16 = value; let value = value ^ 15; return value; } "
     "fn main() -> i32 = adjust(52u16);",
     "fn adjust(value: u16) -> i32 { let value: i32 = value; let value = value ^ 15; return value; } "
     "fn main() -> i32 = adjust(52u16);"),
    ("conditional_value_in_unconditional_loop", "S0102", 9,
     "fn main() -> i32 { var n = 0; while true { n += 1; if n == 3 "
     "{ return if n % 2 != 0 { 9 } else { false }; } } }",
     "fn main() -> i32 { var n = 0; while true { n += 1; if n == 3 "
     "{ return if n % 2 != 0 { 9 } else { 4 }; } } }"),
    ("literal_payload_exhaustiveness", "S0122", 6,
     "enum Meter { Reading(i8), Lost } "
     "fn classify(input: Meter) -> i32 = match (input) { .Reading(-128) => 1, .Lost => 3 }; "
     "fn main() -> i32 = classify(.Reading(-128)) + classify(.Reading(7)) + classify(.Lost);",
     "enum Meter { Reading(i8), Lost } "
     "fn classify(input: Meter) -> i32 = match (input) { .Reading(-128) => 1, .Reading(_) => 2, .Lost => 3 }; "
     "fn main() -> i32 = classify(.Reading(-128)) + classify(.Reading(7)) + classify(.Lost);"),
]


def tool(segel, *args, input=None, status=0):
    result = subprocess.run([segel, *args], input=input, text=True, capture_output=True, timeout=30)
    if result.returncode != status:
        raise RuntimeError(f"{args}: expected status {status}, got {result.returncode}\n{result.stderr}")
    return result


def expected(value):
    return {"status": "return", "value": {"type": "i32", "value": value}}


def batch(function, value):
    return {"function": function, "cases": [{"expect": expected(value)}]}


def verify_source(segel, path, staging):
    tool(segel, "check", path)
    reference = int(tool(segel, "eval", path).stdout)
    for optimized in (False, True):
        request = {**batch("main" if path.suffix == ".sg" else "app::main", reference),
                   "optimized": optimized}
        result = json.loads(tool(segel, "test-ir", path, input=json.dumps(request)).stdout)
        assert result["passed"], (path, result)
    for flags in ([], ["--shared-ir"], ["--backend=llvm"]):
        executable = staging / "program"
        tool(segel, "build", *flags, path, "-o", executable)
        native = tool(executable, status=reference & 255)
        assert (native.stdout, native.stderr) == ("", ""), (path, native)
    return reference


def source_sample(segel, relative, staging):
    path = ROOT / relative
    text = path.read_text()
    sources = {path.name: text}
    if path.suffix == ".sgproject":
        for module in json.loads(text)["modules"]:
            name = module["path"]
            sources[name] = (path.parent / name).read_text()
    return {"id": relative, "kind": "program", "entry": path.name, "files": sources,
            "expected": expected(verify_source(segel, path, staging))}


def repair_sample(segel, repair, staging, predicted=None):
    name, code, rejected, corrected = repair
    path = staging / "repair.sg"
    path.write_text(rejected)
    reply = json.loads(tool(segel, "check", "--json", path, status=1).stderr)["diagnostic"]
    assert reply["code"] == code, (name, reply)
    path.write_text(corrected)
    reference = verify_source(segel, path, staging)
    if predicted is not None:
        assert reference == predicted, (name, predicted, reference)
    return {"id": name, "kind": "repair", "rejected": rejected, "diagnostic": reply,
            "corrected": corrected, "expected": expected(reference)}


def graph_sample(segel, staging):
    requests = [
        {"op": "apply", "revision": 0, "edits": [
            {"op": "declare", "interface": {"id": "main", "parameters": [], "result": "i32"}},
            {"op": "replace_body", "function": "main", "body": {
                "op": "let", "binding": {"name": "n", "ty": "i32"},
                "value": {"op": "int", "value": 8},
                "next": {"op": "return", "value": {"op": "hole", "id": "square", "ty": "i32"}},
            }},
        ]},
        {"op": "context", "revision": 1, "function": "main", "hole": "square"},
        {"op": "apply", "revision": 1, "edits": [
            {"op": "fill_source", "function": "main", "hole": "square", "source": "true"},
        ]},
        {"op": "apply", "revision": 1, "edits": [
            {"op": "fill_source", "function": "main", "hole": "square", "source": "n * n"},
        ]},
        {"op": "probe", "revision": 2, "function": "main",
         "cases": [{"arguments": [], "expected": {"kind": "int", "value": ["i32", 64]}}]},
        {"op": "test_ir", "revision": 2, **batch("main", 64)},
        {"op": "test_ir", "revision": 2, **batch("main", 64), "optimized": True},
        {"op": "snapshot", "revision": 2},
    ]
    requests = [{"protocol": 1, **request} for request in requests]
    wire = "".join(json.dumps(request) + "\n" for request in requests)
    replies = [json.loads(line) for line in tool(segel, "construct", input=wire).stdout.splitlines()]
    assert [reply["status"] for reply in replies] == ["ok", "ok", "error", *["ok"] * 5]
    assert replies[1]["result"]["hole"]["expected"] == "i32"
    assert replies[2]["error"]["diagnostic"]["code"] == "S0102" and replies[2]["revision"] == 1
    assert replies[4]["result"]["assertions_passed"] == 1
    assert replies[5]["result"]["passed"] and replies[6]["result"]["passed"]
    snapshot = staging / "graph.json"
    snapshot.write_text(json.dumps(replies[-1]["result"]))
    executable = staging / "program"
    for flags in ([], ["--shared-ir"], ["--backend=llvm"]):
        tool(segel, "build-graph", *flags, snapshot, "-o", executable)
        result = tool(executable, status=64)
        assert (result.stdout, result.stderr) == ("", "")
    return {"id": "typed_square", "kind": "construction", "expected": expected(64),
            "exchange": [{"request": request, "reply": reply} for request, reply in zip(requests, replies)]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=lambda path: Path(path).resolve(strict=True))
    parser.add_argument("--compiler-revision", required=True)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--systems-repairs", action="store_true",
                        help="export the additional systems repair training split")
    args = parser.parse_args()
    manifest = {"compiler_revision": args.compiler_revision,
                "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
                "splits": {}}
    partitions = {}
    with tempfile.TemporaryDirectory(prefix="segel-corpus-") as tmp:
        staging = Path(tmp)
        for split, paths in SOURCE_FIXTURES.items():
            partitions[split] = [source_sample(args.segel, path, staging) for path in paths]
            partitions[split].extend(repair_sample(args.segel, repair, staging) for repair in REPAIRS[split])
        partitions["train"].append(graph_sample(args.segel, staging))
        if args.systems_repairs:
            partitions["train-systems-repairs"] = [
                repair_sample(args.segel, (name, code, rejected, corrected), staging, value)
                for name, code, value, rejected, corrected in SYSTEM_REPAIRS
            ]
    args.out.mkdir(parents=True, exist_ok=True)
    for split, samples in partitions.items():
        wire = "".join(json.dumps(sample, sort_keys=True) + "\n" for sample in samples)
        (args.out / f"{split}.jsonl").write_text(wire)
        manifest["splits"][split] = {"count": len(samples), "sha256": hashlib.sha256(wire.encode()).hexdigest()}
    (args.out / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")


if __name__ == "__main__":
    main()
