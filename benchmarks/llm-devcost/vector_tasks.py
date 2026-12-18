"""Matched one-shot updates to an existing dynamic collection."""
import argparse
import hashlib
from pathlib import Path
import platform
import re
import subprocess

from matched import pilot, save_report
from run import extract_code, ollama_generate

ROOT = Path(__file__).resolve().parents[2]
LIBRARY = (ROOT / "stdlib/vector.sg").read_text()
URL = "http://127.0.0.1:11439"
MODEL = "qwen2.5-coder:3b"
SEEDS = [18121, 18122]
OPTIONS = dict(num_thread=8, num_gpu=0, num_predict=256, temperature=0.15)
TASKS = {
    "evens": "For i from 0 inclusive to n exclusive, append x+i only when i is even.",
    "mirror": "For i from 0 inclusive to n exclusive, append x+i followed by x-i, in that order.",
}
SCAFFOLD = {
    "segel": """fn fill(x: i32, n: i32, initial: Vector<i32>) -> Vector<i32> {
    var items = initial;
    // IMPLEMENTATION
    return items;
}""",
    "rust": """fn fill(x: i32, n: i32, initial: Vec<i32>) -> Vec<i32> {
    let mut items = initial;
    // IMPLEMENTATION
    return items;
}""",
}
REFERENCE = {
    "segel": "Use items = items.push::<i32>(value); to append an i32. The call consumes and returns the vector.",
    "rust": "Use items.push(value); to append an i32. The call mutates the vector.",
}


def cases(task):
    for x in [-10, 0, 7]:
        for n in [0, 1, 2, 3, 6, 9]:
            tail = (list(range(x, x+n, 2)) if task == "evens" else
                    [v for i in range(n) for v in [x+i, x-i]])
            yield x, n, [91] + tail


def driver(lane, task, source):
    if lane == "rust":
        checks = [f"if fill({x},{n},vec![91]) != {result} {{std::process::exit({k});}}"
                  for k, (x, n, result) in enumerate(cases(task), 1)]
        return source + "\nfn main() {\n" + "\n".join(checks) + "\n}"
    checks = []
    for k, (x, n, result) in enumerate(cases(task), 1):
        checks.append(f"""with core::box<[i32]>(1) as data {{
            let initial = vector::<i32>(data).push::<i32>(91);
            let out = fill({x},{n},initial);
            if out.failed || out.used != {len(result)} {{return {k};}}
            let items = &out.data;""")
        checks.extend(f"if items[{i}] != {v} {{return {k};}}" for i, v in enumerate(result))
        checks.append("}")
    return LIBRARY + "\n" + source + "\npub fn main()->i32 {\n" + "\n".join(checks) + "\nreturn 0;}"


def candidate(lane, text):
    fragment = extract_code(text)
    if re.match(r"\s*(pub\s+)?fn\s+fill\s*\(", fragment):
        return fragment
    return SCAFFOLD[lane].replace("// IMPLEMENTATION", fragment)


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
    report = dict(seeds=SEEDS, options=OPTIONS, timeout=90, host=platform.platform(),
                  cpu=next(s.split(":")[1].strip() for s in Path("/proc/cpuinfo").read_text().splitlines()
                           if s.startswith("model name")),
                  hashes={p.name: hashlib.sha256(p.read_bytes()).hexdigest()
                          for p in [args.segel, Path(__file__), ROOT / "stdlib/vector.sg"]},
                  revision=subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
                  rustc=subprocess.check_output([rustc, "-Vv"], text=True), controls={}, results=[])

    def validate(lane, task, source):
        return pilot.build_and_test(args, lane, driver(lane, task, source), segel_flags=["--shared-ir"])

    for lane in SCAFFOLD:
        push = "items.push(x + i);" if lane == "rust" else "items = items.push::<i32>(x + i);"
        for task in TASKS:
            stmt = ("if i % 2 == 0 { " + push + " }" if task == "evens"
                    else push + " " + push.replace("+", "-"))
            control = candidate(lane, "for i in 0..n { " + stmt + " }")
            valid = validate(lane, task, control)
            invalid = validate(lane, task, candidate(lane, ""))
            report["controls"][lane + "/" + task] = dict(valid=valid, invalid=invalid)
            if not pilot.passed(valid) or invalid.get("validate", {}).get("status") != 2:
                raise RuntimeError((lane, task, valid, invalid))
    save_report(args.out, report)
    if args.controls_only:
        return
    report["model"] = next(m for m in pilot.api(URL, "/api/tags")["models"] if m["name"] == MODEL)
    report["ollama"] = pilot.api(URL, "/api/version")
    for block, seed in enumerate(SEEDS):
        for index, (task, description) in enumerate(TASKS.items()):
            for lane in (["rust", "segel"] if (index + block) % 2 else ["segel", "rust"]):
                prompt = (f"Complete this {lane} function. Return just the statements for IMPLEMENTATION "
                          "or the complete fill function. Preserve the existing elements. "
                          f"{description} Assume -10 <= x <= 10, 0 <= n <= 9 and enough memory. "
                          f"Use for i in 0..n {{ ... }}. {REFERENCE[lane]}\n\n{SCAFFOLD[lane]}")
                generation = ollama_generate(URL, MODEL, prompt, {**OPTIONS, "seed": seed}, 90)
                row = dict(lane=lane, task=task, seed=seed, prompt=prompt, generation=generation)
                if generation["ok"]:
                    row["source"] = candidate(lane, generation["text"])
                    row["native"] = validate(lane, task, row["source"])
                    row["passed"] = pilot.passed(row["native"])
                report["results"].append(row)
                save_report(args.out, report)
                print(lane, task, seed, row.get("passed", False), flush=True)


if __name__ == "__main__":
    main()
