"""Matched single-kernel pilot for compiler, backend and executable measurements."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import shutil
import statistics
import subprocess
import tempfile
import time


HERE = Path(__file__).resolve().parent
STARTUP = HERE.parents[1] / "crates/segel-native/src/startup.S"


def invoke(command, env, log):
    command = [str(part) for part in command]
    log.seek(0)
    log.truncate()
    start = time.monotonic_ns()
    pid = os.posix_spawnp(command[0], command, env, file_actions=[
        (os.POSIX_SPAWN_DUP2, log.fileno(), 1),
        (os.POSIX_SPAWN_DUP2, log.fileno(), 2),
    ])
    _, status, usage = os.wait4(pid, 0)
    elapsed = time.monotonic_ns() - start
    code = os.waitstatus_to_exitcode(status)
    if code:
        log.seek(0)
        raise RuntimeError(f"{command} exited with {code}: {log.read().decode(errors='replace')}")
    return {"wall_ns": elapsed, "cpu_seconds": usage.ru_utime + usage.ru_stime,
            "wait4_maxrss_kib": usage.ru_maxrss}


def peak(helper, command, env):
    """Measure one process's own VmHWM without a parent-lifetime floor."""
    command = [str(part) for part in command]
    executable = command[0]
    if not os.path.isabs(executable) and os.sep not in executable:
        executable = shutil.which(executable, path=env.get("PATH")) or executable
    if os.path.basename(executable) == "rustc" and shutil.which("rustup", path=env.get("PATH")):
        query = subprocess.run(["rustup", "which", "rustc"], env=env, capture_output=True, text=True)
        if query.returncode == 0 and query.stdout.strip():
            executable = query.stdout.strip()
    try:
        result = subprocess.run([str(helper), executable, *command[1:]], env=env,
                                capture_output=True, text=True, timeout=180)
    except (OSError, subprocess.TimeoutExpired) as error:
        return {"error": str(error)}
    if result.returncode:
        return {"error": (result.stderr.strip() or f"status {result.returncode}")[-1000:]}
    return {"peak_kib": int(result.stdout.strip())}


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


def validate_digest():
    value = 1
    for i in range(12_000_000):
        value ^= (value << 13) & 0xFFFF_FFFF
        value ^= value >> 17
        value ^= (value << 5) & 0xFFFF_FFFF
        value = (value + i) & 0xFFFF_FFFF
    assert value == 3_070_329_351
    return value


