"""Screen complete decoder applications with matched reusable stream helpers."""

import argparse
from contextlib import ExitStack
import fcntl
import json
from pathlib import Path
import random
import socket
import subprocess
import tempfile
import time
from unittest.mock import patch

import project_authoring as authoring

agent = authoring.frozen
STREAM = Path(__file__).resolve().parents[2] / "stdlib/stream.sg"
RUST_STREAM = """use std::io::{self, Read};
pub fn read_up_to(input: &mut impl Read, bytes: &mut [u8]) -> io::Result<usize> {
    let mut used = 0;
    while used < bytes.len() {
        match input.read(&mut bytes[used..]) {
            Ok(0) => break,
            Ok(count) => used += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(used)
}
"""
SEGEL_DRIVER = """use app::decode;
use stream::read_up_to;
use stream::write_all;
fn main(input: &mut host::Reader, output: &mut host::Writer) -> i32 effects(io) {
    while (true) {
        var record = [0u8; 2];
        match (read_up_to(input, &mut record)) {
            .Ok(count) => {
                if (count == 0) return 0;
                if (count < 2) return 1;
            },
            .Err(_) => { return 2; },
        }
        let value = decode(record[0] as i32, record[1] as i32);
        var encoded = [0u8; 4];
        core::store_le(encoded, 0, value);
        match (write_all(output, &encoded)) {
            .Ok(_) => {},
            .Err(_) => { return 4; },
        }
    }
    return 0;
}
"""
RUST_DRIVER = """mod app;
mod wire;
mod stream;
use std::io::{self, Write};
fn main() {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut record = [0u8; 2];
        match stream::read_up_to(&mut input, &mut record) {
            Ok(0) => break,
            Ok(2) => {},
            Ok(_) => std::process::exit(1),
            Err(_) => std::process::exit(2),
        }
        let value = app::decode(i32::from(record[0]), i32::from(record[1]));
        if output.write_all(&value.to_le_bytes()).is_err() { std::process::exit(4); }
    }
    if output.flush().is_err() { std::process::exit(4); }
}
"""
ORIGINAL_BUILD = agent.build


def build(args, lane, work, sources, root, **options):
    if lane == "rust-tools":
        return ORIGINAL_BUILD(args, lane, work, {**sources, "stream": RUST_STREAM}, root, **options)
    with patch.object(agent.project, "FILES", (*agent.project.FILES, "stream")):
        return ORIGINAL_BUILD(args, lane, work, {**sources, "stream": STREAM.read_text()}, root, **options)


class AppTools(agent.Tools):
    def __init__(self, *args):
        super().__init__(*args)
        self.executable = self.directory / "visible" / "program"
        self.schemas = [self.schemas[0], agent.tool(
            "edit", "Submit the complete application files. Checks, builds and runs visible cases.",
            revision=agent.REV, root=agent.TEXT, wire=agent.TEXT, app=agent.TEXT)]

    def call(self, name, arguments, log):
        if name not in ("context", "edit"):
            raise ValueError("the hosted profile accepts context and edit")
        reply = super().call(name, arguments, log)
        if name == "edit" and reply.get("accepted"):
            # Visible tests run the same executable that the independent oracle will receive.
            self.built_revision = None
            tested = super().call("test", {"revision": self.revision}, log.setdefault("validation", {}))
            if tested["passed"]:
                self.built_revision = self.revision
            return {**reply, **tested, "built": self.built_revision == self.revision}
        return reply


def controls(args, rows):
    _, _, _, wire, app = agent.project.FORMATS[args.task]
    report = {}
    for lane, root in (("rust-tools", RUST_DRIVER), ("segel-mcp", SEGEL_DRIVER)):
        with tempfile.TemporaryDirectory(prefix="segel-hosted-control-") as directory, ExitStack() as stack:
            tools = AppTools(args, lane, Path(directory), rows[:16], stack)
            code = agent.project.source(lane, {"wire": wire, "app": app})
            transport = Path(directory) / "transport"
            with agent.transport(transport, tools):
                with socket.socket(socket.AF_UNIX) as client:
                    client.connect(str(transport / "tool.sock"))
                    request = {"id": 1, "method": "tools/call", "params": {"name": "edit", "arguments": {
                        "revision": 1, "root": root, **code}}}
                    client.sendall((json.dumps(request) + "\n").encode())
                    with client.makefile("rb") as response:
                        result = json.loads(response.readline())["result"]
                    accepted = json.loads(result["content"][0]["text"])
                    assert accepted.get("built"), accepted
            assert tools.built_revision == tools.revision
            holdouts = [agent.oracle(tools.executable, rows[16:]), agent.oracle(tools.executable, []),
                        agent.oracle(tools.executable, rows[16:18], truncated=True)]
            assert all(case["passed"] for case in holdouts), holdouts
            report[lane] = {"tools": tools.log, "native": holdouts}
    return report


