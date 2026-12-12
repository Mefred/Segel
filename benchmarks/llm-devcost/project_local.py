"""Run the existing multi-module decoder maintenance task with a local Ollama model."""

import argparse
import fcntl
import hashlib
import json
from pathlib import Path
import platform
import random
import subprocess
from unittest.mock import patch

import project_maintenance as project

MATCHED = project.matched
ENDPOINT = "http://127.0.0.1:11434"
LANES = ("rust-source", "segel-source", "segel-statements")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--model", default="qwen2.5-coder:3b")
    parser.add_argument("--task", choices=tuple(project.FORMATS), default="seven_bit_groups")
    parser.add_argument("--seed", type=int, default=39014)
    parser.add_argument("--max-output", type=int, default=384)
    parser.add_argument("--constrain-envelope", action="store_true",
                        help="require the same two-string JSON object in every lane")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--controls-only", action="store_true")
    mode.add_argument("--resume", action="store_true")
    args = parser.parse_args()
    if args.max_output < 1:
        parser.error("provide a positive output allowance")
    args.lanes = LANES
    args.attempts, args.timeout, args.opencode = 2, 60, None
    args.rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parent.parent
    options = {"temperature": 0.15, "seed": args.seed, "num_predict": args.max_output,
               "num_thread": 8, "num_gpu": 0}
    schema = {
        "type": "object", "properties": {name: {"type": "string"} for name in project.FUNCTIONS},
        "required": list(project.FUNCTIONS), "additionalProperties": False,
    } if args.constrain_envelope else None
    metadata = {"model": args.model, "task": args.task, "options": options, "attempts": args.attempts,
                "timeout": args.timeout, "lanes": list(LANES), "endpoint": ENDPOINT,
                "platform": platform.platform(),
                "rustc": subprocess.check_output([args.rust / "bin/rustc", "--version"], text=True).strip(),
                "response_format": schema,
                "digests": {path.name: hashlib.sha256(path.read_bytes()).hexdigest()
                            for path in (args.segel, Path(project.__file__), Path(__file__))}}
    if not args.controls_only:
        models = MATCHED.pilot.api(ENDPOINT, "/api/tags")["models"]
        metadata["model_details"] = next(model for model in models if model["name"] == args.model)
        metadata["server"] = MATCHED.pilot.api(ENDPOINT, "/api/version")

    class LocalSession:
        def __init__(self, _cli, _directory, *, model):
            self.model = model
            self.original = None
            self.previous = ""

        def generate(self, prompt, timeout, retries):
            if self.original is None:
                self.original = evaluated = prompt
            else:
                evaluated = f"{self.original}\nPrevious output\n{self.previous}\n{prompt}"
            result = MATCHED.ollama_generate(ENDPOINT, self.model, evaluated, options, timeout,
                                             response_format=schema)
            self.previous = result.get("text", "")
            return {**result, "evaluated_prompt": evaluated}

    with args.out.with_suffix(args.out.suffix + ".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.resume:
            report = json.loads(args.out.read_text())
            if report["metadata"] != metadata:
                parser.error("resume requires the original compiler, harness, and model configuration")
        else:
            if args.out.exists():
                parser.error("choose a new output path or use --resume")
            report = {"metadata": metadata, "controls": project.controls(args, [args.task]), "results": []}
            MATCHED.save_report(args.out, report)
        if args.controls_only:
            return
        rows = project.cases(args.task, args.seed)
        lanes = list(LANES)
        random.Random(args.seed).shuffle(lanes)
        done = {row["lane"] for row in report["results"]}
        with patch.object(project.provider, "Session", LocalSession):
            for lane in lanes:
                if lane in done:
                    continue
                result = project.trial(args, lane, args.task, rows)
                report["results"].append({"lane": lane, "task": args.task, "cases": rows, **result})
                MATCHED.save_report(args.out, report)
                print(f"{args.task}/{lane}: {result['solved']}", flush=True)


if __name__ == "__main__":
    main()
