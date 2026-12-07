"""Pair the scalar checksum before and after the range latch proof."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import random
import subprocess
import tempfile

from run import HERE, invoke, validate_digest


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--blocks", type=int, default=24)
    args = parser.parse_args()
    if args.blocks < 1:
        parser.error("at least one block is required")
    compilers = {"before": args.before.resolve(strict=True), "after": args.after.resolve(strict=True)}
    expected = validate_digest()
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {cpu})
    env = os.environ.copy()
    metadata = {"oracle": expected, "cpu": cpu, "source_sha256": digest(HERE / "main.sg"),
                "compiler_sha256": {name: digest(path) for name, path in compilers.items()}}
    with tempfile.TemporaryDirectory(prefix="segel-latch-") as directory, tempfile.TemporaryFile() as log:
        work = Path(directory)
        results = {name: {"builds": [], "runs": []} for name in compilers}
        rng = random.Random(864122)
        order = list(compilers)
        for block in range(args.blocks + 1):
            rng.shuffle(order)
            for name in order:
                executable = work / name
                executable.unlink(missing_ok=True)
                build = invoke([compilers[name], "build", HERE / "main.sg", "-o", executable], env, log)
                execution = invoke([executable], env, log)
                entry = results[name]
                if block == 0:
                    symbols = subprocess.check_output(["nm", "-S", "--radix=d", executable], text=True)
                    entry["entry_bytes"] = next(int(line.split()[1]) for line in symbols.splitlines()
                                                if line.split()[-1] == "segel_entry")
                    entry["executable_bytes"] = executable.stat().st_size
                else:
                    entry["builds"].append(build)
                    entry["runs"].append(execution)
    print(json.dumps(metadata | {"results": results}, indent=2))


if __name__ == "__main__":
    main()
