"""Measure a bounded caller-and-callee island on the packet table."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import shlex
import shutil
import statistics
import subprocess
import tempfile
import time

import run as packet


def island(compiler, source):
    start = time.perf_counter_ns()
    wire = subprocess.check_output([compiler, "emit-ir", "--json", source])
    functions = [entry["function"] for entry in json.loads(wire)["functions"]]
    terms = [[instruction for block in entry["blocks"] for instruction in block["instructions"]]
             for entry in functions]
    callees = [{inst["function"] for inst in instructions if inst["op"] in ("call", "call_into")}
               for instructions in terms]
    root = next(index for index, fn in enumerate(functions) if fn["name"] == "run")
    callers = [index for index, calls in enumerate(callees) if root in calls and index != root]
    nearby = list(callees[root] - {root})
    if len(callers) == 1:
        nearby.extend(callers)
    selected = [root]
    remaining = 256 - len(terms[root])
    for index in sorted(set(nearby)):
        if len(selected) >= 4:
            break
        if len(terms[index]) <= min(remaining, 96):
            selected.append(index)
            remaining -= len(terms[index])
    return {"functions": [functions[i]["name"] for i in selected], "module_functions": len(functions),
            "instructions": 256 - remaining, "instruction_budget": 256, "function_budget": 4,
            "wire_bytes": len(wire), "wall_ns": time.perf_counter_ns() - start}


def run(args, directory):
    text = (packet.HERE / "main.sg").read_text()
    oracle = packet.oracle()
    assert all(", ".join(map(str, oracle[field])) in text for field in ("totals", "priorities"))
    assert str(oracle["accepted"]) in text
    text += "".join(f"fn unrelated_{index}(x: u32) -> u32 = x ^ {index};\n"
                    for index in range(args.unrelated))
    source = directory / "packet.sg"
    source.write_text(text)
    plan = island(args.segel, source)
    assert len(plan["functions"]) < plan["module_functions"]
    clang = shutil.which("clang")
    if not clang:
        raise SystemExit("Clang is required")
    wrapper, size = directory / "clang", directory / "llvm-bytes"
    wrapper.write_text("#!/bin/sh\n"
                       'for arg do\n  case "$arg" in *.ll) wc -c < "$arg" >> "$SEGEL_LLVM_BYTES";; esac\ndone\n'
                       f'exec {shlex.quote(clang)} "$@"\n')
    wrapper.chmod(0o755)
    env = dict(os.environ, PATH=f"{directory}:{os.environ['PATH']}", SEGEL_LLVM_BYTES=str(size))
    lanes = {"legacy": [], "shared": ["--shared-ir"], "llvm": ["--backend=llvm"],
             "selected": ["--backend-fn=run:llvm", "--backend-fn=decode:llvm"],
             "adjacent": [f"--backend-fn={name}:llvm" for name in plan["functions"]]}
    if args.integrated:
        lanes["integrated"] = ["--llvm-island=run"]
    rows = {name: [] for name in lanes}
    hashes = {}
    order, rng, counters = list(lanes), random.Random(3219), {}
    with tempfile.TemporaryFile() as log:
        for block in range(args.samples + 1):
            rng.shuffle(order)
            for name in order:
                executable = directory / name
                size.unlink(missing_ok=True)
                build = packet.scalar.invoke([args.segel, "build", *lanes[name], source, "-o", executable],
                                             env, log)
                runtime = packet.scalar.invoke([executable], env, log)
                digest = hashlib.sha256(executable.read_bytes()).hexdigest()
                assert hashes.setdefault(name, digest) == digest, f"build changed for {name}"
                if not block:
                    measurement = subprocess.run(["perf", "stat", "-x,", "-e", "instructions:u,cycles:u",
                                                  "--", executable], capture_output=True, text=True)
                    counters[name] = {"status": measurement.returncode, "output": measurement.stderr}
                else:
                    rows[name].append({"build": build, "run": runtime,
                                       "elf_bytes": executable.stat().st_size,
                                       "llvm_bytes": sum(map(int, size.read_text().splitlines())) if size.exists() else 0})
    for name, entries in rows.items():
        print(name, [round(statistics.median(row[key]["wall_ns"] for row in entries) / 1e6, 3)
                     for key in ("build", "run")], entries[0]["llvm_bytes"])
    return {"compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
            "source_sha256": hashlib.sha256(text.encode()).hexdigest(), "platform": platform.platform(),
            "cpu": args.cpu, "plan": plan, "lanes": lanes, "expected": oracle, "samples": rows, "perf": counters,
            "executable_sha256": hashes}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--samples", type=int, default=12)
    parser.add_argument("--integrated", action="store_true")
    parser.add_argument("--unrelated", type=int, default=512)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    args = parser.parse_args()
    if args.samples <= 0 or args.unrelated <= 0:
        parser.error("sample and unrelated function counts must be positive")
    os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory(prefix="segel-packet-islands-") as directory:
        report = run(args, Path(directory))
    args.out.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
