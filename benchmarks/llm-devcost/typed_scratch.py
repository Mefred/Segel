"""Screen typed fallible scratch allocation against idiomatic Rust with local Qwen."""

import argparse
import hashlib
import json
from pathlib import Path
import random
import subprocess

from matched import pilot, save_report, scalar_driver
from run import extract_code, ollama_generate


ENDPOINT = "http://127.0.0.1:11434"
MODEL = "qwen2.5-coder:3b"
TASK = """Write only the function, with no main and no comments.
Build a histogram over the eight nibbles of the u32 x, including leading zeros.
Allocate exactly y mutable u16 counters initially zero using fallible heap storage.
For each nibble strictly below y, increment its counter. Ignore the others.
Return the sum of the squares of the counters as i32. Return 0 when y is zero.
The storage limit is 1,048,576 bytes. If the allocation exceeds that limit
or fails, return -1. Process the nibbles in an ordinary loop."""
CONTEXT = {
    "rust": """Signature: fn solve(x: u32, y: usize) -> i32
Use Vec::<u16>::new(), try_reserve_exact(y), and resize(y, 0).
Check y <= 524288 before calling the allocator.""",
    "segel": """Signature: fn solve(x: u32, y: usize) -> i32
Use with core::alloc<u16>(y) as counts { ... } else { return -1; }
The buffer starts at zero. Its built-in byte limit is 1,048,576.
Use var for mutable locals and semicolons after assignments and returns.
For loops use for i in 0usize..8 { ... }. Shift counts and indexes use usize.
Write casts as (expression) as T. Use counts[index] to read or write one element.""",
}
EXAMPLE = {
    "rust": """fn scratch_example(n: usize) -> i32 {
    if n > 524288 { return -1; }
    let mut scratch = Vec::<u16>::new();
    if scratch.try_reserve_exact(n).is_err() { return -1; }
    scratch.resize(n, 0);
    if scratch.is_empty() { return 0; }
    scratch[n - 1] = 12;
    scratch[n - 1] as i32
}""",
    "segel": """fn scratch_example(n: usize) -> i32 {
    with core::alloc<u16>(n) as scratch {
        if scratch.len == 0 { return 0; }
        scratch[n - 1] = 12;
        return scratch[n - 1] as i32;
    } else {
        return -1;
    }
}""",
}
SCAFFOLD = {
    "rust": """fn solve(x: u32, y: usize) -> i32 {
    if y > 524288 { return -1; }
    let mut counts = Vec::<u16>::new();
    if counts.try_reserve_exact(y).is_err() { return -1; }
    counts.resize(y, 0);
    /* IMPLEMENTATION */
}""",
    "segel": """fn solve(x: u32, y: usize) -> i32 {
    with core::alloc<u16>(y) as counts {
        /* IMPLEMENTATION */
    } else {
        return -1;
    }
}""",
}
FRAGMENT_TASK = """Fill IMPLEMENTATION with statements only. The enclosing code
already provides y zeroed u16 counters and handles allocation errors.
Build a histogram over the eight nibbles of the u32 x, including leading zeros.
For each nibble strictly below y, increment its counter. Ignore the others.
Return the sum of the squares of the counters as i32. Return 0 when y is zero.
Process the nibbles in an ordinary loop. Use a usize index.
The surrounding function and storage setup will be supplied as shown."""
SEEDS = (761142, 761143)


def oracle(value, bins):
    if bins > 524288:
        return -1
    counts = {}
    for digit in f"{value:08x}":
        index = int(digit, 16)
        if index < bins:
            counts[index] = counts.get(index, 0) + 1
    return sum(count * count for count in counts.values())


