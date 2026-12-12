"""Check sustained native performance on the trusted repaired decoder variants."""

import argparse
import hashlib
import os
from pathlib import Path
import platform
import random
import subprocess
import tempfile
import time

import project_maintenance as project
from project_maintenance import matched

FLAGS = {"rust": [], "shared": ["--shared-ir"], "island": ["--llvm-island=app::decode"],
         "llvm": ["--backend=llvm"]}
MASK = 2**32 - 1


def checksum(name, iterations):
    _, word, decode, *_ = project.FORMATS[name]
    state = 123
    for _ in range(iterations):
        value = decode(word(bytes((state & 255, (state >> 8) & 255))))
        state = (((state ^ (value & MASK)) * 1664525) + 1013904223) & MASK
    return state


def build(args, work, lane, bodies, want):
    if lane == "rust":
        for module, code in project.source("rust-body", bodies).items():
            (work / f"{module}.rs").write_text(code)
        (work / "root.rs").write_text(f"""
mod wire; mod app;
fn main() {{
    let mut state = 123u32;
    for _ in 0..{args.iterations} {{
        let value = app::decode((state & 255) as i32, ((state >> 8) & 255) as i32);
        state = (state ^ (value as u32)).wrapping_mul(1664525).wrapping_add(1013904223);
    }}
    assert_eq!(state, {want}u32);
}}
""")
        command = ["rustc", "--edition=2024", "-O", "-C", "overflow-checks=yes", work / "root.rs"]
    else:
        project.write_project(work, project.source("segel-statements", bodies), f"""
use app::decode;
fn main() -> i32 {{
    var state = 123u32;
    for (index in 0..{args.iterations}) {{
        let value = decode((state & 255) as i32, ((state >> 8) & 255) as i32);
        state = core::wrapping_add(core::wrapping_mul(state ^ core::bit_cast::<u32>(value), 1664525), 1013904223);
    }}
    assert(state == {want}u32);
    return 0;
}}
""")
        command = [args.segel, "build", *FLAGS[lane], work / "project.sgproject"]
    target = work / lane
    measurement = matched.pilot.invoke([*command, "-o", target], timeout=30)
    assert measurement["status"] == 0, measurement
    return target, {"build": measurement, "bytes": target.stat().st_size,
                    "sha256": hashlib.sha256(target.read_bytes()).hexdigest()}


def timing(executable):
    started = time.monotonic_ns()
    result = subprocess.run([executable], capture_output=True, timeout=5)
    elapsed = time.monotonic_ns() - started
    assert result.returncode == 0 and not (result.stdout or result.stderr), result
    return elapsed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--samples", type=int, default=18)
    parser.add_argument("--iterations", type=int, default=1_000_000)
    args = parser.parse_args()
    if not 1 <= args.iterations <= 10_000_000 or args.samples < 1:
        parser.error("select positive iterations up to ten million and at least one sample")
    os.sched_setaffinity(0, {args.cpu})
    rng = random.Random(786529)
    output = {"platform": platform.platform(), "cpu": args.cpu, "iterations": args.iterations,
              "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(), "lanes": FLAGS,
              "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
              "clang": subprocess.check_output(["clang", "--version"], text=True).splitlines()[0],
              "tasks": {}}
    with tempfile.TemporaryDirectory(prefix="segel-maintenance-runtime-") as directory:
        work = Path(directory)
        for name, (_, _, _, wire, app) in project.FORMATS.items():
            want = checksum(name, args.iterations)
            builds = {lane: build(args, work, lane, {"wire": wire, "app": app}, want) for lane in FLAGS}
            for executable, _ in builds.values():
                timing(executable)
            samples = []
            for _ in range(args.samples):
                order = list(FLAGS)
                rng.shuffle(order)
                samples.append({lane: timing(builds[lane][0]) for lane in order})
            output["tasks"][name] = {"checksum": want,
                "builds": {lane: evidence for lane, (_, evidence) in builds.items()}, "samples_ns": samples}
            matched.save_report(args.out, output)


if __name__ == "__main__":
    main()
