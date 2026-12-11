"""Compare two compiler revisions on the verified packet-table workload."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import random
import subprocess
import tempfile

from run import HERE, oracle, scalar


def artifact(path):
    data = path.read_bytes()
    return {"sha256": hashlib.sha256(data).hexdigest(), "size": len(data)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("before", "after", "output"):
        parser.add_argument(f"--{name}", type=lambda p: Path(p).resolve(), required=True)
    parser.add_argument("--samples", type=int, default=31)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--build-flag", action="append", default=[])
    parser.add_argument("--before-revision")
    parser.add_argument("--after-revision")
    parser.add_argument("--perf", action="store_true")
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("at least one paired sample is required")
    os.sched_setaffinity(0, {args.cpu})
    binaries = {"before": args.before, "after": args.after}
    source = HERE / "main.sg"
    expected = oracle()
    for values in (expected["totals"], expected["priorities"]):
        assert ", ".join(map(str, values)) in source.read_text()
    assert str(expected["accepted"]) in source.read_text()
    result = {"cpu": args.cpu, "cpu_before": scalar.cpu_state(args.cpu), "expected": expected,
              "compiler_revisions": {"before": args.before_revision, "after": args.after_revision},
              "build_flags": args.build_flag,
              "compilers": {lane: hashlib.sha256(path.read_bytes()).hexdigest()
                            for lane, path in binaries.items()},
              "order": [], "samples": {"before": [], "after": []}, "artifacts": {}}
    rng = random.Random(44728)
    env = os.environ.copy()
    with tempfile.TemporaryDirectory(prefix="segel-bounds-pair-") as temporary, tempfile.TemporaryFile() as log:
        directory = Path(temporary)
        if not args.build_flag:
            no_opt = {}
            for lane, compiler in binaries.items():
                output = directory / lane
                scalar.invoke([compiler, "build", "--no-opt", source, "-o", output], env, log)
                scalar.invoke([output], env, log)
                no_opt[lane] = artifact(output)
            assert no_opt["before"] == no_opt["after"]
            result["no_opt"] = no_opt["before"]
        for block in range(args.samples + 1):
            order = list(binaries)
            rng.shuffle(order)
            result["order"].append(order)
            for lane in order:
                output = directory / lane
                build = scalar.invoke([binaries[lane], "build", *args.build_flag, source, "-o", output], env, log)
                run = scalar.invoke([output], env, log)
                if block:
                    result["samples"][lane].append({"build": build, "run": run})
        result["artifacts"] = {lane: artifact(directory / lane) for lane in binaries}
        if args.perf:
            result["perf"] = {}
            for lane in binaries:
                counters = subprocess.run(
                    ["perf", "stat", "-x,", "-e", "instructions,cycles", "--", directory / lane],
                    capture_output=True, text=True,
                )
                result["perf"][lane] = {"status": counters.returncode, "counters": counters.stderr}
    result["cpu_after"] = scalar.cpu_state(args.cpu)
    args.output.write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()
