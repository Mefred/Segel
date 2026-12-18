"""Replay saved block responses with exactly one expected signature."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess

import matched


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path)
    parser.add_argument("segel", type=lambda path: Path(path).resolve(strict=True))
    args = parser.parse_args()
    data = json.loads(args.report.read_text())
    assert data["metadata"]["compiler_sha256"] == hashlib.sha256(args.segel.read_bytes()).hexdigest()
    args.rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parent.parent
    args.goose = args.zig = None
    args.corpus = data["metadata"]["corpus"]
    rows = []
    for row in data["results"]:
        workflow = row["workflow"]
        assert workflow in ("segel-terse", "rust-body")
        for attempt in row["attempts"]:
            if "output" not in attempt:
                continue
            output = attempt["output"]
            body = output.removeprefix(matched.HEADER)
            result = matched.native(args, workflow, matched.HEADER + body, row["cases"])
            rows.append(dict(task=row["task"], workflow=workflow, attempt=attempt["attempt"],
                             removed=output != body, passed=matched.pilot.passed(result), native=result))
    print(json.dumps(dict(report=args.report.name, results=rows), indent=2))


if __name__ == "__main__":
    main()
