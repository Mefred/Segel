"""Measure in-process native object reuse across checked project edits."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import statistics
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "construction"))
from run import Session


def cpu_ticks(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()
    return sum(map(int, fields[11:15]))


def exercise(args, root, order):
    target = root / "candidate"
    command = [args.segel, "session", root / "project.sgproject", "--native-output", target]
    with Session(command, revision_key="version", record=False) as session:
        session.revision = 1

        def edit(function, body):
            reply = session.send("replace_body", function=function, body=body)
            assert reply["status"] == "ok" and reply["valid"], reply

        def build(hits, expected, **options):
            before = cpu_ticks(session.process.pid)
            started = time.monotonic_ns()
            reply = session.send("build_native", llvm_island="hot::run", **options)
            elapsed = time.monotonic_ns() - started
            used = cpu_ticks(session.process.pid) - before
            assert reply["status"] == "ok" and reply["llvm_object_hits"] == hits, reply
            result = subprocess.run([target], capture_output=True, check=False, timeout=5)
            assert result.returncode == expected and not (result.stdout or result.stderr), result
            return {"build_ns": elapsed, "process_tree_cpu_ticks": used,
                    "hits": hits, "result": expected,
                    "elf_bytes": target.stat().st_size,
                    "sha256": hashlib.sha256(target.read_bytes()).hexdigest()}

        rows = {"initial": build(0, 10)}
        for stage in order:
            match stage:
                case "no-op":
                    rows[stage] = build(1, 10)
                case "outside island":
                    edit("tail::cold", "= 9;")
                    rows[stage] = build(1, 16)
                    edit("tail::cold", "= 3;")
                case "inside island":
                    edit("hot::helper", "= x + 4;")
                    rows[stage] = build(0, 12)
                    edit("hot::helper", "= x + 2;")
                    assert build(0, 10)["sha256"] == rows["initial"]["sha256"]
                case "change profile":
                    rows[stage] = build(0, 10, no_opt=True)
                    assert build(1, 10)["sha256"] == rows["initial"]["sha256"]
    assert rows["initial"]["sha256"] == rows["no-op"]["sha256"]
    return {"order": order, "stages": rows}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=lambda p: Path(p).resolve())
    parser.add_argument("--samples", type=int, default=12)
    parser.add_argument("--unrelated", type=int, default=512)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    args = parser.parse_args()
    if min(args.samples, args.unrelated) < 1:
        parser.error("sample and unrelated function counts must be positive")
    os.sched_setaffinity(0, {args.cpu})
    modules = {
        "app": "use hot::run; use tail::cold; fn main() -> i32 = run(5) + cold();",
        "hot": "fn helper(x: i32) -> i32 = x + 2; pub fn run(x: i32) -> i32 = helper(x);",
        "tail": "pub fn cold() -> i32 = 3;\n" + "".join(
            f"fn unrelated_{i}(x: u32) -> u32 = x ^ {i};\n" for i in range(args.unrelated)),
    }
    rng = random.Random(91293)
    with tempfile.TemporaryDirectory(prefix="segel-cache-") as directory:
        root = Path(directory)
        for name, source in modules.items():
            (root / f"{name}.sg").write_text(source)
        (root / "project.sgproject").write_text(json.dumps(
            {"format": 1, "root": "app", "modules": [
                {"name": name, "path": f"{name}.sg"} for name in modules]}))
        order = ["no-op", "outside island", "inside island", "change profile"]
        exercise(args, root, order)
        rows = []
        for _ in range(args.samples):
            rng.shuffle(order)
            rows.append(exercise(args, root, list(order)))
    report = {
        "platform": platform.platform(), "cpu": args.cpu,
        "cpu_ticks_per_second": os.sysconf("SC_CLK_TCK"),
        "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
        "clang": subprocess.check_output(["clang", "--version"], text=True).splitlines()[0],
        "unrelated_functions": args.unrelated, "module_sha256": {
            name: hashlib.sha256(source.encode()).hexdigest() for name, source in modules.items()},
        "samples": rows,
    }
    args.out.write_text(json.dumps(report, indent=2) + "\n")
    for stage in ["initial", *order]:
        print(stage, round(statistics.median(row["stages"][stage]["build_ns"] for row in rows) / 1e6, 3))


if __name__ == "__main__":
    main()
