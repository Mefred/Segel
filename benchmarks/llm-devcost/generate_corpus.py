"""Generate and independently check systems examples for a training-only extension."""

import argparse
import hashlib
import json
from pathlib import Path
import random
import tempfile
import time

import matched
import opencode_provider as provider

TASKS = {
    "owned_bytes": (
        "x and y are bytes supplied as i32. Use with core::alloc(2) as buffer { ... } "
        "to own two bytes. Assign the first and second bytes using x as u8 and y as u8. "
        "Read them back and return three times the first plus the second, as i32.",
        "core::alloc(", lambda x, y: 3*x+y, (0, 255),
    ),
    "disjoint_views": (
        "x and y are bytes supplied as i32. Create a mutable fixed byte array of length 4. "
        "Use with core::split_at_mut(&mut bytes, 2) as (left, right) { ... } to obtain disjoint views. "
        "Write x to index 1 of the left view and y to index 0 of the right view. "
        "After the scope, read the underlying bytes at those two locations and return x + 2*y.",
        "core::split_at_mut(", lambda x, y: x+2*y, (0, 255),
    ),
    "optional_difference": (
        "x and y are i32 values in [-128,127]. Write a helper returning Option<i32>. "
        "The helper returns .None when x is less than y and .Some(x-y) otherwise. "
        "In solve, use match (helper(x, y)) { .Some(value) => value, .None => -1, } "
        "to convert that result to an integer.",
        "Option<i32>", lambda x, y: x-y if x >= y else -1, (-128, 127),
    ),
}


def case_set(name, seed):
    _, _, oracle, interval = TASKS[name]
    low, high = interval
    rng = random.Random(seed)
    pairs = [(low, high), (high, low), (low, low), (high, high), (0, 0)]
    pairs.extend((rng.randint(low, high), rng.randint(low, high)) for _ in range(24))
    return [(x, y, oracle(x, y)) for x, y in dict.fromkeys(pairs)]


def validate(args, candidate, cases):
    driver = matched.scalar_driver("segel", candidate, cases)
    with tempfile.TemporaryDirectory(prefix="segel-corpus-model-") as location:
        directory = Path(location)
        (directory / "sample.sg").write_text(driver)
        argv = matched.pilot.sandbox() + ["--ro-bind", location, "/work", "--chdir", "/work",
                "--ro-bind", str(args.segel), "/segel", "--", "/segel", "eval", "sample.sg"]
        reference = matched.pilot.invoke(argv, timeout=30, cpu_seconds=20)
    evidence = {"reference": reference}
    if reference["status"] != 0 or reference["output"].strip() != "0":
        return evidence, reference["output"] or f"reference status {reference['status']}"
    for name, flags in (("established", ()), ("shared", ("--shared-ir",)), ("llvm", ("--backend=llvm",))):
        native = matched.pilot.build_and_test(args, "segel", driver, segel_flags=flags)
        evidence[name] = native
        if not matched.pilot.passed(native):
            stage = native.get("validate", native["build"])
            return evidence, stage["output"] or f"{name} status {stage['status']}"
    return evidence, None


def trial(args, name, cases):
    task, required, _, _ = TASKS[name]
    prompt = (
        "Return only Segel source defining fn solve(x: i32, y: i32) -> i32 and any helpers. Omit main.\n"
        "Segel uses var for mutable bindings, semicolons after statements, parentheses around if and "
        "while conditions, and explicit return in a block. Reference the typed pattern in the task.\n\n" + task
    )
    attempts = []
    with tempfile.TemporaryDirectory(prefix="segel-corpus-generation-") as directory:
        model = provider.Session(args.opencode, Path(directory))
        for attempt in range(args.attempts):
            generated = model.generate(prompt, args.timeout, retries=0)
            row = {"attempt": attempt + 1, "prompt": prompt, "generation": generated}
            attempts.append(row)
            if not generated["ok"]:
                break
            code = matched.extract_code(generated["text"]).strip()
            row["candidate"] = code
            if required not in code:
                row["diagnostic"] = f"Required Segel construct {required} is absent."
            else:
                row["validation"], row["diagnostic"] = validate(args, code, cases)
                if row["diagnostic"] is None:
                    return {"id": name, "cases": cases, "attempts": attempts, "accepted": True}
            prompt = "Repair the previous candidate.\n" + row["diagnostic"]
    return {"id": name, "cases": cases, "attempts": attempts, "accepted": False}


def training_rows(report):
    for row in report["results"]:
        if row["accepted"]:
            attempts = row["attempts"]
            yield {"id": "glm_" + row["id"], "kind": "generated_source",
                   "task": TASKS[row["id"]][0], "source": attempts[-1]["candidate"],
                   "cases": row["cases"], "verified_by": list(attempts[-1]["validation"]),
                   "repairs": [{"source": attempt["candidate"], "diagnostic": attempt["diagnostic"]}
                               for attempt in attempts[:-1] if "candidate" in attempt]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("segel", "opencode"):
        parser.add_argument(f"--{name}", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--dataset", type=Path, help="write accepted training records as JSON Lines")
    parser.add_argument("--attempts", type=int, default=2)
    parser.add_argument("--timeout", type=int, default=90)
    args = parser.parse_args()
    if min(args.attempts, args.timeout) <= 0:
        parser.error("attempts and timeout must be positive")
    args.rust = args.goose = args.zig = None
    report = {"split": "training-extension", "model": provider.MODEL,
              "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
              "time_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "results": []}
    for name in TASKS:
        row = trial(args, name, case_set(name, 103021))
        report["results"].append(row)
        matched.save_report(args.out, report)
        if not row["attempts"][-1]["generation"]["ok"]:
            break
    if args.dataset:
        args.dataset.write_text("".join(json.dumps(row, sort_keys=True) + "\n"
                                       for row in training_rows(report)))


if __name__ == "__main__":
    main()
