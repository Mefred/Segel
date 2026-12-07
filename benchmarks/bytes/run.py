"""Compare fixed byte initializers with identical contents and checks."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import random
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scalar"))
import run as scalar


def sources(data):
    literal = "".join(
        chr(byte) if 32 <= byte <= 126 and byte not in (34, 92) else f"\\x{byte:02x}"
        for byte in data
    )
    values = ", ".join(map(str, data))
    prefix = """fn checksum(bytes: &[u8]) -> u32 {
    var total: u32 = 0;
    for (byte in bytes) { total += byte as u32; }
    return total;
}
pub fn main() -> i32 {
"""
    suffix = f"""
    assert(data.len == {len(data)} && checksum(&data) == {sum(data)});
    return 0;
}}
"""
    return {
        "literal": prefix + f'    let data = b"{literal}";' + suffix,
        "elements": prefix + f"    let data: [u8; _] = [{values}];" + suffix,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", type=lambda path: Path(path).resolve(), required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--samples", type=int, default=21)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    os.sched_setaffinity(0, {args.cpu})
    rng = random.Random(1837)
    env = os.environ.copy()
    results = {
        "cpu": args.cpu,
        "cpu_before": scalar.cpu_state(args.cpu),
        "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
        "fixtures": {},
    }
    fixtures = {"header": b"SEGL frame\x00\x01", "table": bytes((i * 17 + 253) % 256 for i in range(4097))}
    with tempfile.TemporaryDirectory(prefix="segel-bytes-") as temporary, tempfile.TemporaryFile() as log:
        directory = Path(temporary)
        for name, data in fixtures.items():
            forms = sources(data)
            files = {lane: directory / f"{lane}.sg" for lane in forms}
            fixture = {
                "length": len(data),
                "checksum": sum(data),
                "source_bytes": {lane: len(source.encode()) for lane, source in forms.items()},
                "elf_bytes": {},
                "order": [],
                "samples": {lane: [] for lane in forms},
            }
            for lane, source in forms.items():
                files[lane].write_text(source)
                modeled = subprocess.check_output([args.segel, "eval", files[lane]], text=True)
                assert modeled.strip() == "0"
            for block in range(args.samples + 1):
                order = list(forms)
                rng.shuffle(order)
                fixture["order"].append(order)
                for lane in order:
                    output = directory / lane
                    build = scalar.invoke([args.segel, "build", files[lane], "-o", output], env, log)
                    scalar.invoke([output], env, log)
                    fixture["elf_bytes"][lane] = output.stat().st_size
                    if block:
                        fixture["samples"][lane].append(build)
            results["fixtures"][name] = fixture
    results["cpu_after"] = scalar.cpu_state(args.cpu)
    args.output.write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
