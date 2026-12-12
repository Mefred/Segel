"""Run one matched maintenance stage from previously validated agent projects."""

import argparse
from contextlib import ExitStack
import fcntl
import json
from pathlib import Path
import random
import subprocess
import tempfile
import time
from unittest.mock import patch

import project_authoring as authoring

frozen = authoring.frozen


def restore(args, trial):
    """Rebuild the accepted state from authorized edits and recheck its native holdouts."""
    with tempfile.TemporaryDirectory(prefix="segel-followup-seed-") as directory, ExitStack() as stack:
        rows = trial["cases"]
        tools = authoring.BundledTools(args, trial["lane"], Path(directory), rows[:16], stack)
        for event in trial["generation"]["events"]:
            part = event["part"]
            if event["type"] == "tool_use" and part.get("tool") == "decoder_edit":
                state = part["state"]
                if state["status"] == "completed" and json.loads(state["output"]).get("accepted"):
                    if not tools.call("edit", state["input"], {}).get("accepted"):
                        raise ValueError("a recorded accepted edit failed on replay")
        if tools.built_revision != tools.revision:
            raise ValueError("the accepted project did not rebuild and pass visible checks")
        holdouts = [frozen.oracle(tools.executable, rows[16:]), frozen.oracle(tools.executable, []),
                    frozen.oracle(tools.executable, rows[16:18], truncated=True)]
        if not all(case["passed"] for case in holdouts):
            raise ValueError("the accepted project no longer passes its original holdouts")
        return tools.sources, holdouts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("segel", "trace", "out"):
        parser.add_argument(f"--{name}", required=True, type=Path)
    parser.add_argument("--opencode", type=Path, help="omit to prepare and verify the starting revisions only")
    parser.add_argument("--starting-task", choices=tuple(frozen.project.FORMATS), default="network_bias")
    parser.add_argument("--task", choices=tuple(frozen.project.FORMATS), default="signed_center")
    parser.add_argument("--repetition", type=int, default=0)
    parser.add_argument("--seed", type=int, default=48158)
    parser.add_argument("--timeout", type=int, default=160)
    args = parser.parse_args()
    if args.timeout < 1 or args.repetition < 0:
        parser.error("provide a positive timeout and a nonnegative repetition")
    args.segel = args.segel.resolve(strict=True)
    args.rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parent.parent
    args.model, args.scenario, args.bundled = frozen.provider.MODEL, "maintenance", True
    trace = json.loads(args.trace.read_text())
    digest = authoring.sha256(args.segel)
    if digest != trace["metadata"]["compiler_sha256"]["named"]:
        parser.error("use the compiler pinned to the starting project")
    trials = {r["lane"]: r for r in trace["results"] if r["task"] == args.starting_task
              and r["repetition"] == args.repetition and r["variant"] == "bundled" and r["solved"]}
    if args.task == args.starting_task or set(trials) != set(frozen.LANES):
        parser.error("select a distinct follow-up task and a validated pair of starting projects")
    metadata = {"compiler_sha256": {"named": digest}, "model": args.model, "timeout": args.timeout,
                "rustc": subprocess.check_output([args.rust / "bin/rustc", "--version"], text=True).strip(),
                "seed": args.seed, "starting_trace_sha256": authoring.sha256(args.trace),
                "starting_task": args.starting_task, "starting_repetition": args.repetition, "task": args.task,
                "harness_sha256": {Path(file).name: authoring.sha256(file) for file in
                                   (__file__, authoring.__file__, frozen.__file__, frozen.project.__file__,
                                    frozen.provider.__file__)}}
    if args.opencode:
        args.opencode = args.opencode.resolve(strict=True)

    with args.out.with_suffix(args.out.suffix + ".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.out.exists():
            report = json.loads(args.out.read_text())
            if report["metadata"] != metadata:
                parser.error("resume requires the original compiler, starting projects, and configuration")
        else:
            start = time.monotonic_ns()
            seeds = {lane: restore(args, trial) for lane, trial in trials.items()}
            report = {"metadata": metadata, "seeds": seeds, "setup_ms": (time.monotonic_ns() - start) / 1e6,
                      "results": []}
            frozen.matched.save_report(args.out, report)
        if args.opencode is None or report.get("resume_after_unix", 0) > time.time():
            return
        version = subprocess.check_output([args.opencode, "--version"], text=True).strip()
        if report.setdefault("opencode", version) != version:
            parser.error("resume requires the original OpenCode version")

        class SeededTools(authoring.BundledTools):
            def __init__(self, config, lane, *inputs):
                with patch.object(frozen.project, "source", return_value=report["seeds"][lane][0]):
                    super().__init__(config, lane, *inputs)

        lanes = list(frozen.LANES)
        random.Random(args.seed).shuffle(lanes)
        rows = frozen.project.cases(args.task, args.seed)
        done = {r["lane"] for r in report["results"]}
        report.pop("stopped", None)
        report.pop("resume_after_unix", None)
        for lane in lanes:
            if lane in done:
                continue
            started = time.monotonic_ns()
            try:
                with patch.object(frozen, "Tools", SeededTools):
                    result = authoring.screen_trial(args, lane, args.task, rows, "bundled")
            except KeyboardInterrupt:
                report.setdefault("interruptions", []).append({
                    "lane": lane, "wall_ms": (time.monotonic_ns() - started) / 1e6})
                report["stopped"] = "interrupted"
                frozen.matched.save_report(args.out, report)
                return
            report["results"].append({"lane": lane, "task": args.task, "variant": "bundled", "repetition": 0,
                                      "cases": rows, **result})
            failure = result["generation"].get("failure")
            if failure and failure != "timeout":
                report["stopped"] = failure
                if failure == "rate_limit":
                    wait = (result["generation"].get("provider_error") or {}).get("retryAfterMs")
                    report["resume_after_unix"] = int(time.time() + (wait / 1000 if wait else 300) + 1)
            frozen.matched.save_report(args.out, report)
            print(f"{args.task}/{lane}: {result['solved']} ({failure or 'completed'})", flush=True)
            if "stopped" in report:
                return


if __name__ == "__main__":
    main()
