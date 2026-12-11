"""Measure checked graph repairs and repeated IR or reference validation."""

import argparse
import hashlib
import os
from pathlib import Path
import platform
import statistics

from representation import integer, node, returns
from run import Session, cpu_name, function, interface, pilot


def measure(segel, size, samples):
    rows = []
    with Session([segel, "construct"]) as client:
        def exchange(op, **fields):
            reply = client.send(op, **fields)
            assert reply["status"] == "ok", reply
            return reply["result"], client.log[-1]["wall_ns"]

        entities = [function(interface("target"), returns(integer(3)))]
        entities.extend(function(interface(f"f_{i:05}"), returns(integer(0)))
                        for i in range(size - 1))
        _, opened = exchange("open", snapshot={"format": 1, "functions": entities})
        for index in range(samples):
            value = 4 - index % 2
            _, edit = exchange("apply", edits=[
                node("replace_body", function="target", body=returns(integer(value)))
            ])
            ir_expected = {"status": "return", "value": {"type": "i32", "value": value}}
            query = {"function": "target", "cases": [{"expect": ir_expected}]}
            cold, cold_ns = exchange("test_ir", **query)
            warm, warm_ns = exchange("test_ir", **query)
            model_expected = {"kind": "int", "value": ["i32", value]}
            probe, probe_ns = exchange("probe", function="target", cases=[
                {"arguments": [], "expected": model_expected}
            ])
            assert cold["passed"] and cold == warm and probe["assertions_passed"] == 1
            rows.append({"edit_ns": edit, "first_ir_ns": cold_ns,
                         "repeat_ir_ns": warm_ns, "reference_ns": probe_ns,
                         "edit_and_first_ir_ns": edit + cold_ns})
        status = Path(f"/proc/{client.process.pid}/status").read_text().splitlines()
        resident = {field: int(next(line.split()[1] for line in status if line.startswith(field)))
                    for field in ("VmRSS:", "VmHWM:")}
    return {"functions": size, "open_ns": opened, "samples": rows,
            "resident_kib": resident,
            "medians_ns": {key: statistics.median(row[key] for row in rows) for key in rows[0]}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--compiler-revision", required=True)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--samples", type=int, default=17)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    args = parser.parse_args()
    if args.samples <= 0:
        parser.error("samples must be positive")
    os.sched_setaffinity(0, {args.cpu})
    pilot.write_json(args.output, {
        "compiler_revision": args.compiler_revision,
        "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
        "platform": platform.platform(), "cpu": cpu_name(), "pinned_cpu": args.cpu,
        "profiles": [measure(args.segel, size, args.samples) for size in (1, 100, 1000, 8000)],
    })


if __name__ == "__main__":
    main()
