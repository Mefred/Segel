"""Measure deterministic construction, scoped edits, and actual tokenizer costs."""

import argparse
from contextlib import ExitStack
import hashlib
import json
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile
import time

from representation import binary, integer, name, node, parse, returns
from run import DECODE, FRAME, SATURATE, Session, cpu_name, function, interface, pilot, wired


def checked(client, op, **fields):
    reply = client.send(op, **fields)
    assert reply["status"] == "ok", reply
    return reply["result"]


def int_value(ty, value):
    return {"kind": "int", "value": [ty, value]}


def native_demo(segel):
    with tempfile.TemporaryDirectory(prefix="segel-construction-demo-") as directory:
        directory = Path(directory)
        snapshot_path = directory / "snapshot.json"
        output = directory / "program"
        source_path = directory / "control.sg"
        with Session([segel, "construct"]) as client:
            opened = checked(client, "apply", edits=[
                node("declare", interface=interface("main")),
                node("declare", interface=interface("field", [("word", "u32")], "u32")),
                node("fill_source", function="main", hole="body",
                     source="field(0xAB000000u32) as i32"),
            ])
            assert opened["open_holes"] == 1 and not opened["ready_to_build"]
            scope = checked(client, "context", function="field", hole="body")
            assert scope["hole"]["values"] == [{"name": "word", "ty": "u32"}]
            assert checked(client, "relationships", function="field")["affected"] == ["main"]
            snapshot_path.write_text(wired(checked(client, "snapshot")))
            blocked = subprocess.run([segel, "build-graph", snapshot_path, "-o", output],
                                     capture_output=True, timeout=15)
            assert blocked.returncode != 0 and b"unresolved_holes" in blocked.stderr and not output.exists()

            checked(client, "apply", edits=[node("replace_body", function="field", body=returns(
                node("extract_bits", value=node("hole", id="input", ty="u32"), offset=24, width=8)))])
            refused = client.send("apply", edits=[node("fill_source", function="field", hole="input", source="false")])
            assert refused["error"]["code"] == "rejected", refused
            checked(client, "apply", edits=[node("fill_source", function="field", hole="input", source="word")])
            probe = checked(client, "probe", function="field", boundaries=True,
                            cases=[dict(arguments=[int_value("u32", 0xAB000000)], expected=int_value("u32", 171))])
            assert probe["outcome"] == "completed" and probe["assertions_passed"] == 1
            snapshot = checked(client, "snapshot")
            snapshot_path.write_text(wired(snapshot))
            transcript = list(client.log)

        source_path.write_text("fn field(word: u32) -> u32 = (word >> 24) & 255;\n"
                               "pub fn main() -> i32 = field(0xAB000000u32) as i32;\n")
        builds = []
        for mode in ("speed", "no-opt"):
            for command, path in (("build", source_path), ("build-graph", snapshot_path)):
                build = pilot.invoke([segel, command, *(["--no-opt"] if mode == "no-opt" else []),
                                      path, "-o", output], timeout=15)
                run = pilot.invoke([output], timeout=5)
                assert build["status"] == 0 and run["status"] == 171 and not run["output"], (build, run)
                builds.append(dict(command=command, optimization=mode, build=build, execution=run,
                                   executable_bytes=output.stat().st_size,
                                   sha256=hashlib.sha256(output.read_bytes()).hexdigest()))
    return dict(transcript=transcript, builds=builds)


def sample(call):
    start = time.monotonic_ns()
    result = call()
    return result, time.monotonic_ns() - start


def profile(segel, size, samples, before):
    params = [("word", "u32")]
    target_source = "fn target(word: u32) -> u32 = word + 1;"
    padding = [f"helper_{index:04}" for index in range(size - 1)]
    source = target_source + "\n" + "\n".join(f"fn {id}() -> bool = false;" for id in padding)
    snapshot = {"format": 1, "functions": [
        function(interface("target", params, "u32"),
                 returns(binary("add", name("word"), integer(1)))),
        *(function(interface(id, result="bool"), returns(node("bool", value=False))) for id in padding)
    ]}
    at = target_source.index("1")
    with ExitStack() as sessions:
        graph = sessions.enter_context(Session([segel, "construct"]))
        text = sessions.enter_context(SourceSession(segel))
        graph_open = checked(graph, "open", snapshot=snapshot)
        assert graph_open["functions"] == size
        text.request("open", source=source)
        open_pair = {"graph": graph.log[-1]["wall_ns"], "source": text.log[-1]["wall_ns"]}
        edits = {"graph": [], "source": []}
        checks = {"graph": [], "source": []}
        for index in range(samples):
            old, new = (1, 2) if index % 2 == 0 else (2, 1)
            def graph_edit():
                checked(graph, "apply", edits=[node("replace_body", function="target", body=returns(
                    binary("add", name("word"), integer(new))))])
                edits["graph"].append(metrics(graph.log[-1]))
                checked(graph, "validate")
                checks["graph"].append(metrics(graph.log[-1]))
            def text_edit():
                text.request("edit", edits=[dict(start=at, end=at + 1, expected=str(old), replacement=str(new))])
                edits["source"].append(text.log[-1])
                text.request("check")
                checks["source"].append(text.log[-1])
            for action in ((graph_edit, text_edit) if index % 2 == 0 else (text_edit, graph_edit)):
                action()

        checked(graph, "apply", edits=[node("replace_body", function="target", body=returns(
            binary("add", name("word"), node("hole", id="rhs", ty="u32"))))])
        query, query_ns = sample(lambda: checked(graph, "context", function="target", hole="rhs"))
        assert query["hole"]["expected"] == "u32"
        context = {"graph_wire": wired(graph.log[-1]["reply"]),
                   "graph_view": wired({k: query[k] for k in ("hole", "effects", "heap_allocation")}),
                   "source_whole": source,
                   "source_narrow": target_source}
        queries = {"current": [], "baseline": []}
        clients = [(graph, "current")]
        if before:
            old = sessions.enter_context(Session([before, "construct"]))
            checked(old, "open", snapshot=checked(graph, "snapshot"))
            clients.append((old, "baseline"))
        for index in range(samples):
            for client, lane in clients if index % 2 == 0 else reversed(clients):
                assert checked(client, "context", function="target", hole="rhs") == query
                queries[lane].append(metrics(client.log[-1]))
        return dict(size=size, open_pair_ns=open_pair, edit=edits, hot_check=checks,
                    context_ns=query_ns, context=queries,
                    context_bytes={k: len(v) for k, v in context.items()}), context


