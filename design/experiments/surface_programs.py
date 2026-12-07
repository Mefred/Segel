"""Count whole application sources and optionally verify the reference binaries."""

import argparse
import csv
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import tiktoken
from tokenizers import Tokenizer

from count_tokens import QWEN_SHA256


SUITE = Path(__file__).resolve().with_name("surface-programs")
FIXTURES = ("mask-sum", "frame-decode", "borrow-update", "capability-relay")
SOURCES = {
    "segel-core": "core.segel", "segel-surface": "surface.segel", "rust": "main.rs",
    "goose": "main.goose", "c": "main.c", "cpp": "main.cpp", "zig": "main.zig",
}
ALTERNATIVES = {
    "mask-sum": {"surface-indexed": "surface-indexed.segel",
                 "surface-two-pass": "surface-two-pass.segel"},
    "borrow-update": {"surface-lexical": "surface-lexical.segel",
                      "surface-explicit": "surface-explicit.segel",
                      "surface-direct": "surface-direct.segel"},
    "frame-decode": {"goose-nonlocal": "nonlocal.goose"},
}


def count_sources(qwen_file):
    if hashlib.sha256(qwen_file.read_bytes()).hexdigest() != QWEN_SHA256:
        raise ValueError("Qwen vocabulary does not match the pinned checksum")
    qwen = Tokenizer.from_file(str(qwen_file))
    openai = [tiktoken.get_encoding(name) for name in ("o200k_base", "cl100k_base")]
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(["fixture", "variant", "utf8_bytes", "o200k_base", "cl100k_base",
                     "qwen3_4b", "sha256"])
    for fixture in FIXTURES:
        for variant, filename in (SOURCES | ALTERNATIVES.get(fixture, {})).items():
            source = (SUITE / fixture / filename).read_bytes()
            decoded = source.decode("utf-8")
            counts = [len(encoding.encode_ordinary(decoded)) for encoding in openai]
            counts.append(len(qwen.encode(decoded, add_special_tokens=False).ids))
            writer.writerow([fixture, variant, len(source), *counts,
                             hashlib.sha256(source).hexdigest()])


def compile_reference(variant, source, output, args, work, env):
    relative = str(source.relative_to(work))
    commands = {
        "c": ["gcc", "-std=c23", "-O2", "-Wall", "-Wextra", "-Werror", relative, "-o", str(output)],
        "cpp": ["g++", "-std=c++23", "-O2", "-Wall", "-Wextra", "-Werror", relative, "-o", str(output)],
        "rust": ["rustc", "--edition=2024", "-C", "overflow-checks=yes", "-O", relative, "-o", str(output)],
        "goose": [args.goose, "build", relative, "--offline", "--debug", "-o", str(output)],
        "zig": [args.zig, "build-exe", "-O", "ReleaseSafe", "-lc", relative, f"-femit-bin={output}"],
    }
    subprocess.run(commands[variant], cwd=work, env=env, check=True, timeout=120,
                   stdout=sys.stderr)


def try_run(executable, expected_code, expected_bytes, **kwargs):
    result = subprocess.run([executable], stderr=subprocess.PIPE, timeout=10, **kwargs)
    if (result.returncode, result.stdout) != (expected_code, expected_bytes):
        raise RuntimeError(f"{executable.name}: return {result.returncode}, "
                           f"stdout {result.stdout!r}, stderr {result.stderr!r}")


def verify(args):
    with tempfile.TemporaryDirectory(prefix="segel-surface-") as directory:
        work = Path(directory)
        env = dict(os.environ, GOOSE_HOME=str(work / "goose-cache"),
                   ZIG_GLOBAL_CACHE_DIR=str(work / "zig-global-cache"))
        shutil.copytree(SUITE, work / "fixtures")
        shim = work / "short-write.so"
        subprocess.run(["gcc", "-shared", "-fPIC", "fixtures/short_write.c", "-o", str(shim)],
                       cwd=work, check=True, timeout=15)
        for fixture in FIXTURES:
            for variant, filename in SOURCES.items():
                if variant.startswith("segel-"):
                    continue
                executable = work / f"{fixture}-{variant}"
                compile_reference(variant, work / "fixtures" / fixture / filename,
                                  executable, args, work, env)
                if fixture == "capability-relay":
                    try_run(executable, 0, b"ABCD", stdout=subprocess.PIPE)
                    with open("/dev/null", "rb") as unwritable:
                        try_run(executable, 3, None, stdout=unwritable)
                    try_run(executable, 3, b"A", stdout=subprocess.PIPE,
                            env=dict(os.environ, LD_PRELOAD=str(shim)))
                else:
                    try_run(executable, 0, b"", stdout=subprocess.PIPE)
                print(f"PASS {fixture}/{variant}", file=sys.stderr)
        executable = work / "frame-decode-goose-nonlocal"
        compile_reference("goose", work / "fixtures/frame-decode/nonlocal.goose",
                          executable, args, work, env)
        try_run(executable, 0, b"", stdout=subprocess.PIPE)
        print("PASS frame-decode/goose-nonlocal", file=sys.stderr)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("qwen_tokenizer", type=Path)
    parser.add_argument("--verify", action="store_true")
    parser.add_argument("--goose", default="goose")
    parser.add_argument("--zig", default="zig")
    args = parser.parse_args()
    count_sources(args.qwen_tokenizer)
    if args.verify:
        verify(args)


if __name__ == "__main__":
    main()
