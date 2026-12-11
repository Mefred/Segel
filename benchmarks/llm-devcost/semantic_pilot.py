"""Evaluate compact semantic body construction with the five scalar task specifications."""

import argparse
import hashlib
import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import matched
import opencode_provider as provider

CONSTRUCTION = Path(__file__).resolve().parents[1] / "construction"
sys.path.insert(0, str(CONSTRUCTION))
SPEC = importlib.util.spec_from_file_location("construction_runner", CONSTRUCTION / "run.py")
graph = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(graph)

INTERFACE = graph.interface("solve", [("x", "i32"), ("y", "i32")])
REFERENCE = """Write only one prefix body. Use (return EXPRESSION),
(if CONDITION THEN_BODY ELSE_BODY), (let NAME i32 EXPRESSION NEXT_BODY), or
(fold ACC INDEX i32 INITIAL END UPDATE NEXT_BODY). A fold binds ACC to INITIAL,
then reassigns ACC to UPDATE once per INDEX in 0..END, then runs NEXT_BODY.
Expressions are decimal integers (including negatives), true, false, bindings,
or prefix binary operators (+ A B), (- A B), (* A B), (/ A B), (% A B),
(== A B), (!= A B), (< A B), (<= A B), (> A B), (>= A B), (&& A B), (|| A B).
Division and remainder truncate toward zero. An unrelated example returning
the smaller argument is (if (< x y) (return x) (return y))."""


def ir_cases(cases):
    return [{"args": [x, y], "expect": {"status": "return",
             "value": {"type": "i32", "value": expected}}} for x, y, expected in cases]


def trial(args, spec, cases):
    started = time.monotonic_ns()
    dev, hidden = ir_cases(cases[:16]), cases[16:]
    attempts = []
    with tempfile.TemporaryDirectory(prefix="segel-opencode-graph-") as directory, \
            graph.Session(graph.sandboxed_compiler(args)) as compiler:
        hosted = provider.Session(args.opencode, Path(directory), model=args.model)
        opened = compiler.send("apply", edits=[graph.node("declare", interface=INTERFACE)])
        assert opened["status"] == "ok"
        hole = compiler.send("context", function="solve", hole="body")["result"]["hole"]
        context = {"expected": hole["expected"], "bindings": hole["values"]}
        prompt = f"{spec}\n\n{REFERENCE}\n\nChecked context {graph.wired(context)}"
        if args.conditional_values:
            prompt += "\nA let initializer or return value may also be (if CONDITION THEN_VALUE ELSE_VALUE)."
        for _ in range(args.attempts):
            generation = hosted.generate(prompt, args.timeout, retries=0)
            record = {"prompt": prompt, "generation": generation}
            attempts.append(record)
            if not generation["ok"]:
                break
            output = matched.extract_code(generation["text"]).strip()
            record["output"] = output
            try:
                body = graph.parse(output, conditional_values=args.conditional_values)
            except ValueError as error:
                diagnostic = str(error)
            else:
                update = compiler.send("apply", edits=[graph.node("replace_body", function="solve", body=body)])
                if update["status"] != "ok":
                    diagnostic = graph.wired(update["error"])
                else:
                    tested = compiler.send("test_ir", function="solve", cases=dev, first_failure=True)
                    if tested.get("result", {}).get("passed"):
                        snapshot = compiler.send("snapshot")["result"]
                        snapshot = {**snapshot, "functions": [
                            *snapshot["functions"], *graph.test_functions(hidden, target="solve"),
                        ]}
                        record["native"] = graph.build_graph(args, snapshot)
                        break
                    witness = tested.get("result", {}).get("failure")
                    if witness:
                        diagnostic = graph.wired({"input": dev[witness["index"]],
                                                  "actual": witness["case"]["result"]})
                    else:
                        diagnostic = graph.wired(tested.get("error", tested))
            record["diagnostic"] = diagnostic
            prompt = "Repair the previous prefix body using this validation failure.\n" + diagnostic
    return {"wall_ms": (time.monotonic_ns() - started) / 1e6, "attempts": attempts,
            "solved": graph.pilot.passed(attempts[-1].get("native", {})), "compiler_exchange": compiler.log}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for path in ("segel", "opencode"):
        parser.add_argument(f"--{path}", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--model", choices=provider.MODELS, default=provider.MODEL)
    parser.add_argument("--timeout", type=int, default=90)
    parser.add_argument("--attempts", type=int, default=2)
    parser.add_argument("--tasks", type=int, default=5)
    parser.add_argument("--task", choices=[name for name, _, _ in matched.corpus(1729)])
    parser.add_argument("--conditional-values", action="store_true")
    parser.add_argument("--seed", type=int, default=1729)
    parser.add_argument("--controls-only", action="store_true")
    args = parser.parse_args()
    if not 1 <= args.tasks <= 5 or min(args.timeout, args.attempts) < 1:
        parser.error("require one to five tasks and positive time and attempt limits")
    args.build_timeout, args.build_cpu = 30, 20
    control = {"format": 1, "functions": [graph.function(INTERFACE, graph.parse(
        "(let a i32 -2 (fold acc i i32 x y (+ acc a) (return acc)))")),
        *graph.test_functions([(2, 5, -8), (-9, 0, -9)], target="solve")]}
    report = {"workflow": "segel-prefix-graph", "model": args.model,
              "opencode_version": subprocess.check_output([args.opencode, "--version"], text=True).strip(),
              "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(), "case_seed": args.seed,
              "attempt_limit": args.attempts, "timeout_seconds": args.timeout,
              "conditional_values": args.conditional_values,
              "control": graph.build_graph(args, control), "results": []}
    matched.save_report(args.out, report)
    if not graph.pilot.passed(report["control"]):
        raise SystemExit(f"graph control failed: {report['control']}")
    if args.controls_only:
        return
    tasks = [task for task in matched.corpus(args.seed) if args.task in (None, task[0])]
    for name, spec, cases in tasks[:args.tasks]:
        row = {"task": name, "cases": cases, **trial(args, spec, cases)}
        report["results"].append(row)
        failure = row["attempts"][-1]["generation"]["failure"]
        if failure:
            report["stopped"] = failure
        matched.save_report(args.out, report)
        if failure:
            return


if __name__ == "__main__":
    main()
