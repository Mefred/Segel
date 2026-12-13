"""Exercise atomic binary-decoder maintenance through the project MCP server."""

import argparse
import hashlib
import json
from pathlib import Path
import random
import resource
import subprocess
import sys
import tempfile
import time

import matched
import opencode_provider as provider

CONSTRUCTION = Path(__file__).resolve().parents[1] / "construction"

PROMPT = (
    "Repair two functions in a Segel binary decoder using only the decoder MCP tools. "
    "wire::word takes two i32 values in 0..255 and returns the little-endian word. "
    "app::decode must use the existing import via word(low, high) and return max(word - 500, 0). "
    "Inspect their current bodies, replace both in one atomic edit, run the visible decode suite, "
    "and build the passing revision. Pass the revision returned by the previous tool. "
    "Use Segel block bodies such as "
    "{ if (x < 10) { return 0; } return x - 10; }. Bitwise | and << work on i32."
)

MAIN = """use wire::word;
fn decode(low: i32, high: i32) -> i32 = low + high;

fn main(input: &mut host::Reader, output: &mut host::Writer) -> i32 effects(io) {
    while (true) {
        var bytes: [u8; 2] = [0; 2];
        var used: usize = 0;
        while (used < 2) {
            match (host::read(input, &mut bytes[used..2])) {
                .Ok(count) => {
                    if (count == 0) {
                        if (used == 0) { return 0; }
                        return 1;
                    }
                    used += count;
                },
                .Err(_) => { return 2; },
            }
        }
        let value = decode(bytes[0] as i32, bytes[1] as i32);
        bytes[0] = (value & 255) as u8;
        bytes[1] = (value >> 8) as u8;
        var sent: usize = 0;
        while (sent < 2) {
            match (host::write(output, &bytes[sent..2])) {
                .Ok(count) => {
                    if (count == 0) { return 3; }
                    sent += count;
                },
                .Err(_) => { return 4; },
            }
        }
    }
    return 0;
}
"""
START = "pub fn word(low: i32, high: i32) -> i32 = high + low;"
MANIFEST = {
    "format": 1, "root": "app", "streams": ["stdin", "stdout"],
    "modules": [{"name": name, "path": f"{name}.sg"} for name in ("app", "wire")],
}


def expected(pair):
    return max(int.from_bytes(bytes(pair), "little") - 500, 0)


def cases(pairs):
    return [{"args": list(pair), "expect": {"status": "return", "value": {
        "type": "i32", "value": expected(pair)}}} for pair in pairs]


def oracle(program, inputs):
    wire = bytes(value for pair in inputs for value in pair)
    want = b"".join(expected(pair).to_bytes(2, "little") for pair in inputs)
    argv = matched.pilot.sandbox() + ["--ro-bind", str(program), "/candidate", "--", "/candidate"]
    start = time.monotonic_ns()
    def limits():
        matched.pilot.limits(cpu_seconds=3)
        resource.setrlimit(resource.RLIMIT_FSIZE, (64 * 1024,) * 2)

    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        try:
            result = subprocess.run(argv, input=wire, stdout=stdout, stderr=stderr, timeout=5,
                                    preexec_fn=limits)
        except subprocess.TimeoutExpired:
            return {"passed": False, "error": "timeout", "wall_ns": time.monotonic_ns() - start}
        stdout.seek(0)
        actual = stdout.read(len(want) + 1)
    return {"passed": result.returncode == 0 and actual == want, "status": result.returncode,
            "actual": actual.hex(), "expected": want.hex(),
            "wall_ns": time.monotonic_ns() - start,
            "executable_sha256": hashlib.sha256(program.read_bytes()).hexdigest()}