def held_out_cases(seed):
    rng = random.Random(seed)
    pairs = [(0, 0), (0, 1), (0xAAAA0000, 8), (0xABCDEF10, 16),
             (0xFFFFFFFF, 524288), (0xABCDEF10, 524289)]
    pairs.extend((rng.getrandbits(32), rng.randrange(25)) for _ in range(40))
    return [(x, y, oracle(x, y)) for x, y in pairs]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=lambda path: Path(path).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    presentation = parser.add_mutually_exclusive_group()
    presentation.add_argument("--example", action="store_true")
    presentation.add_argument("--scaffold", action="store_true")
    presentation.add_argument("--replay-scaffold", type=Path)
    args = parser.parse_args()
    if args.out.exists():
        parser.error("choose a new output path")
    rustc = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip())
    args.rust = rustc.parent.parent
    args.goose = args.zig = None
    compiler_sha256 = hashlib.sha256(args.segel.read_bytes()).hexdigest()
    if args.replay_scaffold:
        previous = json.loads(args.replay_scaffold.read_text())
        if previous["presentation"] != "scaffold" or previous["compiler_sha256"] != compiler_sha256:
            parser.error("use the original scaffold run and compiler")
        rows = []
        for row in previous["results"]:
            source = row.get("source", "")
            if source.startswith("fn solve("):
                lane, seed = row["lane"], row["seed"]
                native = pilot.build_and_test(args, lane, scalar_driver(lane, source, held_out_cases(seed)))
                rows.append({"lane": lane, "seed": seed, "source": source, "native": native,
                             "passed": pilot.passed(native)})
        save_report(args.out, {"compiler_sha256": compiler_sha256, "results": rows})
        return
    timeout = 60
    options = {"temperature": 0.15, "num_predict": 320, "num_thread": 8, "num_gpu": 0}
    tags = pilot.api(ENDPOINT, "/api/tags")["models"]
    report = {
        "model": next(item for item in tags if item["name"] == MODEL),
        "ollama": pilot.api(ENDPOINT, "/api/version"),
        "rustc": subprocess.check_output([rustc, "--version"], text=True).strip(),
        "compiler_sha256": compiler_sha256,
        "options": options,
        "seeds": list(SEEDS),
        "timeout": timeout,
        "presentation": "scaffold" if args.scaffold else "example" if args.example else "reference",
        "results": [],
    }
    for repetition, seed in enumerate(SEEDS):
        cases = held_out_cases(seed)
        lanes = ("rust", "segel") if repetition % 2 == 0 else ("segel", "rust")
        for lane in lanes:
            prompt = TASK + "\n\n" + CONTEXT[lane]
            if args.example:
                example = EXAMPLE[lane].replace("scratch_example", "solve").replace("(n: usize)", "(_x: u32, n: usize)")
                example_cases = [(0, n, value) for n, value in [(0, 0), (1, 12), (524288, 12), (524289, -1)]]
                control = pilot.build_and_test(args, lane, scalar_driver(lane, example, example_cases))
                if not pilot.passed(control):
                    raise RuntimeError(f"invalid {lane} example: {control}")
                prompt += "\n\nVerified example for a different operation:\n" + EXAMPLE[lane]
            elif args.scaffold:
                prompt = FRAGMENT_TASK + "\n\n" + SCAFFOLD[lane]
                if lane == "segel":
                    prompt += "\n\nUse var for mutable locals, for i in 0usize..8 for an exclusive range, and counts[index] for an element."
            generation = ollama_generate(ENDPOINT, MODEL, prompt, {**options, "seed": seed}, timeout)
            row = {"lane": lane, "seed": seed, "prompt": prompt, "generation": generation}
            if generation["ok"]:
                source = extract_code(generation["text"])
                row["source"] = source
                if args.scaffold:
                    source = SCAFFOLD[lane].replace("/* IMPLEMENTATION */", source, 1)
                row["native"] = pilot.build_and_test(args, lane, scalar_driver(lane, source, cases))
                row["passed"] = pilot.passed(row["native"])
            report["results"].append(row)
            save_report(args.out, report)
            print(lane, seed, row.get("passed", False), flush=True)


if __name__ == "__main__":
    main()
