#!/usr/bin/env python3
"""Compile both CHIP-8 entry points and check them against independent fixtures."""

import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import tempfile


HERE = Path(__file__).resolve().parent


def rom(words, sprite=b""):
    program = struct.pack(f">{len(words)}H", *words)
    return program.ljust(0x100, b"\0") + sprite if sprite else program


def observed(executable, data, fault=0):
    run = subprocess.run([executable], input=data, capture_output=True, timeout=5)
    assert run.returncode == fault and len(run.stdout) == 2076, run
    pc, index, depth, delay, sound, status, random = struct.unpack("<HHBBBBI", run.stdout[:12])
    assert status == fault
    return pc, index, depth, delay, sound, random, run.stdout[12:28], run.stdout[28:]


def check_cpu(executable):
    # Explicit table of expected byte results and carry/borrow behavior.
    arithmetic = [
        (0, 12, 89, 89, 42), (1, 0x21, 0x43, 0x63, 0), (2, 0x71, 0x53, 0x51, 0),
        (3, 0x21, 0x43, 0x62, 0), (4, 250, 10, 4, 1), (4, 8, 9, 17, 0),
        (5, 3, 5, 254, 0), (5, 5, 5, 0, 1), (6, 0, 5, 2, 1), (6, 1, 4, 2, 0),
        (7, 8, 3, 251, 0), (7, 4, 7, 3, 1), (14, 7, 130, 4, 1), (14, 15, 5, 10, 0),
    ]
    for op, a, b, expected, vf in arithmetic:
        for dst, src in [(0, 1), (15, 1), (0, 15)]:
            program = rom([
                0x6F2A, 0x6000 | (dst << 8) | a, 0x6000 | (src << 8) | b,
                0x8000 | (dst << 8) | (src << 4) | op, 0x1208,
            ])
            pc, _, depth, _, _, _, regs, pixels = observed(executable, program)
            flag = vf if op != 0 else b if dst == 15 or src == 15 else 42
            assert pc == 0x208 and depth == 0
            assert regs[dst] == (flag if dst == 15 else expected), (op, a, b, dst, src, regs)
            assert regs[15] == flag
            assert pixels == bytes(2048)

    # Calls, register save/load, BCD, indexed font and deterministic RNG.
    instructions = [
        0x60FE, 0x6108, 0x2220, 0xA300, 0xF155, 0xA300, 0x6000, 0x6100,
        0xF165, 0xA310, 0xF133, 0xF015, 0xF018, 0xC20F, 0xF229, 0x121E,
        0x7001, 0x00EE,
    ]
    pc, index, depth, delay, sound, random, regs, _ = observed(executable, rom(instructions))
    seed = (0x81CA6513 * 1664525 + 1013904223) & 0xFFFFFFFF
    assert (pc, index, depth, delay, sound, random) == (
        0x21E, 0x50 + ((seed >> 24) & 15) * 5, 0, 136, 136, seed,
    )
    assert regs[:3] == bytes([255, 8, (seed >> 24) & 15])

    # Verify BCD bytes through loads and check that Fx55 advances I.
    bcd = rom([0x60FE, 0xA300, 0xF033, 0xF265, 0xF255, 0x120A])
    _, index, _, _, _, _, regs, _ = observed(executable, bcd)
    assert index == 0x306 and regs[:3] == bytes([2, 5, 4])

    # Clip a two-row sprite at the right and bottom edges. A second draw erases it.
    draw = [0x603F, 0x611F, 0xA300, 0xD012]
    _, _, _, _, _, _, regs, pixels = observed(executable, rom(draw + [0x1208], b"\xff\xff"))
    assert regs[15] == 0 and pixels == bytes(2047) + b"\x01"
    _, _, _, _, _, _, regs, pixels = observed(executable, rom(draw + [0xD012, 0x120A], b"\xff\xff"))
    assert regs[15] == 1 and pixels == bytes(2048)

    # Flag register skips, guest keys out of range, and malformed encodings.
    branches = [0x600A, 0x610A, 0x5000 | 0x10, 0x6201, 0x300A, 0x6201,
                0x40FF, 0x6201, 0x9100, 0x6201, 0x60FF, 0xE09E, 0x6202,
                0xE0A1, 0x6201, 0x121E]
    fields = observed(executable, rom(branches))
    assert fields[6][2] == 2
    for word, fault in [(0xFFFF, 1), (0x5011, 1), (0x9011, 1), (0x1FFF, 2),
                        (0x00EE, 3), (0x2200, 3)]:
        observed(executable, rom([word]), fault)
    invalid = subprocess.run([executable], input=b"\0" * 3585, capture_output=True, timeout=5)
    assert invalid.returncode == 10 and invalid.stdout == b""
    return len(arithmetic) * 3 + 12


