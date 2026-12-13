"""Compare verified shared Cranelift, LLVM and explicitly selected LLVM kernels."""

import argparse
import hashlib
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
sys.path.insert(0, str(HERE.parent / "scalar"))
import run as scalar

MASK16 = 2**16 - 1
MASK32 = 2**32 - 1
MASK64 = 2**64 - 1


def workloads():
    scalar_source = (HERE.parent / "scalar" / "main.sg").read_text()
    assert scalar_source.startswith("pub fn main() -> i32 {")
    scalar_source = scalar_source.replace("pub fn main() -> i32 {", "fn kernel() -> u32 {", 1)
    scalar_source = scalar_source[:scalar_source.index("    if (hash")]
    scalar_source += "    return hash;\n}\n"
    scalar_result = scalar.validate_digest()

    rounds = 2_000_000
    table = [0] * 256
    digest = 1
    for i in range(rounds):
        slot = i & 255
        table[slot] = (table[slot] + (i | 1)) & MASK32
        digest = (digest * 1099511628211 ^ table[slot]) & MASK64
    frame = f"""
        fn kernel() -> u64 {{
            var table: [u32; 256] = [0; 256];
            var digest: u64 = 1;
            for (i in 0..{rounds}usize) {{
                let slot = i & 255;
                let value = core::wrapping_add(table[slot], (i as u32) | 1);
                table[slot] = value;
                digest = core::wrapping_mul(digest, 1099511628211) ^ (value as u64);
            }}
            return digest;
        }}
    """
    records = [(0, 0)] * 256
    packed_digest = 1
    for i in range(rounds):
        slot = i & 255
        previous = (slot - 1) & 255
        low = (records[slot][0] + (i | 1)) & MASK16
        high = (records[previous][1] + low) & MASK16
        records[slot] = (low, high)
        packed_digest = (packed_digest * 1099511628211 ^ ((high << 16) | low)) & MASK64
    packed = f"""
        struct Pair {{ low: u16, high: u16 }}
        fn kernel() -> u64 {{
            var table: [Pair; 256] = [Pair {{ low: 0, high: 0 }}; 256];
            var digest: u64 = 1;
            for (i in 0..{rounds}usize) {{
                let slot = i & 255;
                let previous = core::wrapping_sub(slot, 1) & 255;
                let low = core::wrapping_add(table[slot].low, (i & 65535) as u16 | 1);
                let high = core::wrapping_add(table[previous].high, low);
                table[slot] = Pair {{ low: low, high: high }};
                digest = core::wrapping_mul(digest, 1099511628211)
                    ^ (((high as u64) << 16) | (low as u64));
            }}
            return digest;
        }}
    """
    groups, words = 8192, 64
    arena_digest = sum(((group + index) & MASK16) ^ group
                       for group in range(groups) for index in range(words))
    arena = f"""
        fn kernel() -> u64 {{
            var digest: u64 = 0;
            for (group in 0..{groups}usize) {{
                with core::alloc({words * 2}) as bytes {{
                    for (i in 0..{words}usize) {{
                        let word = ((group + i) & 65535) as u16;
                        core::store_le::<u16>(bytes, i * 2, word);
                    }}
                    for (i in 0..{words}usize) {{
                        let word = core::load_le::<u16>(bytes, i * 2);
                        digest += (word as u64) ^ (group as u64);
                    }}
                }}
            }}
            return digest;
        }}
    """
    variant_count = 1 << 20
    variant_digest = 0
    state = 1
    for i in range(variant_count):
        state = ((state ^ i) * 6364136223846793005) & MASK64
        state = ((state >> 17) | (state << 47)) & MASK64
        value = state & MASK16
        if value & 15:
            variant_digest += 2 * value + 7
    variants = f"""
        struct Packet {{
            a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, h: u64
        }}
        enum Reading {{ Full(Packet), Empty }}
        fn make(i: u64) -> Reading {{
            if (i & 15) == 0 {{ return .Empty; }}
            return .Full(Packet {{
                a: i, b: i + 1, c: i + 2, d: i + 3, e: i + 4, f: i + 5, g: i + 6, h: i + 7
            }});
        }}
        fn kernel() -> u64 {{
            var result: u64 = 0;
            var state: u64 = 1;
            var reading: Reading = .Empty;
            for i in 0u64..{variant_count} {{
                state = core::rotate_right(core::wrapping_mul(state ^ i, 6364136223846793005), 17);
                reading = make(state & 65535);
                result += match reading {{ .Full(packet) => packet.a + packet.h, .Empty => 0 }};
            }}
            return result;
        }}
    """
    return {
        "scalar": (scalar_source, scalar_result, "u32"),
        "fixed_frame": (frame, digest, "u64"),
        "packed_records": (packed, packed_digest, "u64"),
        "scoped_arena": (arena, arena_digest, "u64"),
        "wide_variants": (variants, variant_digest, "u64"),
    }


