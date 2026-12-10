"""Compare local model repair workflows against matched hidden scalar tests."""

import argparse
import hashlib
import json
from pathlib import Path
import platform
import random
import subprocess
import tempfile
import time
from urllib.parse import urlparse

from run import SEGEL_SYNTAX_REF, extract_code, ollama_generate, run

HEADER = "fn solve(x: i32, y: i32) -> i32 "
WORKFLOWS = ("segel-source", "segel-session", "rust", "c", "cpp")


def corpus(seed):
    tasks = [
        ("clamped_sum", "Return the sum of x and y clamped to [-25, 25]. Both inputs are in [-500, 500].",
         lambda x, y: max(-25, min(25, x + y)), (-500, 500), (-500, 500), [(-25, 0), (25, 0), (0, 0)]),
        ("normalized_remainder", "Return the unique remainder r in [0, y) with x - r divisible by y. x is in [-500, 500], y is in [1, 29].",
         lambda x, y: x % y, (-500, 500), (1, 29), [(-29, 29), (-1, 7), (0, 1)]),
        ("decimal_digit", "Return the y-th decimal digit of x, counting the units digit as zero. Missing digits are zero. x is in [0, 1000000], y in [0, 6].",
         lambda x, y: (x // (10**y)) % 10, (0, 1000000), (0, 6), [(1000000, 6), (123, 4), (9, 0)]),
        ("integer_intersection", "Return the number of integers shared by the closed intervals [x, x+12] and [y, y+4]. x and y are in [-500, 500].",
         lambda x, y: max(0, min(x + 12, y + 4) - max(x, y) + 1), (-500, 500), (-500, 500), [(0, 12), (0, 13), (0, -4), (0, 0)]),
        ("centered_distance", "Return the distance from x to the nearest multiple of y. x is in [0, 10000], y is in [1, 100].",
         lambda x, y: min(x % y, y - x % y), (0, 10000), (1, 100), [(5, 3), (14, 7), (16, 32)]),
    ]
    rng = random.Random(seed)
    for name, spec, oracle, xs, ys, edges in tasks:
        pairs = [*edges, *((rng.randint(*xs), rng.randint(*ys)) for _ in range(48))]
        yield name, spec, [(x, y, oracle(x, y)) for x, y in pairs]


def prompt_for(workflow, spec, prior, context="full"):
    if workflow.startswith("segel"):
        if context == "focused":
            example = """{
    if (x < y) { return x; }
    return y;
}"""
            if workflow == "segel-source":
                example = HEADER.replace("solve", "smaller") + example
            reference = (
                "Segel uses explicit return statements with semicolons, and parentheses around "
                "conditions. Use let for immutable locals and var for mutable locals. Operators "
                "+, -, *, /, %, < and > use their ordinary signed-integer meaning. "
                "Follow this exact shape for the answer (this is an unrelated example):\n"
                + example
            )
            if workflow == "segel-session":
                output = "Return a Segel block beginning with { and ending with }. Omit the function header and Markdown."
            else:
                output = f"Return only a Segel function beginning with `{HEADER}{{` and ending with `}}`. Use a block body, omit main and Markdown."
        else:
            reference = SEGEL_SYNTAX_REF
            output = ("Return only the body for `fn solve(x: i32, y: i32) -> i32`, including braces or an equals expression and trailing semicolon."
                      if workflow == "segel-session"
                      else f"Return only the complete function `{HEADER.strip()}` and any helpers. Omit main.")
    elif workflow == "rust":
        reference = "Stable Rust, edition 2024. Signed integers use i32. Overflow checks are enabled."
        output = "Return only Rust code defining `fn solve(x: i32, y: i32) -> i32`. Omit main."
    else:
        reference = "Two signed 32-bit integers. Undefined behaviour checks are enabled."
        output = "Return only code defining `int32_t solve(int32_t x, int32_t y)`. The harness supplies <stdint.h> and main."
    prompt = f"{output}\n\nTask\n{spec}\n\nReference\n{reference}\n"
    if prior is not None:
        prompt += f"\nPrevious code\n{prior['output']}\n\nValidation failure\n{prior['diagnostic']}\nRepair the previous code.\n"
    return prompt


def request(session, payload):
    wire = json.dumps({"protocol": 1, **payload}, separators=(",", ":")) + "\n"
    start = time.perf_counter_ns()
    session.stdin.write(wire)
    session.stdin.flush()
    reply = session.stdout.readline()
    return {"wall_ms": (time.perf_counter_ns() - start)/1e6,
            "input_bytes": len(wire.encode()), "output_bytes": len(reply.encode()),
            "reply": json.loads(reply)}


def native(workflow, segel, directory, source, cases):
    executable = directory / "program"
    file = directory / ("candidate.sg" if workflow.startswith("segel") else {
        "rust": "candidate.rs", "c": "candidate.c", "cpp": "candidate.cpp",
    }[workflow])
    if workflow.startswith("segel"):
        assertions = "".join(f"assert(solve({x}, {y}) == {expect});\n" for x, y, expect in cases)
        file.write_text(f"{source}\npub fn main() -> i32 {{\n{assertions} return 0;\n}}\n")
        command = [segel, "build", str(file), "-o", str(executable)]
    elif workflow == "rust":
        assertions = "".join(f"assert_eq!(solve({x}, {y}), {expect});\n" for x, y, expect in cases)
        file.write_text(f"{source}\nfn main() {{\n{assertions}}}\n")
        command = ["rustc", "--edition=2024", "-C", "overflow-checks=yes", "-O", str(file), "-o", str(executable)]
    else:
        assertions = "".join(f"assert(solve({x}, {y}) == {expect});\n" for x, y, expect in cases)
        file.write_text(f"#include <stdint.h>\n#include <assert.h>\n{source}\nint main(void) {{\n{assertions} return 0;\n}}\n")
        command = ["gcc" if workflow == "c" else "g++", "-O2", "-fsanitize=undefined",
                   "-fno-sanitize-recover=all", str(file), "-o", str(executable)]
    build = run(command, directory, timeout=10)
    execution = run([str(executable)], directory, timeout=5) if build["rc"] == 0 else None
    size = executable.stat().st_size if execution is not None else None
    return {"build": build, "run": execution, "executable_bytes": size}


def trial(args, workflow, spec, cases, trial_seed):
    started = time.perf_counter_ns()
    records = []
    previous = None
    template = HEADER + "= 0;"
    current = template
    revision = 0
    development, held_out = cases[:16], cases[16:]
    with tempfile.TemporaryDirectory(prefix="segel-matched-") as work:
        directory = Path(work)
        session = None
        initial = None
        if workflow == "segel-session":
            session = subprocess.Popen([args.segel, "session"], stdin=subprocess.PIPE,
                                       stdout=subprocess.PIPE, text=True)
            initial = request(session, {"op": "open", "source": template})
            revision = initial["reply"]["version"]
        try:
            for attempt in range(1, args.attempts + 1):
                prompt = prompt_for(workflow, spec, previous, args.context)
                result = ollama_generate(args.base_url, args.model, prompt, {
                    "temperature": args.temperature, "seed": trial_seed, "num_predict": 384,
                }, args.timeout)
                record = {"attempt": attempt, "prompt": prompt, "generation": result}
                records.append(record)
                if not result["ok"]:
                    record["diagnostic"] = result["error"]
                    continue
                output = extract_code(result["text"]).strip()
                record["output"] = output
                source = output
                if session is not None:
                    source = HEADER + output
                    edit = request(session, {"op": "edit", "version": revision, "edits": [{
                        "start": len(HEADER), "end": len(current.encode()),
                        "expected": current[len(HEADER):], "replacement": output,
                    }]})
                    record["edit"] = edit
                    reply = edit["reply"]
                    if reply["status"] != "ok" or not reply["valid"]:
                        record["diagnostic"] = str(reply.get("candidate_diagnostic", reply))
                        previous = record
                        continue
                    revision = reply["version"]
                    current = source
                    tests = request(session, {"op": "test_ir", "version": revision,
                        "function": "solve", "cases": [{
                            "args": [x, y],
                            "expect": {"status": "return", "value": {"type": "i32", "value": want}},
                        } for x, y, want in development]})
                    record["interpreted"] = tests
                    if not tests["reply"].get("passed"):
                        outcomes = tests["reply"].get("cases", [])
                        failure = next(((idx, outcome) for idx, outcome in enumerate(outcomes)
                                        if not outcome.get("matched")), None)
                        if failure:
                            idx, outcome = failure
                            x, y, want = development[idx]
                            record["diagnostic"] = f"solve({x}, {y}) should return {want}. Got {outcome['result']}."
                        else:
                            record["diagnostic"] = str(tests["reply"])
                        previous = record
                        continue
                if session is None:
                    validated = native(workflow, args.segel, directory, source, development)
                    record["development_native"] = validated
                    stage = validated["run"] or validated["build"]
                else:
                    stage = {"rc": 0}
                if stage["rc"] == 0:
                    final = native(workflow, args.segel, directory, source, held_out)
                    record["held_out_native"] = final
                    record["passed"] = (final["run"] or final["build"])["rc"] == 0
                    break
                diagnostic = stage["stderr"]
                if validated["run"] and workflow.startswith("segel") and "SGL1" in diagnostic:
                    # The driver stops at the first failed assertion.
                    diagnostic = "A held-out execution check trapped."
                record["diagnostic"] = diagnostic or f"exit status {stage['rc']}"
                previous = record
        finally:
            if session is not None:
                session.stdin.close()
                session.stdout.close()
                session.wait(timeout=10)
    return {
        "wall_ms": (time.perf_counter_ns() - started) / 1e6,
        "solved": bool(records and records[-1].get("passed")),
        "attempts": records, "session_open": initial,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", type=lambda p: str(Path(p).resolve(strict=True)), required=True)
    parser.add_argument("--model", default="qwen2.5-coder:3b")
    parser.add_argument("--base-url", default="http://127.0.0.1:11434")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--workflow", nargs="+", choices=WORKFLOWS, default=WORKFLOWS)
    parser.add_argument("--context", choices=("full", "focused"), default="full")
    parser.add_argument("--tasks", type=int, default=5)
    parser.add_argument("--trials", type=int, default=2)
    parser.add_argument("--attempts", type=int, default=3)
    parser.add_argument("--seed", type=int, default=1729)
    parser.add_argument("--temperature", type=float, default=0.15)
    parser.add_argument("--timeout", type=int, default=120)
    args = parser.parse_args()
    url = urlparse(args.base_url)
    if url.scheme != "http" or url.hostname not in ("127.0.0.1", "::1", "localhost"):
        parser.error("use an HTTP endpoint on the local Ollama server")
    if min(args.tasks, args.trials, args.attempts, args.timeout) < 1:
        parser.error("task, trial, attempt and timeout limits must be positive")
    metadata = {
        "model": args.model, "base_url": args.base_url, "platform": platform.platform(),
        "compiler_sha256": hashlib.sha256(Path(args.segel).read_bytes()).hexdigest(),
        "seed": args.seed, "temperature": args.temperature, "attempt_limit": args.attempts,
        "context": args.context,
        "trial_limit": args.trials, "timeout_seconds": args.timeout,
        "toolchains": {name: subprocess.check_output([name, "--version"], text=True).splitlines()[0]
                       for name in ("rustc", "gcc", "g++", "ollama")},
    }
    results = []
    order = random.Random(args.seed)
    for name, spec, cases in list(corpus(args.seed))[:args.tasks]:
        for repetition in range(args.trials):
            workflows = list(args.workflow)
            order.shuffle(workflows)
            for workflow in workflows:
                measured = trial(args, workflow, spec, cases, args.seed + repetition)
                results.append({"task": name, "spec": spec, "cases": cases, "workflow": workflow,
                                "repetition": repetition, **measured})
                print(f"{name}/{workflow}/{repetition}: {measured['solved']} in {len(measured['attempts'])} attempts", flush=True)
                args.out.write_text(json.dumps({"metadata": metadata, "results": results}, indent=2) + "\n")


if __name__ == "__main__":
    main()
