"""Matched file-editing agent pilot. Development and holdout builds run outside OpenCode."""

import argparse
import hashlib
import os
from pathlib import Path
import random
import stat
import subprocess
import tempfile
import time

import matched
import opencode_provider as provider

STARTERS = {
    "segel-source": ("solve.sg", matched.HEADER + "= 0;\n"),
    "rust": ("solve.rs", matched.HEADER + "{ 0 }\n"),
}
MAX_SOURCE = 64 * 1024


def read_candidate(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as handle:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise ValueError("candidate must be a regular file")
        data = handle.read(MAX_SOURCE + 1)
    if len(data) > MAX_SOURCE:
        raise ValueError("candidate exceeds source budget")
    return data.decode("utf-8")


def trial(args, workflow, spec, cases):
    filename, initial = STARTERS[workflow]
    development, held_out = cases[:16], cases[16:]
    task = matched.prompt_for(workflow, spec, None, "focused")
    # The same visible cases are available to both agents. This file contains
    # no trusted implementation or held-out test input.
    task = task.split("\n\n", 1)[1] + "\nVisible cases (x, y, expected)\n" + "\n".join(map(str, development))
    started = time.monotonic_ns()
    attempts = []
    with tempfile.TemporaryDirectory(prefix="segel-opencode-agent-") as directory:
        session = provider.Session(args.opencode, Path(directory), model=args.model,
                                   workspace={filename: initial, "TASK.md": task})
        prompt = f"Read TASK.md and implement the assigned function by editing {filename}."
        for _ in range(args.attempts):
            result = session.generate(prompt, args.timeout, retries=0)
            attempt = {"prompt": prompt, "generation": result}
            attempts.append(attempt)
            if not result["ok"]:
                break
            try:
                candidate = read_candidate(session.work / filename)
            except (OSError, ValueError) as error:
                prompt = f"{filename} must be a regular UTF-8 source file. Repair it."
                attempt["diagnostic"] = str(error)
                continue
            attempt["candidate"] = candidate
            build = matched.native(args, workflow, candidate, development)
            attempt["development"] = build
            if matched.pilot.passed(build):
                checked = matched.native(args, workflow, candidate, held_out)
                attempt["held_out"] = checked
                break
            stage = build.get("validate", build["build"])
            diagnostic = stage["output"]
            if "validate" in build and not diagnostic and 1 <= stage["status"] <= len(development):
                x, y, expected = development[stage["status"] - 1]
                diagnostic = f"solve({x}, {y}) should return {expected}."
            prompt = "Repair the candidate in the workspace.\n" + (diagnostic or f"Exit status {stage['status']}")
    return {"wall_ms": (time.monotonic_ns() - started) / 1e6,
            "solved": matched.pilot.passed(attempts[-1].get("held_out", {})),
            "files": {filename: initial, "TASK.md": task}, "attempts": attempts,
            "config": session.config}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("opencode", "segel"):
        parser.add_argument(f"--{name}", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--model", choices=provider.MODELS, default=provider.MODEL)
    parser.add_argument("--attempts", type=int, default=2)
    parser.add_argument("--timeout", type=int, default=120)
    parser.add_argument("--tasks", type=int, default=1)
    parser.add_argument("--seed", type=int, default=1729)
    parser.add_argument("--controls-only", action="store_true")
    args = parser.parse_args()
    if args.attempts < 1 or args.timeout < 1 or not 1 <= args.tasks <= 5:
        parser.error("provide positive attempts and timeout, and one to five tasks")
    args.rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parent.parent
    args.corpus, args.zig, args.goose = "scalar", None, None
    report = {"mode": "workspace_agent", "model": args.model,
              "opencode_version": subprocess.check_output([args.opencode, "--version"], text=True).strip(),
              "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(), "seed": args.seed,
              "attempt_limit": args.attempts, "timeout_seconds": args.timeout, "controls": {}, "results": []}
    for workflow in STARTERS:
        source = matched.HEADER + ("= x + y;" if workflow == "segel-source" else "{ x + y }")
        control = matched.native(args, workflow, source, [(5, 3, 8), (-11, 1, -10)])
        report["controls"][workflow] = control
        matched.save_report(args.out, report)
        if not matched.pilot.passed(control):
            raise SystemExit(f"{workflow} control failed")
    if args.controls_only:
        return
    order = random.Random(args.seed)
    for name, spec, cases in list(matched.corpus(args.seed))[:args.tasks]:
        workflows = list(STARTERS)
        order.shuffle(workflows)
        for workflow in workflows:
            measured = trial(args, workflow, spec, cases)
            report["results"].append({"task": name, "workflow": workflow, "cases": cases, **measured})
            matched.save_report(args.out, report)
            failure = measured["attempts"][-1]["generation"].get("failure")
            if failure:
                report["stopped"] = failure
                matched.save_report(args.out, report)
                return


if __name__ == "__main__":
    main()
