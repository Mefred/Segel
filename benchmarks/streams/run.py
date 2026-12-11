"""Compare full input-to-output validation for a fixed-buffer stream filter."""

import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE.parent / "scalar"))
import run as scalar


def check_nonblocking(program):
    """Force a short write and then would-block without concurrent draining."""
    receiver, sender = os.pipe2(os.O_NONBLOCK)
    try:
        atomic = os.fpathconf(sender, "PC_PIPE_BUF")
        fill = fcntl.fcntl(sender, fcntl.F_GETPIPE_SZ) - atomic
        assert os.write(sender, b"!" * fill) == fill
        body = b"a" * 16384
        out = subprocess.run([program], input=body, stdout=sender, stderr=subprocess.PIPE, timeout=5)
        assert (out.returncode, out.stderr) == (3, b""), out
        assert os.read(receiver, fill + atomic) == b"!" * fill + b"A" * atomic
        return atomic
    finally:
        os.close(sender)
        os.close(receiver)


def timed_filter(executable, payload, result, log):
    payload.seek(0)
    result.seek(0)
    result.truncate()
    log.seek(0)
    log.truncate()
    transfers = [
        (os.POSIX_SPAWN_DUP2, file.fileno(), fd)
        for fd, file in enumerate((payload, result, log))
    ]
    start = time.monotonic_ns()
    pid = os.posix_spawn(executable, [executable], os.environ, file_actions=transfers)
    _, status, usage = os.wait4(pid, 0)
    elapsed = time.monotonic_ns() - start
    assert os.waitstatus_to_exitcode(status) == 0, (executable, status)
    assert log.tell() == 0, executable
    result.seek(0)
    digest = hashlib.file_digest(result, "sha256").hexdigest()
    return {
        "wall_ns": elapsed,
        "cpu_seconds": usage.ru_utime + usage.ru_stime,
        "wait4_rss_kib": usage.ru_maxrss,
        "sha256": digest,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", type=lambda name: Path(name).resolve(), required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--peak-rss", type=lambda name: Path(name).resolve())
    parser.add_argument("--baseline", type=lambda name: Path(name).resolve())
    parser.add_argument("--project", type=lambda name: Path(name).resolve(strict=True),
                        help="use a replacement Segel project for the primary lanes")
    parser.add_argument("--alternate-project", type=lambda name: Path(name).resolve(strict=True),
                        action="append", default=[],
                        help="compare equivalent Segel stream projects in the same blocks")
    parser.add_argument("--shared", action="store_true", help="also measure shared Cranelift, LLVM and a mixed build")
    parser.add_argument("--compiler-revision")
    parser.add_argument("--perf", action="store_true")
    parser.add_argument("--samples", type=int, default=15)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("at least one measured sample is required")
    if args.alternate_project and not args.shared:
        parser.error("--alternate-project requires --shared")
    os.sched_setaffinity(0, {args.cpu})
    rng = random.Random(617)
    data = rng.randbytes(8 * 1024 * 1024 + 23)
    expected = hashlib.sha256(data.upper()).hexdigest()
    release = args.segel
    manifest = args.project or ROOT / "examples/stream-project/project.sgproject"
    lanes = {
        "segel": [release, "build", manifest],
        "segel_no_opt": [release, "build", "--no-opt", manifest],
        "c": ["gcc", "-std=c17", "-O2", HERE / "main.c"],
        "cpp": ["g++", "-x", "c++", "-std=c++20", "-O2", HERE / "main.c"],
        "rust": ["rustc", "--edition=2024", "-C", "opt-level=2", "-C", "overflow-checks=yes", HERE / "main.rs"],
    }
    if args.baseline and not args.shared:
        lanes = {"before": [args.baseline, "build", manifest], "after": lanes["segel"]}
    if args.shared:
        lanes.update({
            "shared_cranelift": [release, "build", "--shared-ir", manifest],
            "llvm": [release, "build", "--backend=llvm", manifest],
            "mixed": [release, "build", "--backend-fn=ascii::uppercase:llvm", manifest],
        })
        if args.baseline:
            lanes["baseline_shared"] = [args.baseline, "build", "--shared-ir", manifest]
        for index, project in enumerate(args.alternate_project, 1):
            prefix = "alternate" if len(args.alternate_project) == 1 else f"alternate{index}"
            for lane in ("segel", "shared_cranelift", "llvm", "mixed"):
                lanes[f"{prefix}_{lane}"] = [*lanes[lane][:-1], project]
    report = {
        "platform": platform.platform(),
        "cpu": args.cpu,
        "cpu_before": scalar.cpu_state(args.cpu),
        "segel_sha256": hashlib.sha256(release.read_bytes()).hexdigest(),
        "compiler_revision": args.compiler_revision,
        "versions": {
            tool: subprocess.check_output([tool, "--version"], text=True).splitlines()[0]
            for tool in ("gcc", "g++", "rustc", *(("clang",) if args.shared else ()))
        },
        "input_bytes": len(data),
        "expected_sha256": expected,
        "samples": {lane: [] for lane in lanes},
        "commands": {lane: [str(item) for item in cmd] for lane, cmd in lanes.items()},
        "order": [],
        "exe_bytes": {},
        "executable_sha256": {},
        "partial_write": {},
        "peak_rss_kib": {},
        "compiler_peak_kib": {},
        "perf": {},
    }
    if args.baseline:
        report["baseline_sha256"] = hashlib.sha256(args.baseline.read_bytes()).hexdigest()
    with tempfile.TemporaryDirectory() as staging, tempfile.TemporaryFile() as payload, \
         tempfile.TemporaryFile() as result, tempfile.TemporaryFile() as log:
        payload.write(data)
        payload.flush()
        for block in range(args.samples + 1):
            order = list(lanes)
            rng.shuffle(order)
            report["order"].append(order)
            for lane in order:
                binary = Path(staging) / lane
                build = scalar.invoke([*lanes[lane], "-o", binary], os.environ, log)
                run = timed_filter(binary, payload, result, log)
                assert run["sha256"] == expected, lane
                digest = hashlib.sha256(binary.read_bytes()).hexdigest()
                assert report["executable_sha256"].setdefault(lane, digest) == digest, lane
                if block:
                    report["samples"][lane].append({"build": build, "run": run})
                else:
                    report["exe_bytes"][lane] = binary.stat().st_size
                    report["partial_write"][lane] = check_nonblocking(binary)
                    if args.perf:
                        payload.seek(0)
                        result.seek(0)
                        result.truncate()
                        counters = subprocess.run(
                            ["perf", "stat", "-x,", "-e", "instructions,cycles", "--", binary],
                            stdin=payload, stdout=result, stderr=subprocess.PIPE, text=True,
                        )
                        if counters.returncode == 0:
                            result.seek(0)
                            assert hashlib.file_digest(result, "sha256").hexdigest() == expected
                        report["perf"][lane] = {"status": counters.returncode, "counters": counters.stderr}
                    if args.peak_rss:
                        payload.seek(0)
                        result.seek(0)
                        result.truncate()
                        peak = subprocess.check_output(
                            [args.peak_rss, binary], stdin=payload, stderr=result, text=True
                        )
                        result.seek(0)
                        assert hashlib.file_digest(result, "sha256").hexdigest() == expected
                        report["peak_rss_kib"][lane] = int(peak)
                        compiler = scalar.peak(
                            args.peak_rss, [*lanes[lane], "-o", binary], os.environ
                        )
                        report["compiler_peak_kib"][lane] = compiler.get("peak_kib", compiler)
    report["cpu_after"] = scalar.cpu_state(args.cpu)
    args.output.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