def measure(args, directory, label, workload):
    body, expected, ty = workload
    source = directory / f"{label}.sg"
    source.write_text(body + f"pub fn main() -> i32 {{ assert(kernel() == {expected}{ty}); return 0; }}\n")
    flags = {
        "legacy": [],
        "cranelift": ["--shared-ir"],
        "cranelift_none": ["--shared-ir", "--no-opt"],
        "llvm": ["--backend=llvm"],
        "llvm_none": ["--backend=llvm", "--no-opt"],
        "hybrid": ["--backend-fn=kernel:llvm"],
    }
    env = dict(os.environ)
    lanes = {lane: {"flags": options, "samples": []} for lane, options in flags.items()}
    order = list(flags)
    rng = random.Random(0xF91CE)
    with tempfile.TemporaryFile() as log:
        for block in range(args.samples + 1):
            rng.shuffle(order)
            for lane in order:
                binary = directory / lane
                binary.unlink(missing_ok=True)
                command = [args.segel, "build", *flags[lane], source, "-o", binary]
                data = lanes[lane]
                if "error" in data:
                    continue
                phase = "build"
                try:
                    build = scalar.invoke(command, env, log)
                    phase = "run"
                    native = scalar.invoke([binary], env, log)
                except RuntimeError as error:
                    data["error"] = {"sample": block, "phase": phase, "diagnostic": str(error)}
                    continue
                if block:
                    data["samples"].append({"build": build, "run": native})
                else:
                    data["initial"] = {"build": build, "run": native}
                    data["executable_bytes"] = binary.stat().st_size
                    if args.peak_rss is not None:
                        data["compiler_peak"] = scalar.peak(args.peak_rss, command, env)
                        data["executable_peak"] = scalar.peak(args.peak_rss, [binary], env)
                    if args.perf:
                        perf = subprocess.run(
                            ["perf", "stat", "-x,", "-e", "instructions,cycles", "--", binary],
                            capture_output=True, text=True,
                        )
                        data["perf"] = {"status": perf.returncode, "counters": perf.stderr}
    for lane, data in lanes.items():
        if "error" in data:
            print(f"{label}/{lane}: {data['error']['phase']} failed")
            continue
        build = statistics.median(sample["build"]["wall_ns"] for sample in data["samples"]) / 1e6
        run = statistics.median(sample["run"]["wall_ns"] for sample in data["samples"]) / 1e6
        print(f"{label}/{lane}: {build:.2f} ms build, {run:.2f} ms run")
    return {"oracle": expected, "source": source.read_text(), "results": lanes}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", type=lambda path: Path(path).resolve(strict=True), required=True)
    parser.add_argument("--compiler-revision", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--peak-rss", type=lambda path: Path(path).resolve(strict=True))
    parser.add_argument("--perf", action="store_true")
    parser.add_argument("--workload", action="append")
    parser.add_argument("--samples", type=int, default=12)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("at least one measured sample is required")
    os.sched_setaffinity(0, {args.cpu})
    available = workloads()
    selected = args.workload or available
    unknown = set(selected).difference(available)
    if unknown:
        parser.error(f"unknown workloads: {', '.join(sorted(unknown))}")
    with tempfile.TemporaryDirectory(prefix="segel-hybrid-") as staging:
        results = {name: measure(args, Path(staging), name, available[name]) for name in selected}
    args.output.write_text(json.dumps({
        "platform": platform.platform(),
        "cpu": args.cpu,
        "cpu_state": scalar.cpu_state(args.cpu),
        "compiler_revision": args.compiler_revision,
        "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
        "clang": subprocess.check_output(["clang", "--version"], text=True).splitlines()[0],
        "workloads": results,
    }, indent=2) + "\n")


if __name__ == "__main__":
    main()
