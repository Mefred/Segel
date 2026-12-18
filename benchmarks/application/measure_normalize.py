"""Compare fresh compiler processes and startup-inclusive normalized text runs."""
import argparse
import json
import os
from pathlib import Path
import platform
import random
import shutil
import statistics
import subprocess
import sys
import tempfile

from measure_headless import ROOT, measure, sha

sys.path.insert(0, str(ROOT / "stdlib/examples"))
from verify_normalize_text import expected, MANIFEST, BOM

BASE = "3ac88a9"
DATA = BOM + "café".encode() * 818 + b"end"
assert len(DATA) == 4096


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("old", type=Path)
    parser.add_argument("current", type=Path)
    parser.add_argument("--trials", type=int, default=15)
    parser.add_argument("--baseline", default=BASE)
    args = parser.parse_args()
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {cpu})
    rng = random.Random(4201)
    rust = Path(shutil.which("rustc"))
    profiles = ["previous", "buffer", "llvm", "rust"]
    report = dict(cpu=cpu, trials=args.trials, seed=4201, platform=platform.platform(),
                  hardware=next(s.split(":")[1].strip() for s in Path("/proc/cpuinfo").read_text().splitlines()
                                if s.startswith("model name")),
                  previous=args.baseline, compiler_sha256=[sha(args.old), sha(args.current)],
                  rust=subprocess.check_output([rust, "-Vv"], text=True),
                  profiles=profiles, orders=[], results={})
    with (tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryFile() as stdin,
          tempfile.TemporaryFile() as stdout):
        old = Path(tmp) / MANIFEST.name
        baseline = subprocess.check_output(["git", "show", f"{args.baseline}:stdlib/{MANIFEST.name}"], cwd=ROOT)
        for name in [MANIFEST.name] + [m["path"] for m in json.loads(baseline)["modules"]]:
            path = old.parent / name
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(subprocess.check_output(["git", "show", f"{args.baseline}:stdlib/{name}"], cwd=ROOT))
        commands = [[args.old.resolve(), "build", "--shared-ir", old],
                    [args.current.resolve(), "build", "--shared-ir", MANIFEST],
                    [args.current.resolve(), "build", "--backend=llvm", MANIFEST],
                    [rust, "-O", "-C", "overflow-checks=yes", "-C", "strip=symbols",
                     Path(__file__).with_name("normalize.rs")]]
        binaries = [Path(tmp) / p for p in profiles]
        stdin.write(DATA)
        stdin.flush()
        samples = report["results"]
        for i, profile in enumerate(profiles):
            measure(commands[i] + ["-o", binaries[i]], stdin, stdout, 0)
            for data in [DATA, b"", b"x"*4097, b"\xff", BOM, b"a\0b", b"a\n", b"b"*129]:
                result = subprocess.run([binaries[i]], input=data, capture_output=True, timeout=5)
                assert (result.returncode, result.stdout) == expected(data) and not result.stderr
            samples[profile] = dict(build=[], run=[], bytes=binaries[i].stat().st_size,
                                    sha256=sha(binaries[i]))
        for _ in range(args.trials):
            order = list(range(len(profiles)))
            rng.shuffle(order)
            report["orders"].append(order)
            for i in order:
                samples[profiles[i]]["build"].append(measure(commands[i] + ["-o", binaries[i]], stdin, stdout, 0))
            for i in reversed(order):
                samples[profiles[i]]["run"].append(measure([binaries[i]], stdin, stdout, 0))
                stdout.seek(0)
                assert stdout.read() == expected(DATA)[1]
        peak = Path(tmp) / "peak"
        subprocess.run(["cc", "-O2", ROOT / "benchmarks/tools/peak-rss.c", "-o", peak], check=True)
        for binary, row in zip(binaries, samples.values(), strict=True):
            row["vm_hwm_kib"] = []
            for _ in range(5):
                result = subprocess.run([peak, binary], input=DATA, capture_output=True,
                                        check=True, timeout=5)
                assert result.stderr == expected(DATA)[1]
                row["vm_hwm_kib"].append(int(result.stdout))
            for group in ("build", "run"):
                row[group+"_median_us"] = statistics.median(s["wall_ns"] for s in row[group]) / 1000
    print(json.dumps(report, separators=(",", ":")))


if __name__ == "__main__":
    main()