def mcp_control(command, *, limits=None):
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
                          preexec_fn=limits) as process:
        def call(name, **arguments):
            request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                       "params": {"name": name, "arguments": arguments}}
            process.stdin.write(json.dumps(request) + "\n")
            process.stdin.flush()
            reply = json.loads(process.stdout.readline())["result"]
            assert not reply.get("isError"), reply
            return json.loads(reply["content"][0]["text"])

        development = call("context", names=[])
        assert {"app::decode", "wire::word"} <= set(development["functions"]), development
        assert development["suite_limits"] == {"decode": {"max_depth": 8}}, development
        scoped = call("context", names=[], prefix="wire::")
        assert scoped["functions"] == ["wire::word"] and scoped["function_count"] == 1, scoped
        views = call("context", names=["app::decode", "wire::word"])
        assert views["functions"][1]["body"] == "= high + low;"
        signatures = call("context", names=["app::decode", "wire::word"], bodies=False)
        assert signatures["revision"] == views["revision"]
        assert signatures["functions"] == [
            {key: value for key, value in entry.items() if key != "body"}
            for entry in views["functions"]
        ], signatures
        first = call("test", revision=1, suite="decode")
        assert first["failure"]["input"]["args"] == [1, 2], first
        dependencies = call("context", names=["app::decode"], bodies=False, callees=True)
        assert dependencies["functions"][0]["callees"] == [], dependencies
        edits = [{"function": "wire::word", "body": "= low | (high << 8);"},
                 {"function": "app::decode", "body":
                  "{ let value = word(low, high); if (value < 500) { return 0; } return value - 500; }"}]
        rejected = call("edit", revision=1, suite="decode",
                        changes=[edits[0], {**edits[1], "body": "= missing;"}])
        assert rejected["revision"] == 1 and "candidate_diagnostic" in rejected and "test" not in rejected, rejected
        assert call("context", names=["wire::word"])["functions"][0]["body"] == "= high + low;"
        wrong = call("edit", revision=1, suite="decode",
                     changes=[edits[0], {**edits[1], "body": "= word(low, high);"}])
        assert wrong["revision"] == 2 and wrong["valid"] and not wrong["test"]["passed"], wrong
        dependencies = call("context", names=["app::decode"], bodies=False, callees=True)
        assert [callee["name"] for callee in dependencies["functions"][0]["callees"]] == ["wire::word"]
        assert wrong["test"]["failure"]["case"]["observations"]["returns"][0] == {
            "function": "wire::word", "value": {"type": "i32", "value": 513}}, wrong
        accepted = call("edit", revision=2, suite="decode", changes=[edits[1]])
        assert accepted["revision"] == 3 and accepted["valid"] and accepted["test"]["passed"], accepted
        assert call("test", revision=1, suite="decode")["error"] == "stale_revision"
        repeat = call("test", revision=3, suite="decode")
        assert repeat["passed"] and repeat["limits"]["max_depth"] == 8, repeat
        result = call("build", revision=3)
        assert result["built"], result
        process.stdin.close()
        assert process.wait(timeout=5) == 0
        return {"first_failure": first["failure"], "rejected": rejected, "wrong": wrong, "accepted": accepted,
                "visible_validation": repeat, "build": result}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("segel", "opencode"):
        parser.add_argument(f"--{name}", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--timeout", type=int, default=160)
    parser.add_argument("--controls-only", action="store_true")
    args = parser.parse_args()
    if args.timeout <= 0:
        parser.error("timeout must be positive")
    visible = [(1, 2), (255, 1), (244, 1), (245, 1), (0, 0), (255, 255)]
    rng = random.Random(49892)
    holdout = list(dict.fromkeys([(243, 1), (0, 255), (255, 0)] +
                                [(rng.randrange(256), rng.randrange(256)) for _ in range(48)]))
    holdout = [pair for pair in holdout if pair not in visible]
    report = {"mode": "semantic_project_agent", "model": provider.MODEL, "prompt": PROMPT,
              "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
              "opencode_version": subprocess.check_output([args.opencode, "--version"], text=True).strip(),
              "visible": cases(visible), "holdout": cases(holdout)}
    with tempfile.TemporaryDirectory(prefix="segel-mcp-project-") as directory:
        root = Path(directory)
        fixture, artifact = root / "fixture", root / "artifact"
        fixture.mkdir()
        artifact.mkdir()
        sources = {"project.sgproject": json.dumps(MANIFEST), "app.sg": MAIN, "wire.sg": START,
                   "cases.json": json.dumps({"decode": {"function": "app::decode", "cases": cases(visible),
                                                        "limits": {"max_depth": 8}, "return_limit": 4}})}
        for name, source in sources.items():
            (fixture / name).write_text(source)
        report["fixture_sha256"] = {name: hashlib.sha256(source.encode()).hexdigest()
                                    for name, source in sources.items()}
        output = artifact / "candidate"
        command = ["--segel", str(args.segel), "--project", str(fixture / "project.sgproject"),
                   "--cases", str(fixture / "cases.json"), "--output", str(output)]
        report["control_mcp"] = mcp_control([sys.executable, CONSTRUCTION / "mcp.py", *command])
        report["control_native"] = oracle(output, holdout)
        if not report["control_native"]["passed"]:
            matched.save_report(args.out, report)
            raise SystemExit(f'trusted control failed: {report["control_native"]}')
        output.unlink()
        mounts = ["--ro-bind", str(fixture), "/fixture", "--bind", str(artifact), "/artifact",
                  "--ro-bind", str(args.segel), "/segel"]
        for name in ("mcp.py", "run.py", "representation.py"):
            mounts.extend(("--ro-bind", str(CONSTRUCTION / name), f"/tools/construction/{name}"))
        mounts.extend(("--ro-bind", str(CONSTRUCTION.parent / "generation/pilot.py"),
                       "/tools/generation/pilot.py"))
        decoder = ["/usr/bin/python3", "/tools/construction/mcp.py", "--segel", "/segel",
                   "--project", "/fixture/project.sgproject", "--cases", "/fixture/cases.json",
                   "--output", "/artifact/candidate"]
        report["isolated_control"] = mcp_control(
            matched.pilot.sandbox() + mounts + ["--", *decoder], limits=provider.limits)
        report["isolated_control_native"] = oracle(output, holdout)
        if not report["isolated_control_native"]["passed"]:
            matched.save_report(args.out, report)
            raise SystemExit(f'isolated control failed: {report["isolated_control_native"]}')
        output.unlink()
        if not args.controls_only:
            session = provider.Session(args.opencode, root)
            session.attach_mcp(
                "decoder", decoder, mounts,
                ("context", "edit", "test", "build"), "Use the decoder tools for the assigned change.")
            report["config"] = session.config
            matched.save_report(args.out, report)
            report["generation"] = session.generate(PROMPT, args.timeout, retries=0)
            if output.is_file() and not output.is_symlink():
                report["native"] = oracle(output, holdout)
            report["solved"] = report.get("native", {}).get("passed", False)
        matched.save_report(args.out, report)


if __name__ == "__main__":
    main()