def metrics(log):
    return {k: log[k] for k in ("wall_ns", "request_bytes", "reply_bytes")}


class SourceSession(Session):
    def __init__(self, segel):
        super().__init__([segel, "session"])

    def request(self, op, **fields):
        request = wired(dict(protocol=1, version=self.revision, op=op, **fields))
        start = time.monotonic_ns()
        self.process.stdin.write(request + "\n")
        self.process.stdin.flush()
        wire = self.process.stdout.readline()
        self.log.append(dict(wall_ns=time.monotonic_ns() - start,
                             request_bytes=len(request) + 1, reply_bytes=len(wire)))
        reply = json.loads(wire)
        assert reply["status"] == "ok" and reply["valid"], reply
        self.revision = reply["version"]
        return reply


def token_counts(records, qwen_path, encodings):
    from unittest.mock import patch

    from tiktoken import Encoding
    from tiktoken.load import load_tiktoken_bpe
    from tiktoken_ext import openai_public
    from tokenizers import Tokenizer

    # Use the official encoder definitions with fingerprinted local vocab files.
    encoders = {}
    for label in ("o200k_base", "cl100k_base"):
        def local_bpe(_filename, expected_hash, file=encodings / f"{label}.tiktoken"):
            return load_tiktoken_bpe(str(file), expected_hash)
        with patch.object(openai_public, "load_tiktoken_bpe", local_bpe):
            encoder = Encoding(**getattr(openai_public, label)())
        encoders[label] = lambda text, encoder=encoder: len(encoder.encode_ordinary(text))
    qwen = Tokenizer.from_file(str(qwen_path))
    encoders["qwen3_4b"] = lambda text: len(qwen.encode(text, add_special_tokens=False).ids)
    return {key: {**{label: count(text) for label, count in encoders.items()}, "bytes": len(text.encode())}
            for key, text in records.items()}


def describe(rows):
    return {lane: {
        "median_us": statistics.median(row["wall_ns"] for row in data) / 1000,
        "request_bytes": data[0]["request_bytes"], "reply_bytes": data[0]["reply_bytes"],
    } for lane, data in rows.items()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", type=lambda p: Path(p).resolve(), required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--qwen-tokenizer", type=Path, required=True)
    parser.add_argument("--vocab-directory", type=Path, required=True)
    parser.add_argument("--samples", type=int, default=31)
    parser.add_argument("--query-baseline", type=lambda p: Path(p).resolve())
    args = parser.parse_args()
    records = {}
    for task, prefix in [("frame", FRAME), ("saturate", SATURATE)]:
        body = parse(prefix)
        records[f"{task}/prefix_body"] = prefix
        records[f"{task}/structured_body"] = wired(body)
        records[f"{task}/graph_snapshot"] = wired({"format": 1, "functions": [function(DECODE, body)]})
        records[f"{task}/source_function"] = (pilot.control("segel") if task == "frame"
                                             else "fn decode(word: u32, length: u32) -> u32 {\n"
                                                  "if (length > 1000) return 1000;\n"
                                                  "if (word > 1000 - length) return 1000;\n"
                                                  "return word + length;\n}\n")
    report = {"system": platform.platform(), "cpu": cpu_name(), "samples": args.samples,
              "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
              "tokenizer_sha256": hashlib.sha256(args.qwen_tokenizer.read_bytes()).hexdigest(),
              "profiles": [], "demo": native_demo(args.segel)}
    if args.query_baseline:
        report["query_baseline_sha256"] = hashlib.sha256(args.query_baseline.read_bytes()).hexdigest()
    for size in (1, 100, 1000, 8000):
        row, context = profile(args.segel, size, args.samples, args.query_baseline)
        report["profiles"].append(row)
        records.update({f"{size}/{label}": text for label, text in context.items()})
        print(size, "edit", describe(row["edit"]), "hot check", describe(row["hot_check"]), flush=True)
    report["tokens"] = token_counts(records, args.qwen_tokenizer, args.vocab_directory)
    pilot.write_json(args.output, report)


if __name__ == "__main__":
    main()
