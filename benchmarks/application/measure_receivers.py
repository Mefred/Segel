"""Measure named ownership, receiver chains and equivalent nested calls."""
import argparse
import json
import os
from pathlib import Path
import random
import statistics
import subprocess
import tempfile

from measure_headless import ROOT, measure, sha


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path)
    parser.add_argument("current", type=Path)
    args = parser.parse_args()
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {cpu})
    current = (ROOT / "examples/owned-methods.sg").read_text()
    previous = current.replace(
        "fn counter() -> Counter = Counter { cell: cell(), step: 2 };",
        "fn counter() -> Counter { let c = cell(); return Counter { cell: c, step: 2 }; }"
    ).replace("    if early {", "    var c = counter();\n    if early {").replace(
        "        return .Ok(counter().advance(stop()?).read());",
        "        c = advance(c, stop()?);\n        return .Ok(read(c));"
    ).replace("    return .Ok(counter().advance(1).advance(1).read());",
              "    c = advance(c, 1);\n    c = advance(c, 1);\n    return .Ok(read(c));")
    nested = current.replace("counter().advance(stop()?).read()", "read(advance(counter(), stop()?))").replace(
        "counter().advance(1).advance(1).read()", "read(advance(advance(counter(), 1), 1))")
    compilers = [args.previous.resolve(), args.current.resolve(), args.current.resolve()]
    lanes = [dict(compiler=sha(c), source=s, build=[], run=[])
             for c, s in zip(compilers, (previous, current, nested))]
    rng = random.Random(701)
    with (tempfile.TemporaryDirectory() as t, tempfile.TemporaryFile() as stdin,
          tempfile.TemporaryFile() as stdout):
        paths = [Path(t) / f"{n}.sg" for n in range(3)]
        for p, lane in zip(paths, lanes):
            p.write_text(lane["source"])
        for i in range(21):
            order = [0, 1, 2]
            rng.shuffle(order)
            for n in order:
                lane = lanes[n]
                exe = Path(t) / "exe"
                build = measure([compilers[n], "build", "--shared-ir", paths[n], "-o", exe], stdin, stdout, 0)
                run = measure([exe], stdin, stdout, 42)
                if i:
                    lane["build"].append(build)
                    lane["run"].append(run)
                lane.update(text=int(subprocess.check_output(["size", exe]).splitlines()[1].split()[0]),
                            binary=sha(exe))
        for lane in lanes:
            for group in ["build", "run"]:
                lane[group + "_median_us"] = statistics.median(a["wall_ns"] for a in lane[group]) / 1000
        print(json.dumps(dict(cpu=cpu, seed=701, flags=["--shared-ir"], lanes=lanes)))


if __name__ == "__main__":
    main()
