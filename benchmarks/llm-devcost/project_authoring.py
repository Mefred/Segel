"""Replay and screen revision-checked body authoring with unchanged agent prompts."""

import argparse
from contextlib import ExitStack
import fcntl
import hashlib
import json
from pathlib import Path
import random
import subprocess
import tempfile
import time
from types import SimpleNamespace
from unittest.mock import patch

import project_agent as frozen


class NamedTools(frozen.Tools):
    """Use the named transaction for Segel, with equivalent Rust input forms."""

    def call(self, name, arguments, log):
        if (name != "edit" or self.application or arguments.keys() != {"revision", *frozen.KEYS}
                or type(arguments["revision"]) is not int or arguments["revision"] != self.revision):
            return super().call(name, arguments, log)
        bodies = frozen.project.decode_envelope(json.dumps({key: arguments[key] for key in frozen.KEYS}))
        if self.session is None:
            for module, function in frozen.project.FUNCTIONS.items():
                body = bodies[module].strip()
                # Keep the protected import and signature if they are repeated verbatim.
                if module == "app":
                    body = body.removeprefix("use crate::wire::word;").lstrip()
                header = f"pub fn {function}(first: i32, second: i32) -> i32"
                bodies[module] = body.removeprefix(header).lstrip()
            return super().call(name, {"revision": self.revision, **bodies}, log)

        changes = []
        for module, function in frozen.project.FUNCTIONS.items():
            body = bodies[module].strip()
            if not body.startswith(("{", "=", "pub fn ", "fn ")):
                body = "{\n" + body + "\n}"
            changes.append({"function": f"{module}::{function}", "body": body})
        log["edit"] = edit = frozen.matched.request(self.session, {
            "op": "replace_bodies", "version": self.revision, "bodies": changes})
        reply = edit["reply"]
        if not reply.get("valid"):
            return {"revision": self.revision, "diagnostic": reply.get("candidate_diagnostic", reply)}
        self.revision = reply["version"]
        log["snapshot"] = snapshot = frozen.matched.request(self.session, {
            "op": "project_snapshot", "version": self.revision})
        self.sources = {module["name"]: module["source"] for module in snapshot["reply"]["project"]["modules"]
                        if module["name"] in frozen.KEYS}
        return {"revision": self.revision, "accepted": True}