def replay(args, trace):
    """Validate exact tool-accepted submissions from a captured agent trace."""
    if authoring.sha256(args.segel) not in trace["metadata"]["digests"].values():
        raise ValueError("replay requires the compiler from the trace")
    results = []
    for row in trace["results"]:
        accepted = None
        for event in row["generation"]["events"]:
            if event["type"] == "tool_use" and event["part"]["tool"] == "decoder_edit":
                state = event["part"]["state"]
                if state["status"] == "completed":
                    reply = json.loads(state["output"])
                    if reply.get("accepted"):
                        accepted = state["input"] if reply.get("built") else None
        result = {"lane": row["lane"], "task": row["task"], "original_solved": row["solved"]}
        if accepted is not None:
            sources = {key: accepted[key] for key in agent.KEYS}
            with tempfile.TemporaryDirectory(prefix="segel-hosted-replay-") as directory:
                work = Path(directory)
                result["build"] = build(args, row["lane"], work, sources, accepted["root"])
                if result["build"]["status"] == 0:
                    rows = row["cases"]
                    result["holdouts"] = [agent.oracle(work / "program", rows[16:]),
                                          agent.oracle(work / "program", []),
                                          agent.oracle(work / "program", rows[16:18], truncated=True)]
        result["solved"] = bool(result.get("holdouts")) and all(run["passed"] for run in result["holdouts"])
        results.append(result)
    return results


def prompt(lane, task, numeric_reference):
    instructions = (
        "Rust edition 2024. In root.rs, declare mod stream to use "
        "stream::read_up_to(&mut reader, &mut bytes) -> std::io::Result<usize>. "
        "Use std::io::Write::write_all and i32::to_le_bytes. "
        "Use mod app or mod wire if they contain code."
        if lane == "rust-tools" else
        "Segel entry signature: fn main(input: &mut host::Reader, output: &mut host::Writer) -> i32 effects(io). "
        "Import use stream::read_up_to; and use stream::write_all;. "
        "read_up_to(input, &mut bytes) returns Result<usize, host::IoError>. "
        "write_all(output, &bytes) returns Result<(), host::IoError>. "
        "Use var for mutable arrays, e.g. var bytes = [0u8; 4];. "
        "With val: i32, core::store_le(bytes, 0, val); writes its four little-endian bytes. "
        "Use match (call) { .Ok(n) => { ... }, .Err(_) => { ... }, }. Return explicitly. "
        "To call another module, import its pub function, then call by short name."
    )
    if numeric_reference:
        instructions += (
            " Use i16::from_le_bytes(record) to decode signed 16-bit bytes and i32::abs for a signed magnitude."
            if lane == "rust-tools" else
            " Use let word: i16 = core::load_le(record, 0); for signed 16-bit bytes. "
            "core::abs(value) computes the checked magnitude of a signed integer."
        )
    return (
        "Implement a complete binary utility. Read two-byte records from stdin and write each decoded value "
        "as a signed little-endian i32 to stdout. Exit 0 at clean EOF and 1 at a truncated record. "
        "Keep output for all complete records before truncation. "
        f"Record format: {agent.project.FORMATS[task][0]} "
        "The provided read_up_to fills the given buffer or returns how many bytes it read before EOF. "
        f"{instructions} The project starts at revision 1 with empty root, wire and app files. "
        "Submit complete files with edit. Modules wire and app can be empty if unused. "
        "The tool checks the change and runs visible cases. Repair failures using its latest revision."
    )


