#!/usr/bin/env python3
"""Measure paired headless Segel builds and verify their executable behavior."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import statistics
import subprocess
import tempfile
import time


ROOT = Path(__file__).resolve().parents[2]


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def measure(argv, stdin, stdout, expected):
    stdin.seek(0)
    stdout.seek(0)
    stdout.truncate()
    before = time.perf_counter_ns()
    pid = os.posix_spawn(argv[0], argv, os.environ, file_actions=[
        (os.POSIX_SPAWN_DUP2, stdin.fileno(), 0),
        (os.POSIX_SPAWN_DUP2, stdout.fileno(), 1),
    ])
    _, status, usage = os.wait4(pid, 0)
    wall_ns = time.perf_counter_ns() - before
    assert os.waitstatus_to_exitcode(status) == expected, (argv, status)
    return {
        "wall_ns": wall_ns, "cpu_us": round((usage.ru_stime + usage.ru_utime) * 1e6),
        "max_rss_kib": usage.ru_maxrss,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("current", type=Path)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--trials", type=int, default=30)
    parser.add_argument("--reachability", action="store_true",
                        help="measure shared builds with unused library functions")
    args = parser.parse_args()
    compilers = [path.resolve(strict=True) for path in [args.baseline, args.current]]
    if sha(compilers[0]) == sha(compilers[1]):
        parser.error("supply two distinct compiler builds")
    os.sched_setaffinity(0, {args.cpu})
    order_rng = random.Random(813_002)
    report = {
        "cpu": args.cpu, "host": platform.machine(), "kernel": platform.release(),
        "trials": args.trials, "compiler_sha256": list(map(sha, compilers)), "workloads": {},
    }
    workloads = [
        ("scalar", "examples/frame.sg", b"", 0, b""),
        ("stdio", "examples/stream-project/project.sgproject", b"Segel\n", 0, b"SEGEL\n"),
    ]
    flags = ["--shared-ir"] if args.reachability else []
    if args.reachability:
        workloads = workloads[:1] + [
            ("text-buffer", "stdlib/text-buffer.sgproject", b"", 0, "café.\n".encode()),
            ("library-1000", "generated-library.sg", b"", 0, b""),
        ]
        report["build_flags"] = flags
    for name, source, input_bytes, exit_status, output_bytes in workloads:
        with (
            tempfile.TemporaryDirectory() as tmp,
            tempfile.TemporaryFile() as stdin,
            tempfile.TemporaryFile() as stdout,
        ):
            binaries = [Path(tmp) / lane for lane in ["baseline", "current"]]
            source_path = ROOT / source
            if name == "library-1000":
                source_path = Path(tmp) / source
                source_path.write_text("pub fn main() -> i32 = helper_0(0);\n" + "".join(
                    f"pub fn helper_{index}(x: i32) -> i32 = x + {index};\n"
                    for index in range(1_001)
                ))
            peak = Path(tmp) / "peak-rss"
            subprocess.run(["cc", "-O2", ROOT / "benchmarks/tools/peak-rss.c", "-o", peak],
                           check=True)
            stdin.write(input_bytes)
            stdin.flush()

            def build(lane):
                return measure([compilers[lane], "build", *flags, source_path, "-o", binaries[lane]],
                               stdin, stdout, 0)

            def execute(lane):
                sample = measure([binaries[lane]], stdin, stdout, exit_status)
                stdout.seek(0)
                assert stdout.read() == output_bytes
                return sample

            for lane in range(2):
                build(lane)
                execute(lane)
            builds, startups = [[], []], [[], []]
            orders = []
            for _ in range(args.trials):
                order = [0, 1]
                order_rng.shuffle(order)
                orders.append(order)
                for lane in order:
                    builds[lane].append(build(lane))
                    startups[lane].append(execute(lane))
            hashes = list(map(sha, binaries))
            if not args.reachability or name == "scalar":
                assert hashes[0] == hashes[1], hashes
            peak_rss = []
            for binary in binaries:
                peaks = []
                for _ in range(8):
                    result = subprocess.run([peak, binary], input=input_bytes, capture_output=True,
                                            timeout=5, check=True)
                    assert result.stderr == output_bytes
                    peaks.append(int(result.stdout))
                peak_rss.append(peaks)
            report["workloads"][name] = {
                "source": source, "executable_sha256": hashes,
                "bytes": [p.stat().st_size for p in binaries], "orders": orders,
                "builds": builds, "startups": startups,
                "build_wall_median_ms": [
                    statistics.median(s["wall_ns"] for s in lane) / 1e6 for lane in builds],
                "startup_wall_median_us": [
                    statistics.median(s["wall_ns"] for s in lane) / 1e3 for lane in startups],
                "startup_vm_hwm_kib": peak_rss,
            }
    print(json.dumps(report))


if __name__ == "__main__":
    main()
