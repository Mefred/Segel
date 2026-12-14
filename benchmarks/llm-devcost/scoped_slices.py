"""Screen shared and exclusive fixed-buffer windows with matched local inference."""

import argparse
import hashlib
import json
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
MARKER = "/* IMPLEMENTATION */"
SCAFFOLDS = {
    ("rust", "even_suffix_sum"): """fn solve(x: i32, y: i32) -> i32 {
        if y < 0 || y > 6 { return -1; }
        let data = [x, 3, 5, 7, 11, 13];
        let window = &data[y as usize..];
        /* IMPLEMENTATION */
    }""",
    ("rust", "cap_tail"): """fn solve(x: i32, y: i32) -> i32 {
        if y < 0 || y > 6 { return -1; }
        let mut data = [31, -4, 23, 9, 16, 0];
        let start = data.len() - y as usize;
        {
            let window = &mut data[start..];
            /* IMPLEMENTATION */
        }
        data.iter().sum()
    }""",
    ("segel", "even_suffix_sum"): """fn solve(x: i32, y: i32) -> i32 {
        if y < 0 || y > 6 { return -1; }
        let data = [x, 3, 5, 7, 11, 13];
        let start = y as usize;
        with &data[start..] as window {
            /* IMPLEMENTATION */
        }
    }""",
    ("segel", "cap_tail"): """fn solve(x: i32, y: i32) -> i32 {
        if y < 0 || y > 6 { return -1; }
        var data = [31, -4, 23, 9, 16, 0];
        let start = data.len - (y as usize);
        with &mut data[start..] as window {
            /* IMPLEMENTATION */
        }
        var total = 0;
        for i in 0usize..data.len { total += data[i]; }
        return total;
    }""",
}
CONTROL_FRAGMENTS = {
    ("rust", "even_suffix_sum"): "return window.iter().step_by(2).sum();",
    ("rust", "cap_tail"): "for value in window { *value = (*value).min(x); }",
    ("segel", "even_suffix_sum"): """var total = 0;
        for i in 0usize..window.len { if i % 2 == 0 { total += window[i]; } }
        return total;""",
    ("segel", "cap_tail"): "for i in 0usize..window.len { if window[i] > x { window[i] = x; } }",
}
FRAGMENT_TASKS = {
    "even_suffix_sum": "Return the sum of elements at even offsets in window, starting at offset zero. "
                       "An empty window sums to zero.",
    "cap_tail": "In window, replace every value above x with x. Let the surrounding function sum the array.",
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


def replay_declarations(args, trace, compiler_sha):
    data = trace.read_bytes()
    archived = json.loads(data)
    if archived["presentation"] not in ("scaffold", "scaffold-or-declaration"):
        raise ValueError("select a scaffold or flexible submission run")
    rows = []
    for trial in archived["results"]:
        source = trial.get("fragment", "")
        if not re.match(r"\s*fn\s+solve\s*\(", source):
            continue
        lane, task, seed = trial["lane"], trial["task"], trial["seed"]
        validation = pilot.build_and_test(args, lane, scalar_driver(lane, source, cases(task, seed)))
        rows.append({"lane": lane, "task": task, "seed": seed, "native": validation,
                     "passed": pilot.passed(validation)})
    save_report(args.out, {"compiler_sha256": compiler_sha,
                           "original_compiler_sha256": archived["compiler_sha256"],
                           "trace_sha256": hashlib.sha256(data).hexdigest(), "results": rows})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=lambda path: Path(path).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--scaffold", action="store_true", help="supply the guard and named view in both lanes")
    mode.add_argument("--scaffold-or-declaration", action="store_true",
                      help="supply the same scaffold and accept either statements or a complete declaration")
    mode.add_argument("--replay-declarations", type=Path, help="validate unchanged declarations from a scaffold run")
    args = parser.parse_args()
    if args.out.exists():
        parser.error("choose a new output path")
    rustc = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip())
    args.rust, args.goose, args.zig = rustc.parent.parent, None, None
    compiler_sha = hashlib.sha256(args.segel.read_bytes()).hexdigest()
    if args.replay_declarations:
        replay_declarations(args, args.replay_declarations, compiler_sha)
        return
    tags = pilot.api(ENDPOINT, "/api/tags")["models"]
    scaffolded = args.scaffold or args.scaffold_or_declaration
    report = {
        "model": next(item for item in tags if item["name"] == MODEL),
        "ollama": pilot.api(ENDPOINT, "/api/version"),
        "host": platform.platform(), "options": OPTIONS, "timeout": TIMEOUT,
        "seeds": list(SEEDS), "script_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "compiler_sha256": compiler_sha,
        "rustc": subprocess.check_output([rustc, "--version"], text=True).strip(),
        "presentation": "scaffold-or-declaration" if args.scaffold_or_declaration else
                        "scaffold" if args.scaffold else "source",
        "controls": {}, "results": [],
    }
    for (lane, task), scaffold in SCAFFOLDS.items():
        source = scaffold.replace(MARKER, CONTROL_FRAGMENTS[lane, task])
        validation = pilot.build_and_test(args, lane, scalar_driver(lane, source, cases(task, SEEDS[0])))
        if not pilot.passed(validation):
            raise RuntimeError((lane, task, validation))
        report["controls"][f"{task}/{lane}"] = validation
    for block, seed in enumerate(SEEDS):
        for task_index, (task, specification) in enumerate(TASKS.items()):
            lanes = ("segel", "rust") if (block + task_index) % 2 else ("rust", "segel")
            for lane in lanes:
                scaffold = SCAFFOLDS[lane, task]
                if scaffolded:
                    delivery = ("Return statements for IMPLEMENTATION or the complete solve function using this scaffold."
                                if args.scaffold_or_declaration else
                                "Replace IMPLEMENTATION with statements only. Do not repeat the surrounding function.")
                    prompt = f"{delivery}\n{FRAGMENT_TASKS[task]}\n{REFERENCE[lane]}\n\n{scaffold}"
                else:
                    prompt = f"{HEADER}{DOMAIN}{specification}\n{CONTEXT[lane, task == 'cap_tail']}\n{REFERENCE[lane]}"
                generated = ollama_generate(ENDPOINT, MODEL, prompt, {**OPTIONS, "seed": seed}, TIMEOUT)
                row = {"task": task, "seed": seed, "lane": lane, "prompt": prompt, "generation": generated}
                if generated["ok"]:
                    source = extract_code(generated["text"])
                    if scaffolded:
                        row["fragment"] = source
                        declaration = args.scaffold_or_declaration and re.match(r"\s*fn\s+solve\s*\(", source)
                        if not declaration:
                            source = scaffold.replace(MARKER, source, 1)
                        row["delivery"] = "declaration" if declaration else "statements"
                    else:
                        pattern = r"\bwith\s+&" if lane == "segel" else r"&\s*(?:mut\s+)?\w+\["
                        row["used_scoped_slice"] = bool(re.search(pattern, source))
                    row["source"] = source
                    row["native"] = pilot.build_and_test(args, lane, scalar_driver(lane, source, cases(task, seed)))
                    row["passed"] = pilot.passed(row["native"])
                report["results"].append(row)
                save_report(args.out, report)
                print(task, seed, lane, row.get("passed", False), flush=True)


if __name__ == "__main__":
    main()
