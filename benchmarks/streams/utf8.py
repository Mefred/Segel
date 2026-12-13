#!/usr/bin/env python3
"""Compare the two streaming UTF-8 source forms and an idiomatic Rust control."""

import argparse
import json
import os
from pathlib import Path
import platform
import random
import statistics
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "application"))
from measure_headless import measure, sha


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("segel", "baseline", "output"):
        parser.add_argument(f"--{name}", required=True, type=lambda path: Path(path).resolve())
    parser.add_argument("--samples", type=int, default=16)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("at least one measured sample is required")
    os.sched_setaffinity(0, {args.cpu})
    current = HERE.parents[1] / "stdlib/utf8-check.sgproject"
    profiles = {"cranelift": ["--shared-ir"], "llvm": ["--backend=llvm"]}
    rustc = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip())
    report = {
        "compiler_sha256": sha(args.segel), "rustc_sha256": sha(rustc),
        "rustc": subprocess.check_output([rustc, "--version"], text=True).strip(),
        "kernel": platform.release(), "cpu": args.cpu, "samples": args.samples,
        "source_sha256": {label: [sha(path) for path in [
            manifest, manifest.parent / "utf8.sg", manifest.parent / "examples/utf8-check.sg",
        ]] for label, manifest in (("baseline", args.baseline), ("current", current))},
        "rust_source_sha256": sha(HERE / "utf8.rs"),
        "builds": {}, "workloads": {},
    }
    rng = random.Random(917742)
    with tempfile.TemporaryDirectory() as directory, tempfile.TemporaryFile() as stdin, tempfile.TemporaryFile() as stdout:
        staging = Path(directory)
        commands = {}
        for version, manifest in (("baseline", args.baseline), ("current", current)):
            for profile, flags in profiles.items():
                lane = f"{version}-{profile}"
                commands[lane] = [args.segel, "build", *flags, manifest, "-o", staging / lane]
        commands["rust"] = [rustc, "--edition=2024", "-O", "-C", "overflow-checks=yes",
                            HERE / "utf8.rs", "-o", staging / "rust"]
        for lane, command in commands.items():
            report["builds"][lane] = measure(command, stdin, stdout, 0)
            report["builds"][lane]["executable_bytes"] = command[-1].stat().st_size
            report["builds"][lane]["executable_sha256"] = sha(command[-1])
        boundary = b"a" * 1023
        checks = [(b"", 0), (boundary + "😀".encode(), 0),
                  (boundary + b"\xe0\x80", 1), (boundary + b"\xe2\x82", 2)]
        for lane in commands:
            for data, expected in checks:
                run = subprocess.run([staging / lane], input=data, capture_output=True, timeout=5)
                assert (run.returncode, run.stdout, run.stderr) == (expected, b"", b""), (lane, run)
        for name, payload in {
            "ascii": (b"bounded input is ordinary text\n" * 150_000),
            "mixed": ("Segel Δ é 😀\n".encode("utf-8") * 260_000),
        }.items():
            samples = {lane: [] for lane in commands}
            order = list(samples)
            stdin.seek(0)
            stdin.truncate()
            stdin.write(payload)
            stdin.flush()
            blocks = []
            for block in range(args.samples + 1):
                rng.shuffle(order)
                if block:
                    blocks.append(list(order))
                for lane in order:
                    result = measure([staging / lane], stdin, stdout, 0)
                    assert stdout.tell() == 0
                    if block:
                        samples[lane].append(result)
            report["workloads"][name] = {
                "input_bytes": len(payload), "blocks": blocks, "results": samples,
            }
            for lane, results in samples.items():
                median = statistics.median(row["wall_ns"] for row in results) / 1e6
                print(f"{name} {lane} {median:.2f} ms")
    args.output.write_text(json.dumps(report) + "\n")


if __name__ == "__main__":
    main()
