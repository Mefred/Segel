"""Rebuild unmodified fill submissions with the current vector implementation."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import subprocess

from vector_tasks import LIBRARY, driver, pilot, save_report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("segel", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    if args.out.exists():
        parser.error("choose a new output path")
    data = args.archive.read_bytes()
    trace = json.loads(data)
    if sha256(Path(__file__).with_name("vector_tasks.py").read_bytes()).hexdigest() != trace["hashes"]["vector_tasks.py"]:
        parser.error("the original driver or oracle changed")
    rustc = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip())
    args.rust, args.goose, args.zig = rustc.parent.parent, None, None
    report = dict(original=sha256(data).hexdigest(), library=sha256(LIBRARY.encode()).hexdigest(),
                  compiler=sha256(args.segel.read_bytes()).hexdigest(),
                  rustc=subprocess.check_output([rustc, "-Vv"], text=True), results=[])
    for i, row in enumerate(trace["results"]):
        if "source" not in row:
            report["results"].append(dict(index=i, skipped=True))
            continue
        lane = row["lane"]
        program = driver(lane, row["task"], row["source"])
        result = pilot.build_and_test(args, lane, program, segel_flags=["--shared-ir"])
        report["results"].append(dict(index=i, lane=lane, task=row["task"], native=result,
                                      passed=pilot.passed(result), original_passed=row["passed"]))
        print(i, lane, row["task"], pilot.passed(result))
    save_report(args.out, report)


if __name__ == "__main__":
    main()
