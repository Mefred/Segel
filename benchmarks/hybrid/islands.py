"""Measure the LLVM input generated for a small island in a large project."""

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
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "scalar"))
from run import cpu_state, invoke


def source_text(functions, private_helper):
    if private_helper:
        code = """
fn seed(n: u64) -> u64 = n + 1;
fn scale(n: u64) -> u64 = n * 3;
fn kernel(n: u64) -> u64 = scale(seed(n));
pub fn main() -> i32 { assert(kernel(13) == 42); return 0; }
"""
    else:
        code = """
fn seed(n: u64) -> u64 = n + 1;
fn kernel(n: u64) -> u64 = seed(n) * 3;
pub fn main() -> i32 { assert(kernel(13) == 42); return 0; }
"""
    return code + "".join(f"fn auxiliary_{i}(n: u64) -> u64 = n ^ {i};\n"
                          for i in range(functions - 3 - private_helper))


def compare(args, directory, functions, clang):
    source = directory / "test.sg"
    text = source_text(functions, args.private_helper)
    source.write_text(text)
    binary = directory / "compiled"
    report = directory / "llvm-size"
    wrapper = directory / "clang"
    wrapper.write_text(
        "#!/bin/sh\n"
        'for arg do\n'
        '    case "$arg" in *.ll) wc -c < "$arg" > "$SEGEL_ISLAND_REPORT";; esac\n'
        "done\n"
        f'exec {shlex.quote(clang)} "$@"\n'
    )
    wrapper.chmod(0o755)
    env = dict(os.environ, SEGEL_ISLAND_REPORT=str(report), PATH=f"{directory}:{os.environ['PATH']}")
    lanes = {"before": args.before, "after": args.after}
    order = list(lanes)
    rng = random.Random(0x9F234)
    timings = {name: [] for name in order}
    exported_functions = {}
    with tempfile.TemporaryFile() as log:
        for block in range(args.samples + 1):
            rng.shuffle(order)
            for lane in order:
                binary.unlink(missing_ok=True)
                report.unlink(missing_ok=True)
                timing = invoke([lanes[lane], *args.build, source,
                                 "-o", binary], env, log)
                invoke([binary], env, log)
                if not block and args.private_helper:
                    symbols = subprocess.check_output(["nm", "-g", "--defined-only", binary], text=True)
                    exported_functions[lane] = sum(
                        line.split()[-1].startswith(("segel_entry", "segel_fn_"))
                        for line in symbols.splitlines() if line.strip()
                    )
                entry = {**timing, "llvm_bytes": int(report.read_text()),
                         "executable_bytes": binary.stat().st_size}
                if block:
                    timings[lane].append(entry)
    for lane, data in timings.items():
        median = statistics.median(row["wall_ns"] for row in data) / 1e6
        print(f"{functions} functions/{lane}: {median:.2f} ms, {data[0]['llvm_bytes']} LLVM bytes")
    return {"functions": functions, "source_sha256": hashlib.sha256(text.encode()).hexdigest(),
            "timings": timings, "exported_functions": exported_functions}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for lane in ("before", "after"):
        parser.add_argument(f"--{lane}", type=lambda path: Path(path).resolve(strict=True), required=True)
        parser.add_argument(f"--{lane}-revision", required=True)
    parser.add_argument("--sizes", nargs="+", type=int, default=[1000, 10000])
    parser.add_argument("--samples", type=int, default=8)
    parser.add_argument("--private-helper", action="store_true",
                        help="put a private helper and its caller in the same LLVM object")
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if min(args.sizes) < 3 + args.private_helper or args.samples < 1:
        parser.error("use at least enough functions for the fixture and one measured sample")
    args.build = ["build", "--backend-fn=kernel:llvm"]
    if args.private_helper:
        args.build.append("--backend-fn=scale:llvm")
    clang = shutil.which("clang")
    if clang is None:
        parser.error("clang must be available on PATH")
    os.sched_setaffinity(0, {args.cpu})
    power = cpu_state(args.cpu)
    with tempfile.TemporaryDirectory(prefix="segel-islands-") as directory:
        timings = [compare(args, Path(directory), size, clang) for size in args.sizes]
    args.output.write_text(json.dumps({
        "before": {"revision": args.before_revision, "sha256": hashlib.sha256(args.before.read_bytes()).hexdigest()},
        "after": {"revision": args.after_revision, "sha256": hashlib.sha256(args.after.read_bytes()).hexdigest()},
        "platform": platform.platform(),
        "cpu": args.cpu,
        "cpu_state": power,
        "clang": subprocess.check_output([clang, "--version"], text=True).splitlines()[0],
        "build": args.build,
        "timings": timings,
    }, indent=2) + "\n")


if __name__ == "__main__":
    main()
