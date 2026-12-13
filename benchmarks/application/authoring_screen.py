#!/usr/bin/env python3
"""One-shot matched screen for source fragments computing a sampled input mask."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time


BENCHMARKS = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(BENCHMARKS / "llm-devcost"), str(BENCHMARKS / "generation")]
import opencode_provider as provider
import pilot


ACTIONS = ("left", "right", "up", "down", "jump", "fire", "pause")
PROMPT = (
    "Compute a u32 controller state from seven held actions. If pause is held, return 128 "
    "and suppress the other actions. Otherwise map left, right, up, down, jump, and fire "
    "in that order to bits 0 through 5. Return only the function body, including braces. "
)
LANES = {
    "segel-actions": "Segel signature: fn snapshot() -> u32 effects(io). "
                     "Use host::held(.left) to query action left, and analogously for the others.",
    "segel-group": "Segel signature: fn snapshot() -> u32 effects(io). "
                   "Use host::held(.pause) for pause. host::held_mask(.controls) gives a u32 "
                   "whose bits 0 through 5 are preconfigured in exactly the required order.",
    "rust-group": "Rust signature: fn snapshot(host: &Host) -> u32. "
                  "Use host.held(Action::Pause) for pause. host.held_mask(Group::Controls) gives a u32 "
                  "whose bits 0 through 5 are preconfigured in exactly the required order.",
}
HEADERS = {
    "segel-actions": "fn snapshot() -> u32 effects(io)",
    "segel-group": "fn snapshot() -> u32 effects(io)",
    "rust-group": "fn snapshot(host: &Host) -> u32",
}


def expected(bits):
    return 128 if bits >= 64 else bits


def validate_segel(compiler, workspace, body, grouped):
    bindings = {action: [f"Key{chr(ord('A') + index)}"] for index, action in enumerate(ACTIONS)}
    inputs = {"keyboard": True, "bindings": bindings}
    if grouped:
        inputs["groups"] = {"controls": ACTIONS[:-1]}
    manifest = workspace / "screen.sgproject"
    manifest.write_text(json.dumps({
        "format": 1, "root": "app", "modules": [{"name": "app", "path": "screen.sg"}],
        "capabilities": {"window": {"title": "Screen", "width": 1, "height": 1}, "input": inputs},
    }))
    (workspace / "screen.sg").write_text(
        "fn snapshot() -> u32 effects(io) " + body +
        "\npub fn main() -> i32 effects(io) { assert(host::poll()); return snapshot() as i32; }\n"
    )
    cases = [{
        "host": {"application": {"open_polls": 1, "keys": [
            {"poll": 1, "change": {"down": key[0]}} for index, key in enumerate(bindings.values())
            if bits & (1 << index)
        ]}},
        "expect": {"status": "return", "value": {"type": "i32", "value": expected(bits)}},
    } for bits in range(128)]
    result = subprocess.run(
        [compiler, "test-ir", manifest], input=json.dumps({
            "function": "app::main", "cases": cases, "first_failure": True,
        }), text=True, capture_output=True, timeout=8,
    )
    return {"passed": result.returncode == 0, "stdout": result.stdout, "stderr": result.stderr}


def validate_rust(rust, workspace, body):
    source = r"""
        enum Action { Pause }
        enum Group { Controls }
        struct Host(u32);
        impl Host {
            fn held(&self, _: Action) -> bool { self.0 & 64 != 0 }
            fn held_mask(&self, _: Group) -> u32 { self.0 & 63 }
        }
        fn snapshot(host: &Host) -> u32 """
    source += body + """
        fn main() {
            for value in 0..128 { println!("{}", snapshot(&Host(value))); }
        }
    """
    (workspace / "screen.rs").write_text(source)
    command = pilot.sandbox() + [
        "--ro-bind", str(rust), "/rust", "--bind", str(workspace), "/work", "--chdir", "/work",
        "--", "/rust/bin/rustc", "--edition=2024", "-C", "overflow-checks=yes", "screen.rs", "-o", "screen",
    ]
    build = pilot.invoke(command, timeout=20)
    if build["status"] != 0:
        return {"passed": False, "compile": build}
    run = pilot.invoke(pilot.sandbox() + [
        "--ro-bind", str(workspace / "screen"), "/screen", "--", "/screen",
    ], timeout=6, cpu_seconds=3)
    return {"passed": run["status"] == 0 and run["output"].splitlines() ==
            [str(expected(bits)) for bits in range(128)], "compile": build, "test": run}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("opencode", "segel", "out"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    parser.add_argument("--timeout", type=int, default=90)
    parser.add_argument("--accept-declaration", action="store_true")
    parser.add_argument("--accept-expression", action="store_true")
    args = parser.parse_args()
    if args.out.exists():
        parser.error("output already exists")
    args.segel = args.segel.resolve(strict=True)
    rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parents[1]
    report = {
        "model": provider.MODEL, "reasoning_effort": "low", "timeout_s": args.timeout,
        "accept_declaration": args.accept_declaration,
        "accept_expression": args.accept_expression,
        "opencode_version": subprocess.check_output([args.opencode, "--version"], text=True).strip(),
        "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
        "rust_version": subprocess.check_output([rust / "bin/rustc", "--version"], text=True).strip(),
        "results": [],
    }
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        assert validate_segel(args.segel, work, """
            { if host::held(.pause) { return 128; } return host::held_mask(.controls); }
        """.strip(), True)["passed"]
        assert validate_rust(rust, work, """
            { if host.held(Action::Pause) { 128 } else { host.held_mask(Group::Controls) } }
        """.strip())["passed"]
    order = ("segel-group", "rust-group", "segel-actions") if args.accept_declaration else (
        "rust-group", "segel-actions", "segel-group") if args.accept_expression else (
        "segel-actions", "rust-group", "segel-group")
    for lane in order:
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            session = provider.Session(args.opencode.resolve(strict=True), workspace)
            session.config["providers"] = {"nvidia": {"models": {
                "z-ai/glm-5.3-flash": {"body": {"reasoning_effort": "low"}},
            }}}
            session.config_path.write_text(json.dumps(session.config))
            prompt = PROMPT + LANES[lane]
            if args.accept_expression:
                prompt = prompt.replace(
                    "Return only the function body, including braces.",
                    "Return only the function body in braces or a single return-value expression.",
                )
            if args.accept_declaration:
                prompt += " You may alternatively include the exact signature above before the body."
            row = {"lane": lane, "prompt": prompt, "generation": session.generate(prompt, args.timeout, 0)}
            if row["generation"]["ok"]:
                body = row["generation"]["text"].strip()
                body = re.sub(r"\A```[^\n]*\n|\n```\Z", "", body).strip()
                if args.accept_declaration:
                    body = body.removeprefix(HEADERS[lane]).lstrip()
                if args.accept_expression and body and not body.startswith("{"):
                    body = "{ " + body + " }"
                started = time.monotonic_ns()
                if body.startswith("{") and body.endswith("}") and len(body) <= 4096:
                    if lane == "rust-group":
                        row["validation"] = validate_rust(rust, workspace, body)
                    else:
                        row["validation"] = validate_segel(args.segel, workspace, body, lane == "segel-group")
                else:
                    row["validation"] = {"passed": False, "failure": "response_envelope"}
                row["validation"]["wall_ns"] = time.monotonic_ns() - started
            report["results"].append(row)
            data = json.dumps(report, indent=2) + "\n"
            key = os.environ.get("NVIDIA_API_KEY")
            if key and key in data:
                raise ValueError("possible credential in provider response")
            temporary = args.out.with_suffix(".tmp")
            temporary.write_text(data)
            temporary.replace(args.out)
            print(lane, row.get("validation", {}).get("passed"), row["generation"]["failure"], flush=True)
            if row["generation"]["failure"] == "rate_limit":
                break


if __name__ == "__main__":
    main()
