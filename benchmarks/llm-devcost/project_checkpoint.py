"""Compare output-only repair feedback with one verified dependency value."""

import argparse
import hashlib
import json
from pathlib import Path
import random
import subprocess
import tempfile
import time
from types import SimpleNamespace

import project_local as local
import project_repair_replay as repair

project, matched = local.project, local.MATCHED
SCHEMA = {"type": "object", "properties": {name: {"type": "string"} for name in project.FUNCTIONS},
          "required": list(project.FUNCTIONS), "additionalProperties": False}


def observe(args, lane, sources, row):
    """Use one public counterexample and independently observe both functions."""
    if lane == "rust-source":
        return [repair.rust_witness(args, sources, [row], n)["feedback"]["actual"] for n in (1, 2)]
    with tempfile.TemporaryDirectory(prefix="segel-checkpoint-") as directory:
        directory = Path(directory)
        project.write_project(directory, sources, "fn main() -> i32 = 0;")
        with subprocess.Popen([args.segel, "session", directory / "project.sgproject"],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as session:
            reply = matched.request(session, {
                "op": "test_ir", "version": 1, "function": "app::decode",
                "observe": {"return_limit": 2}, "cases": [{"args": row[:2]}],
            })
            session.stdin.close()
    returns = reply["reply"]["cases"][0]["observations"]["returns"]
    assert [entry["function"] for entry in returns] == ["wire::word", "app::decode"]
    return [entry["value"]["value"] for entry in returns]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--seed", type=int, default=58192)
    parser.add_argument("--model", default="qwen2.5-coder:3b")
    args = parser.parse_args()
    if args.out.exists():
        parser.error("choose a new output")
    args.rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parent.parent
    options = {"temperature": 0.15, "seed": args.seed, "num_predict": 384, "num_thread": 8, "num_gpu": 0}
    models = matched.pilot.api(local.ENDPOINT, "/api/tags")["models"]
    report = {"metadata": {"model": next(model for model in models if model["name"] == args.model),
                           "server": matched.pilot.api(local.ENDPOINT, "/api/version"), "options": options,
                           "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
                           "schema": SCHEMA, "visible_cases": 16, "timeout": 60}, "results": []}
    rng = random.Random(args.seed)
    for task in ("seven_bit_groups", "tagged_counter"):
        rows = project.cases(task, args.seed)
        visible, holdout = rows[:16], rows[16:]
        # Use the first public case where both initial functions differ from the specification.
        row = next(r for r in visible if r[0] | (r[1] << 8) not in r[2:4])
        inputs = f"({row[0]}, {row[1]})"
        lanes = [(lane, checkpoint) for lane in ("rust-source", "segel-source") for checkpoint in (False, True)]
        rng.shuffle(lanes)
        for lane, checkpoint in lanes:
            started = time.monotonic_ns()
            sources = project.source(lane, {"wire": "return first | (second << 8);",
                                            "app": "return word(first, second);"})
            word, decoded = observe(args, lane, sources, row)
            text = project.prompt_for(lane, project.FORMATS[task][0], sources, visible)
            text += f"\nOn this revision decode{inputs} returned {decoded}, expected {row[3]}."
            if checkpoint:
                text += f" Its helper word{inputs} returned {word}, expected {row[2]}."
            generation = matched.ollama_generate(local.ENDPOINT, args.model, text, options, 60,
                                                  response_format=SCHEMA)
            record = {"task": task, "lane": lane, "checkpoint": checkpoint, "prompt": text,
                      "generation": generation, "cases": rows, "observed": [word, decoded], "solved": False}
            if generation["ok"]:
                try:
                    candidate = project.decode_envelope(generation["text"])
                except ValueError as error:
                    record["diagnostic"] = str(error)
                else:
                    development = project.native(args, lane, candidate, visible)
                    record["development"] = development
                    if matched.pilot.passed(development):
                        record["holdout"] = project.native(args, lane, candidate, holdout)
                        record["solved"] = matched.pilot.passed(record["holdout"])
                    else:
                        record["diagnostic"] = project.fail_feedback(development, visible)
            record["wall_ms"] = (time.monotonic_ns() - started) / 1e6
            report["results"].append(record)
            matched.save_report(args.out, report)
            print(task, lane, checkpoint, record["solved"], flush=True)


if __name__ == "__main__":
    main()
