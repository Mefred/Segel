"""Measure a versioned in-process document session against a fresh check."""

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


def request(process, payload):
    process.stdin.write(json.dumps({"protocol": 1, **payload}) + "\n")
    process.stdin.flush()
    reply = json.loads(process.stdout.readline())
    if reply.get("status") != "ok" or not reply.get("valid"):
        raise RuntimeError(reply)
    return reply["version"]


def cpu_state(cpu):
    """Record the power-management state that can move absolute latencies."""
    base = Path(f"/sys/devices/system/cpu/cpu{cpu}/cpufreq")
    state = {}
    for key, name in (("scaling_governor", "governor"),
                      ("scaling_cur_freq", "current_khz"),
                      ("scaling_min_freq", "min_khz"),
                      ("scaling_max_freq", "max_khz")):
        try:
            value = (base / key).read_text().strip()
            state[name] = int(value) if name != "governor" else value
        except (OSError, ValueError):
            pass
    return state


def timed(action):
    start = time.monotonic_ns()
    action()
    return time.monotonic_ns() - start


def process_memory(pid):
    """Read the session process's own resident and high-water memory."""
    try:
        status = Path(f"/proc/{pid}/status").read_text()
    except OSError:
        return {}
    values = {}
    for line in status.splitlines():
        for key, name in (("VmRSS:", "rss_kib"), ("VmHWM:", "peak_kib")):
            if line.startswith(key):
                values[name] = int(line.split()[1])
    return values


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("segel", type=Path)
    parser.add_argument("--functions", type=int, default=1000)
    parser.add_argument("--blocks", type=int, default=50)
    args = parser.parse_args()
    if args.blocks < 1 or args.functions < 1:
        parser.error("choose positive function and block counts")
    segel = args.segel.resolve(strict=True)
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {cpu})
    source = "".join(f"fn f{i}(a: i32) -> i32 = a + {i};\n" for i in range(args.functions))
    source += "pub fn main() -> i32 = f0(42);\n"
    literal = source.rfind("42")
    version = 0
    value = "42"
    rng = random.Random(463127)

    with tempfile.TemporaryDirectory(prefix="segel-session-") as directory, subprocess.Popen(
        [segel, "session"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
    ) as process:
        source_path = Path(directory) / "input.sg"
        source_path.write_text(source)

        def one_shot():
            subprocess.run([segel, "check", source_path], check=True, stdout=subprocess.DEVNULL)

        def open_document():
            nonlocal version
            version = request(process, {"op": "open", "source": source})

        def hot():
            assert request(process, {"op": "check", "version": version}) == version

        def edit():
            nonlocal version, value
            replacement = "43" if value == "42" else "42"
            version = request(process, {"op": "edit", "version": version, "edits": [
                {"start": literal, "end": literal + 2, "expected": value, "replacement": replacement},
            ]})
            value = replacement

        first = timed(open_document)
        modes = {"one_shot": one_shot, "hot": hot, "edit": edit}
        samples = {mode: [] for mode in modes}
        order = list(modes)
        for _ in range(args.blocks):
            rng.shuffle(order)
            for mode in order:
                samples[mode].append(timed(modes[mode]))
        memory = process_memory(process.pid)
        process.stdin.close()

    result = {"system": platform.platform(), "cpu": cpu, "cpu_state": cpu_state(cpu),
              "compiler_sha256": hashlib.sha256(segel.read_bytes()).hexdigest(),
              "source_bytes": len(source.encode()), "functions": args.functions + 1,
              "first_open_ns": first, "samples_ns": samples,
              "session_memory": memory,
              "medians_ns": {kind: statistics.median(values) for kind, values in samples.items()}}
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