def run(args, directory, peak_rss=None):
    cc = ["cc", "-nostdlib", "-static", "-Wl,--build-id=none"]
    work = Path(directory)
    env = dict(os.environ, GOOSE_HOME=str(work / "goose"), ZIG_GLOBAL_CACHE_DIR=str(work / "zig"),
               ZIG_LOCAL_CACHE_DIR=str(work / "zig-local"))
    os.chdir(work)
    with tempfile.TemporaryFile() as log:
        invoke(["cc", "-c", STARTUP, "-o", "startup.o"], env, log)
        cc += ["startup.o"]
        lanes = {
            "segel": [[args.segel, "build", HERE / "main.sg", "-o", "segel"]],
            "segel_no_opt": [[args.segel, "build", "--no-opt", HERE / "main.sg", "-o", "segel_no_opt"]],
            "rust": [["rustc", "--edition=2024", "-O", "-C", "overflow-checks=yes", HERE / "main.rs", "-o", "rust"]],
            "goose": [[args.goose, "build", HERE / "main.goose", "--offline", "-o", "goose-program"]],
            "c": [cc + ["-std=c23", "-O2", HERE / "main.c", "-o", "c"]],
            "cpp": [cc + ["-x", "c++", "-std=c++23", "-O2", HERE / "main.cpp", "-o", "cpp"]],
            "zig": [[args.zig, "build-exe", "-O", "ReleaseSafe", HERE / "main.zig", "-femit-bin=zig-program"]],
            "zig_stripped": [[args.zig, "build-exe", "-O", "ReleaseSafe", "-fstrip",
                              HERE / "main.zig", "-femit-bin=zig_stripped"]],
            "llvm_ir": [["clang", "-O2", "-c", HERE / "kernel.ll", "-o", "llvm.o"], cc + ["llvm.o", "-o", "llvm_ir"]],
        }
        if args.qbe is not None:
            lanes["qbe_ir"] = [[args.qbe, "-t", "amd64_sysv", "-o", "qbe.s", HERE / "kernel.ssa"],
                               cc + ["qbe.s", "-o", "qbe_ir"]]
        results = {lane: {"commands": [[str(part).replace(str(HERE), "$SUITE") for part in command]
                                      for command in commands], "builds": [], "runs": []}
                   for lane, commands in lanes.items()}
        names = {"goose": "goose-program", "zig": "zig-program"}
        order = list(lanes)
        randomizer = random.Random(19640812)
        for block in range(args.blocks + 1):
            randomizer.shuffle(order)
            for lane in order:
                exe = Path(names.get(lane, lane))
                exe.unlink(missing_ok=True)
                phases = [invoke(command, env, log) for command in lanes[lane]]
                execution = invoke([str(exe.resolve())], env, log)
                if block == 0:
                    results[lane]["provisioned_first_build"] = phases
                    results[lane]["first_run"] = execution
                    results[lane]["executable_bytes"] = exe.stat().st_size
                    if peak_rss is not None:
                        measured = [peak(peak_rss, command, env) for command in lanes[lane]]
                        results[lane]["compiler_peak_phases"] = measured
                        peaks = [item["peak_kib"] for item in measured if "peak_kib" in item]
                        results[lane]["compiler_peak_kib"] = max(peaks) if peaks else None
                        results[lane]["executable_peak_kib"] = peak(
                            peak_rss, [str(exe.resolve())], env).get("peak_kib")
                else:
                    results[lane]["builds"].append(phases)
                    results[lane]["runs"].append(execution)
        for lane, data in results.items():
            compile_ms = statistics.median(sum(p["wall_ns"] for p in b) for b in data["builds"]) / 1e6
            run_ms = statistics.median(r["wall_ns"] for r in data["runs"]) / 1e6
            print(f"{lane}: build {compile_ms:.2f} ms, run {run_ms:.2f} ms", file=os.sys.stderr)
        return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for tool in ("segel", "goose", "zig"):
        parser.add_argument(f"--{tool}", type=Path, required=True)
    parser.add_argument("--qbe", type=Path)
    parser.add_argument("--peak-rss", type=Path)
    parser.add_argument("--blocks", type=int, default=12)
    args = parser.parse_args()
    if args.blocks < 1:
        parser.error("at least one measured block is required")
    for tool in ("segel", "goose", "zig"):
        setattr(args, tool, getattr(args, tool).resolve(strict=True))
    if args.qbe is not None:
        args.qbe = args.qbe.resolve(strict=True)
    if args.peak_rss is not None:
        args.peak_rss = args.peak_rss.resolve(strict=True)
    digest = validate_digest()
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {cpu})
    versions = {}
    for name, command in {
        "goose": [args.goose, "--version"], "zig": [args.zig, "version"],
        "rust": ["rustc", "--version"], "gcc": ["gcc", "--version"],
        "clang": ["clang", "--version"],
    }.items():
        versions[name] = subprocess.check_output(command, text=True).splitlines()[0]
    with tempfile.TemporaryDirectory(prefix="segel-scalar-") as directory:
        results = run(args, directory, args.peak_rss)
    print(json.dumps({"oracle": digest, "cpu": cpu, "cpu_state": cpu_state(cpu),
                      "system": platform.platform(), "toolchains": versions,
                      "segel_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
                      "results": results}, indent=2))


if __name__ == "__main__":
    main()