def checksum(data):
    value = 0xCBF29CE484222325
    for byte in data:
        value = ((value ^ byte) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return f"{value:016x}"


def demo_rom():
    # Wait for CHIP-8 key X, draw a 5-row sprite at (0, 2), beep, and stay put.
    return rom([0xF00A, 0x6102, 0xA300, 0xD015, 0x6002, 0xF018, 0x120C],
               bytes([0xF0, 0x90, 0x90, 0x90, 0xF0]))


def check_interactive(compiler):
    dark, light = bytes.fromhex("0d1218ff"), bytes.fromhex("5ef6b6ff")
    sprite = [0xF0, 0x90, 0x90, 0x90, 0xF0]
    frame = b"".join(
        light if 2 <= y < 7 and x < 8 and sprite[y - 2] & (128 >> x) else dark
        for y in range(32) for x in range(64)
    )
    pcm = [
        struct.pack("<800h", *(768 if sample % 48 < 24 else -768
                                for sample in range(800 * phase, 800 * (phase + 1))))
        for phase in range(2)
    ]
    batch = {
        "function": "app::main",
        "cases": [{
            "args": ["stdin"],
            "host": {"input": list(demo_rom()), "chunk": 7, "application": {
                "open_polls": 4, "keys": [{"poll": 2, "change": {"down": "KeyX"}}]}},
            "expect": {"status": "return", "value": {"type": "i32", "value": 0}},
            "expect_frames": [checksum(dark * 2048), checksum(frame)],
            "expect_pcm": [checksum(samples) for samples in pcm],
        }],
    }
    for optimized in [False, True]:
        batch["optimized"] = optimized
        result = subprocess.run([compiler, "test-ir", str(HERE / "interactive.sgproject")],
                                input=json.dumps(batch), text=True, capture_output=True, timeout=5)
        assert result.returncode == 0 and json.loads(result.stdout)["passed"], result


def check_reference(compiler):
    data = rom([0x603F, 0x611F, 0xA300, 0xD012, 0x1208], b"\xff\xff")
    request = {"protocol": 1, "op": "probe_streams", "version": 1, "input": list(data), "chunk": 7}
    result = subprocess.run([compiler, "session", HERE / "headless.sgproject"],
                            input=json.dumps(request) + "\n", text=True, capture_output=True, timeout=5)
    probe = json.loads(result.stdout)["probe"]
    expected_state = struct.pack("<HHBBBBI", 0x208, 0x300, 0, 0, 0, 0, 0x81CA6513)
    assert probe["outcome"] == {"status": "return", "value": 0}
    assert bytes(probe["output"]) == expected_state + bytes([63, 31]) + bytes(14 + 2047) + b"\1"


def check_external(executable, directory):
    # ROMs must match v4.2. Frame hashes come from the published screenshots
    # sampled at the center of each 12×12 pixel cell, with background mapped to 0.
    cases = [
        ("2-ibm-logo.ch8", "00072a250d2f7ccaa3ecc0182bac73e63c168abab96d7ea2df5eba6a4da49067",
         "b12be07c247d2a94b678808638361649ca8d14c22f1e1468c9849fd0aefa4421"),
        ("3-corax+.ch8", "1c7e14eae14d6d5e1e47693804110354cbc4081defe4e6e5d9167c25ffc7b4b0",
         "f7accf00a65c264fadfd94280d57f6c6564115df4b99316395e8253ff1729024"),
        ("4-flags.ch8", "f00ddadd37bc878473de0c8f16faecf9985dea39036a3a796d551bc9fec47cfa",
         "c9b71cf8aa770baf37cbf0f85b2455fafdc1e537392a258cc3ac9af0ee17d771"),
    ]
    for name, rom_sha, frame_sha in cases:
        data = (directory / name).read_bytes()
        assert hashlib.sha256(data).hexdigest() == rom_sha, name
        *_, frame = observed(executable, data)
        assert hashlib.sha256(frame).hexdigest() == frame_sha, name


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("--llvm", action="store_true")
    parser.add_argument("--demo-rom", type=Path, help="write the generated demo ROM")
    parser.add_argument("--test-suite", type=Path, help="use bin/ from Timendus CHIP-8 test suite v4.2")
    args = parser.parse_args()
    if args.demo_rom:
        with args.demo_rom.open("xb") as output:
            output.write(demo_rom())
    compiler = args.compiler.resolve(strict=True)
    profiles = [["--shared-ir"], ["--shared-ir", "--no-opt"]]
    if args.llvm:
        profiles += [["--backend=llvm"], ["--backend-fn=cpu::draw:llvm"]]
    with tempfile.TemporaryDirectory(prefix="segel-chip8-") as tmp:
        for flags in profiles:
            exe = Path(tmp) / "chip8"
            subprocess.run([compiler, "build", *flags, str(HERE / "headless.sgproject"), "-o", exe],
                           check=True, timeout=20)
            print(" ".join(flags), f"passed {check_cpu(exe)} native cases")
            if args.test_suite:
                check_external(exe, args.test_suite)
                print(" ".join(flags), "matched all pixels for IBM, Corax+ and Flags")
    check_interactive(compiler)
    check_reference(compiler)
    print("unoptimized and optimized IR verified keyboard, frames, PCM, partial reads and close")
    print("reference evaluator verified clipped sprite and state with 7-byte stream transfers")


if __name__ == "__main__":
    main()