def replay(args, trace):
    records = []
    for trial in trace["results"]:
        lane, rows = trial["lane"], trial["cases"]
        for event in trial["generation"]["events"]:
            if event["type"] != "tool_use" or event["part"]["tool"] != "decoder_edit":
                continue
            state = event["part"]["state"]
            recorded_reply = json.loads(state["output"])
            if "diagnostic" not in recorded_reply:
                continue
            inputs = state["input"]
            result = {"task": trial["task"], "lane": lane, "inputs": inputs,
                      "recorded_reply": recorded_reply}
            for name, tools_class, compiler in (
                    ("frozen", frozen.Tools, args.baseline_segel), ("named", NamedTools, args.segel)):
                with tempfile.TemporaryDirectory(prefix="segel-authoring-replay-") as directory, ExitStack() as stack:
                    tools = tools_class(SimpleNamespace(**{**vars(args), "segel": compiler}),
                                        lane, Path(directory), rows[:16], stack)
                    log = {}
                    reply = tools.call("edit", inputs, log)
                    outcome = {"edit": reply, "trace": log}
                    if reply.get("accepted"):
                        revision = {"revision": reply["revision"]}
                        outcome["test"] = tools.call("test", revision, log)
                        outcome["build"] = tools.call("build", revision, log)
                        if outcome["build"].get("built"):
                            outcome["holdouts"] = [frozen.oracle(tools.executable, rows[16:]),
                                                   frozen.oracle(tools.executable, []),
                                                   frozen.oracle(tools.executable, rows[16:18], truncated=True)]
                    result[name] = outcome
            records.append(result)
    return records


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def screen(args, report, repetitions):
    """Keep prompts and schemas identical and interleave the two edit implementations."""
    rng = random.Random(args.seed)
    done = {(row["repetition"], row["task"], row["variant"], row["lane"]) for row in report["results"]}
    if report.get("resume_after_unix", 0) > time.time():
        return
    report.pop("resume_after_unix", None)
    report.pop("stopped", None)
    timeouts = 0
    for repetition in range(repetitions):
        for task in args.tasks:
            rows = frozen.project.cases(task, args.seed + repetition)
            variants = [(variant, lane) for variant in ("frozen", "named") for lane in frozen.LANES]
            rng.shuffle(variants)
            for variant, lane in variants:
                if (repetition, task, variant, lane) in done:
                    continue
                old = variant == "frozen"
                config = SimpleNamespace(**{**vars(args), "segel": args.baseline_segel if old else args.segel})
                implementation = frozen.Tools if old else NamedTools
                with patch.object(frozen, "Tools", implementation):
                    result = frozen.trial(config, lane, task, rows)
                report["results"].append({"repetition": repetition, "task": task, "variant": variant,
                                          "lane": lane, "cases": rows, **result})
                failure = result["generation"].get("failure")
                timeouts = timeouts + 1 if failure == "timeout" else 0
                if failure and (failure != "timeout" or timeouts == 2):
                    report["stopped"] = failure
                    if failure == "rate_limit":
                        wait = (result["generation"].get("provider_error") or {}).get("retryAfterMs")
                        report["resume_after_unix"] = int(time.time() + (wait / 1000 if wait else 300) + 1)
                frozen.matched.save_report(args.out, report)
                print(f"{task}/{repetition}/{variant}/{lane}: {result['solved']} ({failure or 'completed'})",
                      flush=True)
                if "stopped" in report:
                    return


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline-segel", type=Path, required=True)
    parser.add_argument("--segel", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--replay", type=Path)
    mode.add_argument("--opencode", type=Path)
    parser.add_argument("--tasks", nargs="+", choices=tuple(frozen.project.FORMATS), default=["network_bias"])
    parser.add_argument("--seed", type=int, default=48157)
    parser.add_argument("--repeats", type=int, default=1)
    parser.add_argument("--timeout", type=int, default=160)
    args = parser.parse_args()
    if args.timeout < 1 or args.repeats < 1 or len(set(args.tasks)) != len(args.tasks):
        parser.error("provide positive repeat and timeout limits and unique tasks")
    args.segel = args.segel.resolve(strict=True)
    args.baseline_segel = args.baseline_segel.resolve(strict=True)
    args.rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parent.parent
    args.model, args.scenario = frozen.provider.MODEL, "maintenance"
    metadata = {key: getattr(args, key) for key in ("tasks", "seed", "repeats", "timeout", "model")}
    metadata.update(compiler_sha256={key: sha256(path) for key, path in
                                     (("frozen", args.baseline_segel), ("named", args.segel))},
                    rustc=subprocess.check_output([args.rust / "bin/rustc", "--version"], text=True).strip())
    if args.replay:
        if args.out.exists():
            parser.error("choose a new output for replay")
        trace = json.loads(args.replay.read_text())
        if trace["metadata"]["compiler_sha256"] != metadata["compiler_sha256"]["frozen"]:
            parser.error("the original compiler is required for replay")
        frozen.matched.save_report(args.out, {"metadata": metadata, "source_trace_sha256": sha256(args.replay),
                                             "results": replay(args, trace)})
        return

    args.opencode = args.opencode.resolve(strict=True)
    metadata.update(opencode=subprocess.check_output([args.opencode, "--version"], text=True).strip(),
                    harness_sha256={Path(file).name: sha256(file) for file in
                                    (__file__, frozen.__file__, frozen.project.__file__, frozen.provider.__file__)})
    with args.out.with_suffix(args.out.suffix + ".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        report = json.loads(args.out.read_text()) if args.out.exists() else {"metadata": metadata, "results": []}
        if report["metadata"] != metadata:
            parser.error("resume requires the original binaries and configuration")
        screen(args, report, args.repeats)


if __name__ == "__main__":
    main()
