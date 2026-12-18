"""Held-out one-shot transformations from a borrowed slice into a growing vector."""
import argparse
import hashlib
from itertools import groupby
from pathlib import Path
import platform
import subprocess

from vector_tasks import LIBRARY, MODEL, OPTIONS, ROOT, URL, ollama_generate, pilot, save_report
from run import extract_code


SEEDS = [29117, 29118]
TASKS = {
    "changes": "Append the first sample of each run of equal consecutive samples. "
               "For [2,2,3,2,2] append [2,3,2].",
    "rises": "For each adjacent pair whose second sample is larger, append the positive "
             "difference (second minus first). For [4,2,5,6,6] append [3,1].",
}
INPUTS = [
    [], [7], [0, 0], [2, 1], [-1, 1], [91, 91, 2], [-4, -4, -1, -2, -2, 0, 0],
    [1, 2, 1, 2, 1, 2], [4] * 10, list(range(-8, 9)), list(range(9, -9, -1)),
    [7, 4, 4, -1, -9, -8, -8, -7, 1, 1, -4, 1],
]
SCAFFOLD = {
    "segel": """fn fill(samples: &[i32], initial: Vector<i32>) -> Vector<i32> {
    var items = initial;
    // IMPLEMENTATION
    return items;
}""",
    "rust": """fn fill(samples: &[i32], initial: Vec<i32>) -> Vec<i32> {
    let mut items = initial;
    // IMPLEMENTATION
    return items;
}""",
}


def expected(task, samples):
    if task == "changes":
        return [91] + [value for value, _ in groupby(samples)]
    if task == "rises":
        return [91] + [b - a for a, b in zip(samples, samples[1:]) if b > a]
    raise ValueError(task)


def driver(lane, task, source):
    checks = []
    for k, samples in enumerate(INPUTS, 1):
        result = expected(task, samples)
        if lane == "rust":
            checks.append(f"if fill(&{samples},vec![91]) != {result} {{std::process::exit({k});}}")
            continue
        checks.append(f"""with core::box<[i32]>(1) as data {{
            let initial = vector::<i32>(data).push::<i32>(91);
            let input: [i32; {max(1, len(samples))}] = {samples or [0]};
            let out = fill(&input[..{len(samples)}],initial);
            if out.failed || out.used != {len(result)} {{return {k};}}
            let items = &out.data;""")
        checks.extend(f"if items[{i}] != {v} {{return {k};}}" for i, v in enumerate(result))
        checks.append("}")
    if lane == "rust":
        return source + "\nfn main() {\n" + "\n".join(checks) + "\n}"
    return LIBRARY + "\n" + source + "\npub fn main()->i32 {\n" + "\n".join(checks) + "\nreturn 0;}"


def syntax(lane):
    if lane == "segel":
        return "samples.len", "items.push::<i32>"
    return "samples.len()", "items.push"


def prompt(lane, task):
    length, push = syntax(lane)
    return (f"Complete this {lane} function. Return just the statements for IMPLEMENTATION. "
            f"Preserve the existing elements. {TASKS[task]} Samples may be empty and are "
            "integers between -100 and 100. Assume enough memory. "
            f"Use for i in 0..{length} {{ ... }} and samples[i]. "
            f"Use {push}(value); to append an i32.\n\n{SCAFFOLD[lane]}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--controls-only", action="store_true")
    args = parser.parse_args()
    if args.out.exists():
        parser.error("choose a new output path")
    rustc = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip())
    args.rust, args.goose, args.zig = rustc.parent.parent, None, None
    files = [args.segel, Path(__file__), Path(__file__).with_name("vector_tasks.py"),
             ROOT / "stdlib/vector.sg"]
    report = dict(seeds=SEEDS, options=OPTIONS, timeout=90, host=platform.platform(),
                  cpu=next(s.split(":")[1].strip() for s in Path("/proc/cpuinfo").read_text().splitlines()
                           if s.startswith("model name")),
                  hashes={p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in files},
                  revision=subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
                  rustc=subprocess.check_output([rustc, "-Vv"], text=True), controls={}, results=[])

    def validate(lane, task, body):
        source = SCAFFOLD[lane].replace("// IMPLEMENTATION", body)
        return pilot.build_and_test(args, lane, driver(lane, task, source), segel_flags=["--shared-ir"])

    for lane in SCAFFOLD:
        length, push = syntax(lane)
        for task in TASKS:
            condition, value = (
                ("i == 0 || samples[i] != samples[i-1]", "samples[i]") if task == "changes"
                else ("i > 0 && samples[i] > samples[i-1]", "samples[i] - samples[i-1]")
            )
            body = f"for i in 0..{length} {{ if {condition} {{ {push}({value}); }} }}"
            valid = validate(lane, task, body)
            invalid = validate(lane, task, body.replace(f"{push}({value})", f"{push}(99)"))
            report["controls"][lane + "/" + task] = dict(valid=valid, invalid=invalid)
            save_report(args.out, report)
            first = next(i for i, xs in enumerate(INPUTS, 1) if len(expected(task, xs)) > 1)
            if not pilot.passed(valid) or invalid.get("validate", {}).get("status") != first:
                raise RuntimeError((lane, task, valid, invalid))
    if args.controls_only:
        return
    report["model"] = next(m for m in pilot.api(URL, "/api/tags")["models"] if m["name"] == MODEL)
    report["ollama"] = pilot.api(URL, "/api/version")
    for block, seed in enumerate(SEEDS):
        for index, task in enumerate(TASKS):
            for lane in (["rust", "segel"] if (index + block) % 2 else ["segel", "rust"]):
                request = prompt(lane, task)
                generation = ollama_generate(URL, MODEL, request, {**OPTIONS, "seed": seed}, 90)
                row = dict(lane=lane, task=task, seed=seed, prompt=request, generation=generation)
                if generation["ok"]:
                    row["body"] = extract_code(generation["text"])
                    row["native"] = validate(lane, task, row["body"])
                    row["passed"] = pilot.passed(row["native"])
                report["results"].append(row)
                save_report(args.out, report)
                print(lane, task, seed, row.get("passed", False), flush=True)


if __name__ == "__main__":
    main()