def trial(args, lane, task, rows):
    actual_prompt = prompt(lane, task, args.numeric_reference)

    class Session(agent.provider.Session):
        def __init__(self, *inputs, **options):
            super().__init__(*inputs, **options)
            if args.reasoning_effort:
                provider, model = args.model.split("/", 1)
                entry = self.config.setdefault("providers", {}).setdefault(provider, {})
                model_entry = entry.setdefault("models", {}).setdefault(model, {})
                model_entry.setdefault("body", {})["reasoning_effort"] = args.reasoning_effort
                self.config_path.write_text(json.dumps(self.config), encoding="utf-8")

        def generate(self, _prompt, *inputs, **options):
            return super().generate(actual_prompt, *inputs, **options)

    with patch.object(agent, "Tools", AppTools), patch.object(agent.provider, "Session", Session):
        return {**agent.trial(args, lane, task, rows), "prompt": actual_prompt}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--opencode", type=Path, help="omit for trusted controls only")
    mode.add_argument("--replay", type=Path, help="independently validate recorded accepted applications")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--task", choices=tuple(agent.project.FORMATS), default="seven_bit_groups")
    parser.add_argument("--seed", type=int, default=48157)
    parser.add_argument("--timeout", type=int, default=160)
    parser.add_argument("--numeric-reference", action="store_true",
                        help="include equivalent signed word and magnitude idioms")
    parser.add_argument("--reasoning-effort", choices=("low", "high", "max"),
                        help="set a documented NVIDIA GLM reasoning budget in a separate run")
    args = parser.parse_args()
    args.segel = args.segel.resolve(strict=True)
    args.rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parent.parent
    args.model, args.scenario = agent.provider.MODEL, "application"
    if args.timeout < 1:
        parser.error("provide a positive timeout")
    if args.replay:
        if args.out.exists():
            parser.error("choose a new replay output")
        original = json.loads(args.replay.read_text())
        agent.matched.save_report(args.out, {"trace_sha256": authoring.sha256(args.replay),
                                            "compiler_sha256": authoring.sha256(args.segel),
                                            "results": replay(args, original)})
        return
    paths = (args.segel, STREAM, __file__, agent.__file__, agent.project.__file__, agent.provider.__file__)
    metadata = {key: getattr(args, key) for key in (
        "task", "seed", "timeout", "model", "numeric_reference", "reasoning_effort")}
    metadata.update(digests={Path(p).name: authoring.sha256(p) for p in paths},
                    rustc=subprocess.check_output([args.rust / "bin/rustc", "--version"], text=True).strip())
    with args.out.with_suffix(args.out.suffix + ".lock").open("a") as lock, patch.object(agent, "build", build):
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        rows = agent.project.cases(args.task, args.seed)
        if args.out.exists():
            report = json.loads(args.out.read_text())
            if report["metadata"] != metadata:
                parser.error("resume requires the original harness, toolchain and options")
        else:
            report = {"metadata": metadata, "controls": controls(args, rows), "results": []}
            agent.matched.save_report(args.out, report)
        if not args.opencode or report.get("resume_after_unix", 0) > time.time():
            return
        args.opencode = args.opencode.resolve(strict=True)
        version = subprocess.check_output([args.opencode, "--version"], text=True).strip()
        if report.setdefault("opencode", version) != version:
            parser.error("resume requires the original OpenCode version")
        order = list(agent.LANES)
        random.Random(args.seed).shuffle(order)
        done = {row["lane"] for row in report["results"]}
        report.pop("stopped", None)
        report.pop("resume_after_unix", None)
        for lane in order:
            if lane in done:
                continue
            result = trial(args, lane, args.task, rows)
            report["results"].append({"lane": lane, "task": args.task, "cases": rows, **result})
            failure = result["generation"].get("failure")
            if failure and failure != "timeout":
                report["stopped"] = failure
                if failure == "rate_limit":
                    wait = (result["generation"].get("provider_error") or {}).get("retryAfterMs")
                    report["resume_after_unix"] = int(time.time() + (wait / 1000 if wait else 300) + 1)
            agent.matched.save_report(args.out, report)
            print(f"{args.task}/{lane}: {result['solved']} ({failure or 'completed'})", flush=True)
            if "stopped" in report:
                return


if __name__ == "__main__":
    main()
