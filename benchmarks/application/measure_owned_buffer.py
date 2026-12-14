#!/usr/bin/env python3
"""Compare the same initialized slice workload with scoped and transferable storage."""

import argparse
import json
import os
import random
import statistics
import tempfile
from pathlib import Path

import measure_headless as controls


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--trials", type=int, default=30)
    options = parser.parse_args()
    compiler = options.compiler.resolve(strict=True)
    cpu = options.cpu
    os.sched_setaffinity(0, {cpu})
    trials = options.trials
    rng = random.Random(72114)
    expected = sum(i + j for i in range(2000) for j in range(128))
    template = '''fn fill(data: &mut [u32], seed: u32) -> u64 {
    var sum = 0u64;
    for j in 0usize..data.len {
        data[j] = seed + j as u32;
        sum += data[j] as u64;
    }
    return sum;
}
pub fn main() -> i32 {
    var sum = 0u64;
    for i in 0usize..2000 {
ALLOCATION
    }
    assert(sum == EXPECTED);
    return 0;
}
'''
    sources = [
        template.replace(
            "ALLOCATION",
            "        with core::alloc<u32>(128) as data { sum += fill(data, i as u32); }",
        ),
        template.replace("ALLOCATION", """        with core::box<[u32]>(128) as data {
            with &mut data as view { sum += fill(view, i as u32); }
        }"""),
    ]
    sources = [source.replace("EXPECTED", str(expected)) for source in sources]
    results = {
        "lanes": ["scoped", "owned"],
        "cpu": cpu,
        "seed": 72114,
        "trials": trials,
        "compiler_sha256": controls.sha(compiler),
        "source": sources,
        "results": {},
    }
    with (
        tempfile.TemporaryDirectory() as tmp,
        tempfile.TemporaryFile() as stdin,
        tempfile.TemporaryFile() as stdout,
    ):
        inputs = [Path(tmp) / f"{lane}.sg" for lane in results["lanes"]]
        binaries = [Path(tmp) / lane for lane in results["lanes"]]
        for source, path in zip(sources, inputs):
            path.write_text(source)
        for mode in ["--shared-ir", "--backend=llvm"]:
            builds, runs = [[], []], [[], []]
            orders = []

            def build(i):
                argv = [compiler, "build", mode, inputs[i], "-o", binaries[i]]
                return controls.measure(argv, stdin, stdout, 0)

            def run(i):
                return controls.measure([binaries[i]], stdin, stdout, 0)

            for i in range(2):
                build(i)
                run(i)
            for _ in range(trials):
                order = [0, 1]
                rng.shuffle(order)
                orders.append(order)
                for i in order:
                    builds[i].append(build(i))
                for i in reversed(order):
                    runs[i].append(run(i))
            results["results"][mode] = {
                "orders": orders,
                "builds": builds,
                "runs": runs,
                "binary_bytes": [path.stat().st_size for path in binaries],
                "binary_sha256": [controls.sha(path) for path in binaries],
                "median_build_ms": [
                    statistics.median(sample["wall_ns"] for sample in lane) / 1e6
                    for lane in builds
                ],
                "median_run_ms": [
                    statistics.median(sample["wall_ns"] for sample in lane) / 1e6
                    for lane in runs
                ],
            }
    print(json.dumps(results, separators=(",", ":")))


if __name__ == "__main__":
    main()
