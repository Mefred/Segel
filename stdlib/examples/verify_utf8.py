#!/usr/bin/env python3
"""Validate the streaming UTF-8 example against Python's strict decoder."""

import argparse
import json
from pathlib import Path
import resource
import subprocess
import tempfile


MANIFEST = Path(__file__).resolve().parents[1] / "utf8-check.sgproject"


def status(data):
    try:
        data.decode("utf-8", errors="strict")
    except UnicodeDecodeError as error:
        return 2 if error.reason == "unexpected end of data" else 1
    return 0


def bound_stack():
    soft, hard = resource.getrlimit(resource.RLIMIT_STACK)
    limit = min(n for n in (soft, hard, 512 * 1024) if n != resource.RLIM_INFINITY)
    resource.setrlimit(resource.RLIMIT_STACK, (limit, hard))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=lambda path: Path(path).resolve(strict=True))
    parser.add_argument("--llvm", action="store_true")
    args = parser.parse_args()
    boundary = b"a" * 1023
    short = [b"", b"binary\0ascii", "segel µ Δ 😀".encode(), b"\xc0\x80", b"\x80"]
    crossing = [
        boundary + "😀".encode() + b"end", boundary + b"\xe2\x82",
        boundary + b"\xe0\x80\x81", boundary + b"\xed\xa0\x80",
        boundary + b"\xf4\x90\x80\x80",
    ]
    inputs = [(data, chunk) for data in short for chunk in (1, 7, 1024)]
    inputs += [(data, chunk) for data in crossing for chunk in (7, 1024)]
    cases = [{
        "args": ["stdin"],
        "host": {"input": list(data), "chunk": chunk},
        "expect": {"status": "return", "value": {"type": "i32", "value": status(data)}},
    } for data, chunk in inputs]
    for optimized in (False, True):
        result = subprocess.run(
            [args.compiler, "test-ir", MANIFEST],
            input=json.dumps({"function": "app::main", "optimized": optimized,
                              "first_failure": True, "cases": cases}),
            capture_output=True, text=True, timeout=10,
        )
        assert result.returncode == 0, (optimized, result.stdout, result.stderr)
    sustained = "".join(chr(point) for point in range(0x110000)
                        if not 0xd800 <= point <= 0xdfff).encode()
    routes = [[], ["--shared-ir"]]
    if args.llvm:
        routes.extend([["--backend=llvm"], ["--backend-fn=utf8::decode:llvm"]])
    with tempfile.TemporaryDirectory() as directory:
        executable = Path(directory) / "utf8-check"
        for flags in routes:
            subprocess.run([args.compiler, "build", *flags, MANIFEST, "-o", executable],
                           check=True, timeout=15)
            for data in [*short, *crossing, sustained, sustained + b"\xf0\x90\x80"]:
                run = subprocess.run([executable], input=data, capture_output=True,
                                     preexec_fn=bound_stack, timeout=5)
                assert (run.returncode, run.stdout, run.stderr) == (status(data), b"", b""), (
                    flags, len(data), run.returncode, run.stdout, run.stderr
                )
    print(f"Passed {len(cases)} cases per interpreter mode and {len(short) + len(crossing) + 2} cases per native route")


if __name__ == "__main__":
    main()
