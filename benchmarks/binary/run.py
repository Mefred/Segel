"""Compare binary record parsing across the native Segel project and source lanes."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "scalar"))
import run as scalar


SIZE = 8192
ROUNDS = 4096


def rotl(value, count):
    count &= 31
    return ((value << count) | (value >> ((32 - count) & 31))) & 0xFFFF_FFFF if count else value


def oracle(rounds, size=SIZE):
    data = [(i * 37 + i // 16) & 255 for i in range(size)]
    total = count = mix = 0
    for _ in range(rounds):
        for offset in range(0, size - 15, 16):
            id = int.from_bytes(data[offset:offset + 4], "little")
            kind = data[offset + 4] & 7
            length = int.from_bytes(data[offset + 6:offset + 8], "little")
            word = int.from_bytes(data[offset + 8:offset + 12], "big")
            tail = int.from_bytes(data[offset + 12:offset + 14], "little")
            if kind < 4:
                total = (total + id + length) & 0xFFFF_FFFF
                mix = (mix + rotl(word, tail & 31)) & 0xFFFF_FFFF
                count += 1
            elif kind == 4:
                total = (total + tail) & 0xFFFF_FFFF
    return {"total": total, "count": count, "mix": mix}


def commands(args, binary, single):
    commands = {
        "segel": [args.segel, "build", HERE / "project.sgproject", "-o", binary],
        "segel_single": [args.segel, "build", single, "-o", binary],
        "segel_no_opt": [args.segel, "build", "--no-opt", HERE / "project.sgproject", "-o", binary],
        "c": ["gcc", "-std=c23", "-O2", HERE / "main.c", "-o", binary],
        "cpp": ["g++", "-std=c++23", "-O2", HERE / "main.cpp", "-o", binary],
        "rust": ["rustc", "--edition=2024", "-O", "-C", "overflow-checks=yes",
                 HERE / "main.rs", "-o", binary],
        "zig": [args.zig, "build-exe", "-O", "ReleaseSafe", HERE / "main.zig",
                f"-femit-bin={binary}"],
        "zig_stripped": [args.zig, "build-exe", "-O", "ReleaseSafe", "-fstrip",
                         HERE / "main.zig", f"-femit-bin={binary}"],
        "goose": [args.goose, "build", HERE / "main.goose", "--offline", "-o", binary],
    }
    if args.shared:
        for name, flags in [("segel_shared", ["--shared-ir"]), ("segel_llvm", ["--backend=llvm"])]:
            commands[name] = [args.segel, "build", *flags, HERE / "project.sgproject", "-o", binary]
    if args.baseline_segel:
        commands["baseline_shared"] = [args.baseline_segel, "build", "--shared-ir",
                                       HERE / "project.sgproject", "-o", binary]
    return commands


def make_single():
    """Build a one-file control from the same project sources."""
    parse = (HERE / "parse.sg").read_text()
    main = (HERE / "main.sg").read_text().replace("use parser::parse;\n", "", 1)
    return parse + "\n" + main


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("segel", "zig", "goose", "output"):
        parser.add_argument(f"--{name}", type=lambda path: Path(path).resolve(), required=True)
    parser.add_argument("--peak-rss", type=lambda path: Path(path).resolve())
    parser.add_argument("--samples", type=int, default=12)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--lanes", nargs="+")
    parser.add_argument("--shared", action="store_true", help="include shared Cranelift and LLVM")
    parser.add_argument("--baseline-segel", type=lambda path: Path(path).resolve(strict=True))
    parser.add_argument("--perf", action="store_true", help="capture counters in the warm-up block")
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    os.sched_setaffinity(0, {args.cpu})

    expected = oracle(ROUNDS)
    verify = oracle(1, 256)
    print(f"oracle: {expected}", file=sys.stderr)
    for name in ("main.sg", "main.c", "main.cpp", "main.rs", "main.zig", "main.goose"):
        text = (HERE / name).read_text()
        for value in (expected["total"], expected["count"], expected["mix"]):
            assert str(value).replace("_", "") in text.replace("_", ""), (name, value)
    verify_text = (HERE / "verify.sg").read_text()
    for value in (verify["total"], verify["count"], verify["mix"]):
        assert str(value) in verify_text, ("verify.sg", value)

    order = []
    report = {
        "platform": platform.platform(),
        "cpu": args.cpu,
        "cpu_before": scalar.cpu_state(args.cpu),
        "segel_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
        "versions": {
            name: subprocess.check_output(argv, text=True).splitlines()[0]
            for name, argv in {
                "gcc": ["gcc", "--version"],
                "g++": ["g++", "--version"],
                "rust": ["rustc", "--version"],
                "zig": [args.zig, "version"],
                "goose": [args.goose, "--version"],
            }.items()
        },
        "fixture": {"bytes": SIZE, "rounds": ROUNDS, "records": ROUNDS * (SIZE // 16)},
        "expected": expected,
        "verify": verify,
        "order": order,
        "samples": {},
        "exe_bytes": {},
        "executable_sha256": {},
        "compiler_peak_kib": {},
        "executable_peak_kib": {},
    }
    if args.baseline_segel:
        report["baseline_sha256"] = hashlib.sha256(args.baseline_segel.read_bytes()).hexdigest()
    if args.perf:
        report["perf"] = {}
    if args.shared:
        report["versions"]["clang"] = subprocess.check_output(["clang", "--version"], text=True).splitlines()[0]

    rng = random.Random(92731)
    with tempfile.TemporaryDirectory(prefix="segel-binary-") as directory, \
         tempfile.TemporaryFile() as log:
        work = Path(directory)
        single = work / "single.generated.sg"
        single.write_text(make_single())
        subprocess.run([args.segel, "eval", HERE / "verify.sgproject"], check=True,
                       stdout=subprocess.DEVNULL)
        subprocess.run([args.segel, "check", HERE / "project.sgproject"], check=True)
        subprocess.run([args.segel, "check", single], check=True)
        lanes = commands(args, Path("lane"), single)
        selected = args.lanes or list(lanes)
        report["samples"] = {lane: [] for lane in selected}
        report["commands"] = {lane: [str(item) for item in lanes[lane]]
                              for lane in selected}
        os.chdir(work)
        env = dict(os.environ, GOOSE_HOME=str(work / "goose-cache"),
                   ZIG_GLOBAL_CACHE_DIR=str(work / "zig-global"),
                   ZIG_LOCAL_CACHE_DIR=str(work / "zig-local"))
        for block in range(args.samples + 1):
            shuffled = list(selected)
            rng.shuffle(shuffled)
            order.append(shuffled)
            for lane in shuffled:
                binary = work / lane
                binary.unlink(missing_ok=True)
                build = scalar.invoke(commands(args, binary, single)[lane], env, log)
                run = scalar.invoke([str(binary)], env, log)
                digest = hashlib.sha256(binary.read_bytes()).hexdigest()
                assert report["executable_sha256"].setdefault(lane, digest) == digest, lane
                if block == 0:
                    report["exe_bytes"][lane] = binary.stat().st_size
                    if args.perf:
                        counters = subprocess.run(
                            ["perf", "stat", "-x,", "-e", "instructions:u,cycles:u", "--", binary],
                            capture_output=True, text=True,
                        )
                        report["perf"][lane] = {"status": counters.returncode, "output": counters.stderr}
                    if args.peak_rss is not None:
                        compiler = scalar.peak(
                            args.peak_rss, commands(args, binary, single)[lane], env
                        )
                        report["compiler_peak_kib"][lane] = compiler.get("peak_kib", compiler)
                        report["executable_peak_kib"][lane] = scalar.peak(
                            args.peak_rss, [str(binary)], env
                        ).get("peak_kib")
                else:
                    report["samples"][lane].append({"build": build, "run": run})
            print(f"Completed block {block}/{args.samples}", file=sys.stderr, flush=True)
        os.chdir(HERE)
    report["cpu_after"] = scalar.cpu_state(args.cpu)
    args.output.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
