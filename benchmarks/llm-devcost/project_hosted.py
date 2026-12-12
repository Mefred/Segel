"""Screen complete decoder applications with matched reusable stream helpers."""

import argparse
import fcntl
import json
from pathlib import Path
import random
import subprocess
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
        self.schemas = [self.schemas[0], agent.tool(
            "edit", "Submit the complete application files. Checks, builds and runs visible cases.",
            revision=agent.REV, root=agent.TEXT, wire=agent.TEXT, app=agent.TEXT)]

    def call(self, name, arguments, log):
        if name not in ("context", "edit"):
            raise ValueError("the hosted profile accepts context and edit")
        reply = super().call(name, arguments, log)
        if name == "edit" and reply.get("accepted"):
            # Visible tests run the same executable that the independent oracle will receive.
            tested = super().call("test", {"revision": self.revision}, log.setdefault("validation", {}))
            if tested["passed"]:
                self.executable = self.directory / "visible" / "program"
                self.built_revision = self.revision
            return {**reply, **tested, "built": self.built_revision == self.revision}
        return reply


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
    parser.add_argument("--opencode", type=Path, help="omit for trusted controls only")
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
    paths = (args.segel, STREAM, __file__, agent.__file__, agent.project.__file__, agent.provider.__file__)
    metadata = {key: getattr(args, key) for key in (
        "task", "seed", "timeout", "model", "numeric_reference", "reasoning_effort")}
    metadata.update(digests={Path(p).name: authoring.sha256(p) for p in paths},
                    rustc=subprocess.check_output([args.rust / "bin/rustc", "--version"], text=True).strip())
    with args.out.with_suffix(args.out.suffix + ".lock").open("a") as lock, patch.object(agent, "build", build):
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.out.exists():
            report = json.loads(args.out.read_text())
            if report["metadata"] != metadata:
                parser.error("resume requires the original harness, toolchain and options")
        else:
            with patch.object(agent, "SEGEL_ROOT", SEGEL_DRIVER), patch.object(agent, "RUST_ROOT", RUST_DRIVER):
                report = {"metadata": metadata, "controls": agent.controls(args, [args.task]), "results": []}
            agent.matched.save_report(args.out, report)
        if not args.opencode or report.get("resume_after_unix", 0) > time.time():
            return
        args.opencode = args.opencode.resolve(strict=True)
        version = subprocess.check_output([args.opencode, "--version"], text=True).strip()
        if report.setdefault("opencode", version) != version:
            parser.error("resume requires the original OpenCode version")
        rows = agent.project.cases(args.task, args.seed)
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
