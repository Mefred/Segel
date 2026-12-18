"""Paired end-to-end transform builds and runs. Emit raw measurements as JSON."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import struct
import subprocess
import sys
import tempfile

from measure_headless import ROOT, measure, sha

sys.path.insert(0, str(ROOT / "stdlib/examples"))
from verify_transform import MANIFEST, FULL, cases, expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=lambda path: Path(path).resolve(strict=True))
    parser.add_argument("--trials", type=int, default=11)
    args = parser.parse_args()
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {cpu})
    rng = random.Random(8213)
    control = Path(__file__).resolve().with_name("transform.rs")
    rust = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()) / "bin/rustc"
    commands = {
        "shared": [args.compiler, "build", "--shared-ir", MANIFEST],
        "llvm": [args.compiler, "build", "--backend=llvm", MANIFEST],
        "mixed": [args.compiler, "build", "--backend-fn=app::step:llvm", MANIFEST],
        "rust": [rust, "--edition=2024", "-O", "-C", "overflow-checks=yes",
                 "-C", "strip=symbols", control],
    }
    files = [control, MANIFEST, *(MANIFEST.parent / m["path"]
                                 for m in json.loads(MANIFEST.read_text())["modules"])]
    _, oracle = expected(FULL)
    report = dict(
        trials=args.trials, cpu=cpu, seed=8213, platform=platform.platform(),
        hardware=next(s.split(":")[1].strip() for s in Path("/proc/cpuinfo").read_text().splitlines()
                      if s.startswith("model name")),
        compiler_sha256=sha(args.compiler),
        versions={tool: subprocess.check_output([tool, flag], text=True)
                  for tool, flag in [("rustc", "-Vv"), ("clang", "--version"), ("cc", "--version")]},
        sources={str(p.relative_to(ROOT)): sha(p) for p in files},
        flags={name: cmd[1:-1] for name, cmd in commands.items()},
        input_hex=FULL.hex(), output_sha256=hashlib.sha256(oracle).hexdigest(),
        hits=struct.unpack_from("<I", oracle)[0], orders=[], results={},
    )
    with (tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryFile() as stdin,
          tempfile.TemporaryFile() as stdout):
        stdin.write(FULL)
        stdin.flush()
        for name, command in commands.items():
            binary = Path(tmp) / name
            subprocess.run([*command, "-o", binary], check=True, timeout=30)
            for data, code, output in cases() + [(FULL, 0, oracle)]:
                run = subprocess.run([binary], input=data, capture_output=True, timeout=10)
                assert (run.returncode, run.stdout, run.stderr) == (code, output, b""), (name, data)
            report["results"][name] = dict(build=[], run=[])
        for _ in range(args.trials):
            order = list(commands)
            rng.shuffle(order)
            report["orders"].append(order)
            for name in order:
                binary = Path(tmp) / name
                binary.unlink()
                result = report["results"][name]
                build = measure([*commands[name], "-o", binary], stdin, stdout, 0)
                build["elf_bytes"] = binary.stat().st_size
                result["build"].append(build)
                sample = measure([binary], stdin, stdout, 0)
                stdout.seek(0)
                actual = stdout.read()
                sample["different_bytes"] = sum(a != b for a, b in zip(actual, oracle, strict=True))
                result["run"].append(sample)
                if actual != oracle:
                    print(json.dumps(report, indent=2), flush=True)
                    raise AssertionError((name, sample))
        peak = Path(tmp) / "peak"
        subprocess.run(["cc", "-O2", ROOT / "benchmarks/tools/peak-rss.c", "-o", peak], check=True)
        for name, command in commands.items():
            binary = Path(tmp) / name
            samples = report["results"][name]
            for group in ("compiler", "program"):
                values = samples[group + "_hwm_kib"] = []
                for _ in range(5):
                    if group == "compiler":
                        binary.unlink()
                        argv = [*command, "-o", binary]
                    else:
                        argv = [binary]
                    run = subprocess.run([peak, *argv], input=FULL, check=True,
                                         capture_output=True, timeout=30)
                    assert run.stderr == (oracle if group == "program" else b"")
                    values.append(int(run.stdout))
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
