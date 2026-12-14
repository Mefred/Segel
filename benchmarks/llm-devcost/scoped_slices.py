"""Screen shared and exclusive fixed-buffer windows with matched local inference."""

import argparse
import hashlib
from pathlib import Path
import platform
import random
import re
import subprocess

from matched import pilot, save_report, scalar_driver
from run import extract_code, ollama_generate


ENDPOINT = "http://127.0.0.1:11434"
MODEL = "qwen2.5-coder:3b"
SEEDS = (247501, 247502)
OPTIONS = {"temperature": 0.15, "num_predict": 320, "num_thread": 8, "num_gpu": 0}
TIMEOUT = 60
HEADER = "Write only fn solve(x: i32, y: i32) -> i32. No main or comments.\n"
DOMAIN = "Return -1 if y is outside 0..=6. Valid inputs for x are -100 through 100.\n"
TASKS = {
    "even_suffix_sum": (
        "Start with the fixed array [x, 3, 5, 7, 11, 13]. Use the suffix beginning at index y. "
        "Return the sum of elements at even offsets within that suffix, starting at offset zero. "
        "An empty suffix sums to zero."
    ),
    "cap_tail": (
        "Start with the fixed array [31, -4, 23, 9, 16, 0]. For each of the last y entries that "
        "exceeds x, replace it with x. Return the sum of the entire array after the changes."
    ),
}
CONTEXT = {
    ("rust", False): "Borrow the suffix with let window = &data[start..]; and use window.len().",
    ("rust", True): "Borrow the suffix with let window = &mut data[start..]; and use window.len().",
    ("segel", False): "Borrow the suffix with with &data[start..] as window { ... } and use window.len.",
    ("segel", True): "Borrow the suffix with with &mut data[start..] as window { ... } and use window.len.",
}
REFERENCE = {
    "rust": "Convert an in-range index with y as usize. Use let mut for mutable bindings.",
    "segel": "Convert an in-range index with y as usize. Use var for mutable bindings and let for immutable ones. "
             "Write index loops as for i in 0usize..window.len { ... }. Use semicolons after assignments and returns.",
}
CONTROLS = {
    ("rust", "even_suffix_sum"): """fn solve(x: i32, y: i32) -> i32 {
        if y < 0 || y > 6 { return -1; }
        let data = [x, 3, 5, 7, 11, 13];
        let window = &data[y as usize..];
        window.iter().step_by(2).sum()
    }""",
    ("rust", "cap_tail"): """fn solve(x: i32, y: i32) -> i32 {
        if y < 0 || y > 6 { return -1; }
        let mut data = [31, -4, 23, 9, 16, 0];
        let start = data.len() - y as usize;
        for value in &mut data[start..] { *value = (*value).min(x); }
        data.iter().sum()
    }""",
    ("segel", "even_suffix_sum"): """fn solve(x: i32, y: i32) -> i32 {
        if y < 0 || y > 6 { return -1; }
        let data = [x, 3, 5, 7, 11, 13];
        let start = y as usize;
        with &data[start..] as window {
            var total = 0;
            for i in 0usize..window.len { if i % 2 == 0 { total += window[i]; } }
            return total;
        }
    }""",
    ("segel", "cap_tail"): """fn solve(x: i32, y: i32) -> i32 {
        if y < 0 || y > 6 { return -1; }
        var data = [31, -4, 23, 9, 16, 0];
        let start = data.len - (y as usize);
        with &mut data[start..] as window {
            for i in 0usize..window.len { if window[i] > x { window[i] = x; } }
        }
        var total = 0;
        for i in 0usize..data.len { total += data[i]; }
        return total;
    }""",
}


def cases(task, seed):
    def expected(x, y):
        if y < 0 or y > 6:
            return -1
        if task == "even_suffix_sum":
            return sum([x, 3, 5, 7, 11, 13][y::2])
        data = [31, -4, 23, 9, 16, 0]
        return sum(data[:6 - y]) + sum(min(x, value) for value in data[6 - y:])

    rng = random.Random(seed)
    pairs = [(x, y) for x in (-100, -4, 0, 23, 100) for y in range(-1, 8)]
    pairs.extend((rng.randrange(-100, 101), rng.randrange(-2, 9)) for _ in range(24))
    return [(x, y, expected(x, y)) for x, y in pairs]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=lambda path: Path(path).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    if args.out.exists():
        parser.error("choose a new output path")
    rustc = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip())
    args.rust, args.goose, args.zig = rustc.parent.parent, None, None
    tags = pilot.api(ENDPOINT, "/api/tags")["models"]
    report = {
        "model": next(item for item in tags if item["name"] == MODEL),
        "ollama": pilot.api(ENDPOINT, "/api/version"),
        "host": platform.platform(), "options": OPTIONS, "timeout": TIMEOUT,
        "seeds": list(SEEDS), "script_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
        "rustc": subprocess.check_output([rustc, "--version"], text=True).strip(),
        "controls": {}, "results": [],
    }
    for (lane, task), source in CONTROLS.items():
        validation = pilot.build_and_test(args, lane, scalar_driver(lane, source, cases(task, SEEDS[0])))
        if not pilot.passed(validation):
            raise RuntimeError((lane, task, validation))
        report["controls"][f"{task}/{lane}"] = validation
    for block, seed in enumerate(SEEDS):
        for task_index, (task, specification) in enumerate(TASKS.items()):
            lanes = ("segel", "rust") if (block + task_index) % 2 else ("rust", "segel")
            for lane in lanes:
                prompt = f"{HEADER}{DOMAIN}{specification}\n{CONTEXT[lane, task == 'cap_tail']}\n{REFERENCE[lane]}"
                generated = ollama_generate(ENDPOINT, MODEL, prompt, {**OPTIONS, "seed": seed}, TIMEOUT)
                row = {"task": task, "seed": seed, "lane": lane, "prompt": prompt, "generation": generated}
                if generated["ok"]:
                    source = extract_code(generated["text"])
                    row["source"] = source
                    pattern = r"\bwith\s+&" if lane == "segel" else r"&\s*(?:mut\s+)?\w+\["
                    row["used_scoped_slice"] = bool(re.search(pattern, source))
                    row["native"] = pilot.build_and_test(args, lane, scalar_driver(lane, source, cases(task, seed)))
                    row["passed"] = pilot.passed(row["native"])
                report["results"].append(row)
                save_report(args.out, report)
                print(task, seed, lane, row.get("passed", False), flush=True)


if __name__ == "__main__":
    main()
