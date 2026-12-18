#!/usr/bin/env python3
"""Independent scalar oracle for the binary32 point transform."""
import argparse
from ctypes import c_float
import json
from pathlib import Path
import shutil
import struct
import tempfile

from verify_normalize_text import check_ir, check_native, check_reference, ir_case

MANIFEST = Path(__file__).resolve().parents[1] / "transform.sgproject"
FULL = struct.pack("<HH", 32768, 64)


def f32(x):
    return c_float(x).value


def expected(data):
    if len(data) < 4:
        return 3, b""
    count, steps = struct.unpack_from("<HH", data)
    if count > 32768 or steps > 64:
        return 4, b""
    c, s = f32(0.9998), f32(0.02)
    hits = 0
    output = bytearray()
    # Traverse each trajectory independently, rounding every operation.
    for i in range(count):
        x, y = (i % 256) / 8 - 16, (i // 256) / 8 - 8
        for frame in range(steps):
            x, y = (f32(f32(f32(c*x) - f32(s*y)) + 1/64),
                    f32(f32(f32(s*x) + f32(c*y)) - 1/32))
            dx, dy = f32(x - (frame/4 - 8)), f32(y - 1)
            hits += f32(f32(dx*dx) + f32(dy*dy)) <= 25
        output.extend(struct.pack("<ff", x, y))
    return 0, struct.pack("<I", hits) + output


def cases():
    inputs = [b"", b"\x00\x01\x02"] + [
        struct.pack("<HH", n, steps) for n, steps in [
            (0, 0), (1, 0), (3, 1), (5, 64), (264, 3), (32769, 0), (1, 65)
        ]
    ]
    return [(data, *expected(data)) for data in inputs]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("--llvm", action="store_true")
    args = parser.parse_args()
    compiler = args.compiler.resolve(strict=True)
    profiles = [["--shared-ir"], ["--shared-ir", "--no-opt"]]
    if args.llvm:
        profiles += [["--backend=llvm"], ["--backend-fn=app::step:llvm"]]
    small = cases()
    check_reference(compiler, MANIFEST, small)
    check_ir(compiler, MANIFEST, [ir_case(data, 3, code, out) for data, code, out in small])
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        exe = directory / "transform"
        check_native(compiler, MANIFEST, exe, profiles, small + [(FULL, *expected(FULL))])
        # One byte short of the allocation for one point and its header.
        project = json.loads(MANIFEST.read_text())
        project["heap_budget"] = 15
        for module in project["modules"]:
            target = directory / module["path"]
            target.parent.mkdir(exist_ok=True)
            shutil.copyfile(MANIFEST.parent / module["path"], target)
        limited = directory / MANIFEST.name
        limited.write_text(json.dumps(project))
        data = struct.pack("<HH", 1, 1)
        check_reference(compiler, limited, [(data, 1, b"")])
        check_ir(compiler, limited, [ir_case(data, 1, 1, b"")])
        check_native(compiler, limited, exe, profiles, [(data, 1, b"")])
    print(f"Passed {len(small)+1} reference and IR cases and {len(small)+2} per native route")


if __name__ == "__main__":
    main()
