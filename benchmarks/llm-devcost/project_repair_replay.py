"""Replay controlled decoder failures with contextual identifiers and observed values."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace

import project_agent as agent

project, matched = agent.project, agent.matched


def rust_witness(args, sources, rows, failure_status):
    """Observe the first failed scalar check on the same sandboxed candidate."""
    index = failure_status - 1
    if not 0 <= index < 2 * len(rows):
        return None
    a, b, word, decoded = rows[index // 2]
    function, expected = (("app::decode", decoded) if index % 2 else ("wire::word", word))
    root = f'mod app; mod wire; fn main() {{ println!("{{}}", {function}({a}, {b})); }}'
    with tempfile.TemporaryDirectory(prefix="segel-repair-witness-") as directory:
        work = Path(directory)
        build = agent.build(args, "rust-tools", work, sources, root)
        if build["status"]:
            return {"build": build}
        run = matched.pilot.invoke(matched.pilot.sandbox() + [
            "--ro-bind", str(work / "program"), "/candidate", "--", "/candidate"], timeout=5)
    try:
        actual = int(run["output"]) if run["status"] == 0 else None
    except ValueError:
        actual = None
    return {"build": build, "run": run, "feedback": {
        "function": function, "input": [a, b], "expected": expected, "actual": actual}}


def test_source(args, sources, rows):
    """Compile the candidate and apply the original scalar and independent stream checks."""
    development = project.native(args, "segel-source", sources, rows[:16])
    outcome = {"development": development}
    if not matched.pilot.passed(development):
        return outcome
    with tempfile.TemporaryDirectory(prefix="segel-repair-candidate-") as directory:
        work = Path(directory)
        build = agent.build(args, "segel-mcp", work, sources, agent.SEGEL_ROOT)
        outcome["build"] = build
        if build["status"] == 0:
            outcome["holdouts"] = [
                agent.oracle(work / "program", rows[16:]), agent.oracle(work / "program", []),
                agent.oracle(work / "program", rows[16:18], truncated=True)]
    return outcome


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("baseline-segel", "segel", "trace", "out"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    args = parser.parse_args()
    digest = lambda path: hashlib.sha256(path.read_bytes()).hexdigest()
    trace = json.loads(args.trace.read_text())
    if digest(args.baseline_segel) != trace["metadata"]["compiler_sha256"]:
        parser.error("the original trial compiler is required")
    if args.out.exists():
        parser.error("choose a new output path")
    rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parent.parent
    [source, bodies] = sorted((r for r in trace["results"] if r["task"] == "network_bias"
                              and r["repetition"] == 1 and r["lane"] in ("segel-source", "rust-body")),
                             key=lambda trial: trial["lane"], reverse=True)
    assert source["lane"] == "segel-source" and bodies["lane"] == "rust-body"
    candidate = project.decode_envelope(source["attempts"][0]["generation"]["text"])
    Rust = SimpleNamespace(rust=rust)
    feedback = []
    for attempt in bodies["attempts"]:
        inputs = project.decode_envelope(attempt["generation"]["text"])
        sources = project.source("rust-body", inputs)
        rows = bodies["cases"][:16]
        development = project.native(Rust, "rust-body", sources, rows)
        witness = rust_witness(Rust, sources, rows, development["validate"]["status"])
        feedback.append({"recorded_feedback": attempt["diagnostic"], "observed": witness,
                         "development": development})
    result = {
        "source_trace_sha256": digest(args.trace),
        "compilers": {"frozen": digest(args.baseline_segel), "contextual_result": digest(args.segel)},
        "segel_source": {name: test_source(SimpleNamespace(segel=compiler.resolve()), candidate, source["cases"])
                         for name, compiler in (("frozen", args.baseline_segel), ("contextual_result", args.segel))},
        "rust_body": feedback,
    }
    matched.save_report(args.out, result)


if __name__ == "__main__":
    main()
