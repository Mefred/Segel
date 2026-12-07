"""Measure a checked packet-table benchmark across six native languages."""

import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import random
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("scalar_bench", HERE.parent / "scalar/run.py")
scalar = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(scalar)


def oracle():
    totals = [0] * 8
    priorities = [0] * 8
    accepted = 0
    for step in range(1, 2_000_001):
        word = (step * 73) % 65536
        port = word // 4096
        if port < 8:
            totals[port] += word % 1024
            priorities[port] = (word // 1024) % 4
            accepted += 1
    return {"totals": totals, "priorities": priorities, "accepted": accepted}


def commands(args):
    return {
        "segel": [args.segel, "build", HERE / "main.sg", "-o", "segel"],
        "segel_no_opt": [args.segel, "build", "--no-opt", HERE / "main.sg", "-o", "segel_no_opt"],
        "c": ["gcc", "-std=c23", "-O2", "-fsanitize=undefined", "-fno-sanitize-recover=all",
              HERE / "main.c", "-o", "c"],
        "cpp": ["g++", "-std=c++23", "-x", "c++", "-O2", "-fsanitize=undefined",
                "-fno-sanitize-recover=all", HERE / "main.c", "-o", "cpp"],
        "rust": ["rustc", "--edition=2024", "-O", "-C", "overflow-checks=yes",
                 HERE / "main.rs", "-o", "rust"],
        "zig": [args.zig, "build-exe", "-O", "ReleaseSafe", HERE / "main.zig", "-femit-bin=zig"],
        "zig_stripped": [args.zig, "build-exe", "-O", "ReleaseSafe", "-fstrip",
                         HERE / "main.zig", "-femit-bin=zig_stripped"],
        "goose": [args.goose, "build", HERE / "main.goose", "--offline", "-o", "goose"],
    }


def peak(helper, command, env):
    executable = shutil.which(command[0], path=env["PATH"])
    if executable is None:
        return {"error": f"executable not found: {command[0]}"}
    if command[0] == "rustc" and shutil.which("rustup", path=env["PATH"]):
        query = subprocess.run(["rustup", "which", "rustc"], env=env, capture_output=True, text=True)
        if query.returncode == 0:
            executable = query.stdout.strip()
    try:
        result = subprocess.run([helper, executable, *command[1:]], env=env, capture_output=True,
                                text=True, timeout=90)
    except (OSError, subprocess.TimeoutExpired) as error:
        return {"error": str(error)}
    if result.returncode:
        return {"error": (result.stderr.strip() or f"status {result.returncode}")[-1000:]}
    return {"peak_kib": int(result.stdout.strip())}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("segel", "zig", "goose", "output"):
        parser.add_argument(f"--{name}", type=lambda p: Path(p).resolve(), required=True)
    parser.add_argument("--peak-rss", type=lambda p: Path(p).resolve())
    parser.add_argument("--samples", type=int, default=12)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--lanes", nargs="+")
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    os.sched_setaffinity(0, {args.cpu})
    expected = oracle()
    for source in HERE.glob("main.*"):
        # Each binary checks against the independent full-state oracle.
        for values in (expected["totals"], expected["priorities"]):
            assert ", ".join(map(str, values)) in source.read_text(), source
        assert str(expected["accepted"]) in source.read_text(), source
    all_commands = commands(args)
    lanes = args.lanes or list(all_commands)
    series = {lane: [] for lane in lanes}
    order = []
    artifacts = {}
    rng = random.Random(7841)
    cpu_before = scalar.cpu_state(args.cpu)
    with tempfile.TemporaryDirectory(prefix="segel-struct-bench-") as directory, tempfile.TemporaryFile() as log:
        os.chdir(directory)
        env = dict(os.environ, GOOSE_HOME=f"{directory}/goose-cache",
                   ZIG_GLOBAL_CACHE_DIR=f"{directory}/zig-global", ZIG_LOCAL_CACHE_DIR=f"{directory}/zig-local")
        for block in range(args.samples + 1):
            shuffled = list(lanes)
            rng.shuffle(shuffled)
            order.append(shuffled)
            for lane in shuffled:
                build = scalar.invoke(all_commands[lane], env, log)
                run = scalar.invoke([f"./{lane}"], env, log)
                if block:
                    series[lane].append({"build": build, "run": run})
                artifacts[lane] = Path(lane).stat().st_size
            print(f"Completed block {block}/{args.samples}", flush=True)
        peak_rss = {}
        if args.peak_rss:
            for lane in lanes:
                peak_rss[lane] = {
                    "compiler": peak(args.peak_rss, all_commands[lane], env),
                    "executable": peak(args.peak_rss, [f"./{lane}"], env),
                }
        os.chdir(HERE)
    metadata = {"platform": platform.platform(), "cpu": args.cpu, "cpu_before": cpu_before,
                "cpu_after": scalar.cpu_state(args.cpu),
                "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
                "versions": {name: subprocess.check_output(argv, text=True).splitlines()[0]
                             for name, argv in {"gcc": ["gcc", "--version"], "rust": ["rustc", "--version"],
                                                "zig": [args.zig, "version"], "goose": [args.goose, "--version"]}.items()},
                "commands": {lane: list(map(str, argv)) for lane, argv in all_commands.items()}}
    result = {"metadata": metadata, "expected": expected, "order": order, "artifacts_bytes": artifacts,
              "samples": series, "proc_peak": peak_rss}
    args.output.write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()
