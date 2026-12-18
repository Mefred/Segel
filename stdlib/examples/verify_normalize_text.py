#!/usr/bin/env python3
"""Compare the growable text application against Python's strict UTF-8 decoder."""

import argparse
import json
import shutil
import subprocess
import tempfile
from pathlib import Path

from verify_utf8 import bound_stack


MANIFEST = Path(__file__).resolve().parents[1] / "normalize-text.sgproject"
LIMIT = 4096
SIMULATED_IO_LIMIT = 4096
BOM = b"\xef\xbb\xbf"


def expected(data):
    if len(data) > LIMIT:
        return 2, b""
    try:
        text = data.decode("utf-8-sig", errors="strict")
    except UnicodeDecodeError:
        return 1, b""
    if text and not text.endswith("\n"):
        text += "\n"
    return 0, text.encode()


def ir_case(data, chunk, status, output, **host):
    return {
        "args": ["stdin", "stdout"],
        "host": {"input": list(data), "chunk": chunk, **host},
        "expect": {"status": "return", "value": {"type": "i32", "value": status}},
        "expect_stdout": list(output),
    }


def check_ir(compiler, manifest, cases):
    for optimized in (False, True):
        batch = {"function": "app::main", "optimized": optimized,
                 "first_failure": True, "cases": cases}
        result = subprocess.run(
            [compiler, "test-ir", manifest],
            input=json.dumps(batch), text=True, capture_output=True, timeout=15,
        )
        if result.returncode:
            report = json.loads(result.stdout) if result.stdout else {}
            failure = report.get("failure", {})
            raise AssertionError((manifest, optimized, failure.get("index"),
                                  failure.get("case", {}).get("result"), result.stderr))


def check_reference(compiler, manifest, cases):
    requests = [
        {"protocol": 1, "version": 1, "op": "probe_streams",
         "input": list(data), "chunk": 7}
        for data, _, _ in cases
    ]
    result = subprocess.run(
        [compiler, "session", manifest],
        input="".join(json.dumps(request) + "\n" for request in requests),
        text=True, capture_output=True, check=True, timeout=15,
    )
    for (data, status, output), line in zip(cases, result.stdout.splitlines(), strict=True):
        probe = json.loads(line)["probe"]
        assert probe["outcome"] == {"status": "return", "value": status}, (len(data), probe["outcome"])
        assert bytes(probe["output"]) == output, len(data)


def budget_manifest(directory, budget):
    contents = json.loads(MANIFEST.read_text())
    contents["heap_budget"] = budget
    for module in contents["modules"]:
        target = directory / module["path"]
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(MANIFEST.parent / module["path"], target)
    manifest = directory / MANIFEST.name
    manifest.write_text(json.dumps(contents))
    return manifest


def check_native(compiler, manifest, executable, profiles, cases):
    for flags in profiles:
        subprocess.run(
            [compiler, "build", *flags, manifest, "-o", executable],
            check=True, timeout=15,
        )
        for data, status, output in cases:
            result = subprocess.run(
                [executable], input=data, capture_output=True,
                preexec_fn=bound_stack, timeout=5,
            )
            assert (result.returncode, result.stdout, result.stderr) == (status, output, b""), (
                flags, len(data), result.returncode, result.stderr,
            )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=lambda path: Path(path).resolve(strict=True))
    parser.add_argument("--llvm", action="store_true")
    args = parser.parse_args()
    split_scalar = BOM + b"a" * 124 + "😀 café".encode()
    inputs = [
        b"", b"alpha\n", BOM, BOM + "café".encode(), b"a\0b",
        BOM + BOM, BOM + b"\n", BOM + b"\xff", b"a" * 127 + "€".encode(),
        "ࠀ𐀀\U0010ffff".encode(), b"\xc0\x80", b"\xf4\x90\x80\x80",
        split_scalar, b"a" * 128, b"b" * 129, b"c" * LIMIT,
        b"c" * (LIMIT - 1) + b"\n", b"x" * (LIMIT + 1),
        b"\x80", BOM + b"\xe2\x82", b"a" * 255 + b"\xed\xa0\x80",
    ]
    cases = [(data, *expected(data)) for data in inputs]
    simulated = [
        case for case in cases
        if len(case[0]) <= SIMULATED_IO_LIMIT and len(case[2]) <= SIMULATED_IO_LIMIT
    ]
    ir_cases = [
        ir_case(data, chunk, status, output)
        for data, status, output in simulated
        for chunk in (7, 128)
    ]
    ir_cases.append(ir_case(b"text", 1, 3, b"", stdout_closed=True))
    check_reference(args.compiler, MANIFEST, simulated)
    check_ir(args.compiler, MANIFEST, ir_cases)
    profiles = [["--shared-ir"], ["--shared-ir", "--no-opt"]]
    if args.llvm:
        profiles.extend([["--backend=llvm"], ["--backend-fn=vector::extend$u8:llvm"]])
    with tempfile.TemporaryDirectory() as temporary:
        directory = Path(temporary)
        exe = directory / "normalize-text"
        check_native(args.compiler, MANIFEST, exe, profiles, cases)
        insufficient = budget_manifest(directory, 144)
        failed = b"z" * 129
        check_reference(args.compiler, insufficient, [(failed, 4, b"")])
        check_ir(args.compiler, insufficient, [ir_case(failed, 7, 4, b"")])
        check_native(args.compiler, insufficient, exe, profiles, [(failed, 4, b"")])
    print(f"Passed {len(simulated) + 1} reference cases, {len(ir_cases) + 1} per IR mode, "
          f"and {len(cases) + 1} per native route")


if __name__ == "__main__":
    main()
