"""Replay exact application edits or compare the fixed-record native implementations."""

import argparse
import json
import os
from pathlib import Path
import platform
import random
import statistics
import subprocess
import tempfile
from types import SimpleNamespace
from unittest.mock import patch

import project_hosted as hosted

RESULTS = Path(__file__).resolve().parent / "results"
RECORDS = hosted.STREAM.with_name("records.sg")


def verify(compiler, rust, row, files):
    with tempfile.TemporaryDirectory(prefix="segel-language-replay-") as directory:
        work = Path(directory)
        result = compile_candidate(compiler, rust, row, files, work)
        if result["build"]["status"] == 0:
            result["bounded_stack"] = hosted.sustained(work / "program", row["task"], 512)
        return result


def compile_candidate(compiler, rust, row, files, work, records=False):
    sources = {key: files[key] for key in hosted.agent.KEYS}
    modules = hosted.agent.project.FILES
    if records:
        sources["records"] = RECORDS.read_text()
        modules = (*modules, "records")
    with patch.object(hosted.agent.project, "FILES", modules):
        build = hosted.build(SimpleNamespace(segel=compiler, rust=rust), row["lane"], work, sources, files["root"])
    result = {"build": build, "root_bytes": len(files["root"].encode())}
    if build["status"] == 0:
        program = work / "program"
        cases = row["cases"][16:]
        result.update(
            holdouts=[hosted.agent.oracle(program, cases), hosted.agent.oracle(program, []),
                      hosted.agent.oracle(program, cases[:2], truncated=True)],
            executable_sha256=hosted.authoring.sha256(program), executable_bytes=program.stat().st_size,
        )
    return result


def replay(trace, compiler, reference, rust):
    row = next(row for row in trace["results"] if row["lane"] == "segel-mcp")
    results = []
    for event in row["generation"]["events"]:
        part = event.get("part", {})
        if part.get("tool") == "decoder_edit":
            files = part["state"]["input"]
            results.append({"edit": len(results) + 1,
                            "reference": verify(reference, rust, row, files),
                            "candidate": verify(compiler, rust, row, files)})
    return {"results": results, "reference_compiler_sha256": hosted.authoring.sha256(reference)}


def replay_functions(trace, compiler, rust):
    matched = hosted.agent.matched
    args = SimpleNamespace(segel=compiler, rust=rust, goose=None, zig=None,
                           corpus=trace["metadata"]["corpus"])
    results = []
    for row in trace["results"]:
        if row["workflow"] != "segel-source":
            continue
        attempts = []
        for attempt in row["attempts"]:
            if not (source := attempt.get("output")):
                continue
            development = matched.native(args, "segel-source", source, row["cases"][:16])
            result = {"attempt": attempt["attempt"], "development": development}
            if matched.pilot.passed(development):
                result["holdout"] = matched.native(args, "segel-source", source, row["cases"][16:])
            attempts.append(result)
        results.append({"task": row["task"], "repetition": row["repetition"],
                        "original_solved": row["solved"], "attempts": attempts})
    return {"results": results}


def profile(trace, compiler, rust):
    rows = {row["lane"]: row for row in trace["results"]}
    batched = RESULTS / "signed-center-batched-prototype.sg"
    library = RESULTS / "signed-center-record-library.sg"
    report = {"seed": 7, "stack_kib": 512, "warmups": 1, "rounds": [], "variants": {},
              "cpu_affinity": sorted(os.sched_getaffinity(0)), "platform": platform.platform(),
              "sources": {p.name: hosted.authoring.sha256(p)
                          for p in (batched, library, RECORDS, hosted.STREAM)},
              "rustc": subprocess.check_output([rust / "bin/rustc", "--version"], text=True).strip()}
    with tempfile.TemporaryDirectory(prefix="segel-record-library-") as directory:
        programs = {}
        for key, lane, root in (("rust", "rust-tools", None), ("original-segel", "segel-mcp", None),
                                ("hand-batched", "segel-mcp", batched), ("record-library", "segel-mcp", library)):
            row = rows[lane]
            files = hosted.accepted_files(row)
            if root:
                files = {**files, "root": root.read_text()}
            work = Path(directory) / key
            result = compile_candidate(compiler, rust, row, files, work, records=(root == library))
            if not result.get("holdouts") or not all(run["passed"] for run in result["holdouts"]):
                raise ValueError((key, result))
            programs[key] = work / "program"
            result["warmup"] = hosted.sustained(programs[key], row["task"], report["stack_kib"])
            report["variants"][key] = result
        ordering = random.Random(report["seed"])
        for _ in range(8):
            keys = list(programs)
            ordering.shuffle(keys)
            report["rounds"].append({key: hosted.sustained(programs[key], rows["segel-mcp"]["task"], report["stack_kib"])
                                     for key in keys})
        for key, result in report["variants"].items():
            samples = [round_[key] for round_ in report["rounds"]]
            result["median_wall_ns"] = statistics.median(sample["wall_ns"] for sample in samples)
            result["all_passed"] = result["warmup"]["passed"] and all(sample["passed"] for sample in samples)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--reference", type=Path, help="compare all submitted application edits with this compiler")
    mode.add_argument("--function-trace", action="store_true", help="replay source submissions from matched.py")
    parser.add_argument("--trace", required=True, type=Path, help="use the signed-center max trace for a native profile")
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    if args.out.exists():
        parser.error("choose a new output path")
    compiler = args.segel.resolve(strict=True)
    trace = json.loads(args.trace.read_text())
    rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parent.parent
    if args.function_trace:
        result = replay_functions(trace, compiler, rust)
    elif args.reference:
        result = replay(trace, compiler, args.reference.resolve(strict=True), rust)
    else:
        result = profile(trace, compiler, rust)
    result.update(trace=args.trace.name, trace_sha256=hosted.authoring.sha256(args.trace),
                  compiler_sha256=hosted.authoring.sha256(compiler))
    hosted.agent.matched.save_report(args.out, result)


if __name__ == "__main__":
    main()
