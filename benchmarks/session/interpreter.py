"""Compare verified function tests through the evaluator, interpreter and native CLI."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import resource
import statistics
import subprocess
import tempfile
import time

from dependency_graph import memory_and_cpu

KERNEL = """fn checksum(rounds: usize, seed: u32) -> u32 {
    var hash = seed;
    for (i in 0..rounds) {
        hash = core::wrapping_add(core::wrapping_mul(hash, 1664525), (i as u32) ^ 1013904223);
    }
    return hash;
}
"""


def case(rounds, seed):
    digest = seed
    for index in range(rounds):
        digest = (digest * 1664525 + (index ^ 1013904223)) % 2**32
    return {"args": [rounds, seed], "expect": {
        "status": "return", "value": {"type": "u32", "value": digest}
    }}


def child_cpu():
    info = resource.getrusage(resource.RUSAGE_CHILDREN)
    return info.ru_utime + info.ru_stime


def process(command, check, request=None, allow_model_limit=False):
    cpu = child_cpu()
    start = time.perf_counter_ns()
    reply = subprocess.run(command, input=request, capture_output=True, timeout=20)
    wall = time.perf_counter_ns() - start
    delta_cpu = child_cpu() - cpu
    timing = {"wall_ns": wall, "cpu_seconds": delta_cpu}
    if allow_model_limit and reply.returncode == 1 and b"model fuel exhausted" in reply.stderr:
        return {**timing, "error": "reference_fuel_exhausted"}
    assert reply.returncode == 0 and not reply.stderr, reply
    check(reply.stdout)
    return timing


def body(payload):
    return json.dumps(payload, separators=(",", ":")).encode() + b"\n"


def check_batch(reply, cases):
    assert reply["passed"], reply
    assert [row["result"] for row in reply["cases"]] == [case["expect"] for case in cases]


def measure(args, label, cases, directory):
    driver = directory / "driver.sg"
    statements = []
    for item in cases:
        rounds, seed = item["args"]
        digest = item["expect"]["value"]["value"]
        statements.append(f"    assert(checksum({rounds}, {seed}) == {digest});")
    source = KERNEL + "pub fn main() -> i32 {\n" + "\n".join(statements) + "\n    return 0;\n}\n"
    driver.write_text(source)
    request = {"function": "checksum", "cases": cases}
    check = lambda wire: check_batch(json.loads(wire), cases)

    open_start = time.perf_counter_ns()
    with subprocess.Popen([args.segel, "session"], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as session:
        def exchange(payload):
            filled = body({"protocol": 1, **payload})
            start = time.perf_counter_ns()
            session.stdin.write(filled)
            session.stdin.flush()
            response = session.stdout.readline()
            elapsed = time.perf_counter_ns() - start
            reply = json.loads(response)
            assert reply["status"] == "ok", reply
            return reply, {"wall_ns": elapsed, "request_bytes": len(filled), "reply_bytes": len(response)}

        opened, _ = exchange({"op": "open", "source": source})
        init = {"session_open_ns": time.perf_counter_ns() - open_start}
        version = opened["version"]

        def session_test(optimized, observe=None):
            query = {"op": "test_ir", "version": version, **request, "optimized": optimized}
            if observe is not None:
                query["observe"] = observe
            reply, time_info = exchange(query)
            check_batch(reply, cases)
            return time_info

        def repair_test(compact):
            bad_case = {**cases[0], "expect": {"status": "return", "value": {
                "type": "u32", "value": cases[0]["expect"]["value"]["value"] ^ 1,
            }}}
            reply, time_info = exchange({
                "op": "test_ir", "version": version, "function": "checksum",
                "cases": [bad_case, *cases[1:]], "first_failure": compact,
            })
            assert not reply["passed"], reply
            if compact:
                assert reply["tested"] == 1 and reply["failure"]["index"] == 0
                first = reply["failure"]["case"]
            else:
                assert len(reply["cases"]) == len(cases)
                first = reply["cases"][0]
            assert first["result"] == cases[0]["expect"] and first["matched"] is False
            return time_info

        init["first_plain"] = session_test(False)
        init["first_optimized"] = session_test(True)
        before = memory_and_cpu(session.pid)

        def build_and_run(backend):
            native = directory / backend
            native.unlink(missing_ok=True)
            flag = "--shared-ir" if backend == "cranelift" else "--backend=llvm"
            build = [args.segel, "build", flag, driver, "-o", native]
            compiled = process(build, lambda stdout: equal(stdout, b""))
            executed = process([native], lambda stdout: equal(stdout, b""))
            digest = hashlib.sha256(native.read_bytes()).hexdigest()
            assert hashes.setdefault(backend, digest) == digest, backend
            return {"wall_ns": compiled["wall_ns"] + executed["wall_ns"],
                    "build": compiled, "run": executed, "executable_bytes": native.stat().st_size}

        hashes = {}
        build_and_run("cranelift")
        lanes = {
            "reference_cli": lambda: process(
                [args.segel, "eval", driver], lambda out: equal(out, b"0\n"),
                allow_model_limit=label == "batch_heavy" or args.crossover,
            ),
            "plain_cli": lambda: process([args.segel, "test-ir", driver], check, body(request)),
            "plain_session": lambda: session_test(False),
            "optimized_session": lambda: session_test(True),
            "observed_session": lambda: session_test(True, {"trace_limit": 16, "coverage": True}),
            "native_build_and_run": lambda: build_and_run("cranelift"),
            "native_run": lambda: process([directory / "cranelift"], lambda stdout: equal(stdout, b"")),
        }
        if args.crossover:
            build_and_run("llvm")
            lanes["llvm_build_and_run"] = lambda: build_and_run("llvm")
        if args.repair_feedback:
            lanes["full_repair_feedback"] = lambda: repair_test(False)
            lanes["first_failure_feedback"] = lambda: repair_test(True)
        order = list(lanes)
        timings = {name: [] for name in order}
        rng = random.Random(0x4D318)
        for _ in range(args.samples):
            rng.shuffle(order)
            for lane in order:
                timings[lane].append(lanes[lane]())
        after = memory_and_cpu(session.pid)
        session.stdin.close()
        assert session.wait(timeout=5) == 0
    for lane, values in timings.items():
        successes = [v["wall_ns"] for v in values if "error" not in v]
        if successes:
            print(f"{label}/{lane}: {statistics.median(successes) / 1e6:.3f} ms")
        else:
            print(f"{label}/{lane}: {values[0]['error']}")
    return {"cases": cases, "program": source, "initialization": init, "session_before": before,
            "session_after": after, "executable_sha256": hashes, "results": timings}


def equal(actual, expected):
    assert actual == expected, (actual, expected)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", type=lambda path: Path(path).resolve(strict=True), required=True)
    parser.add_argument("--compiler-revision", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--samples", type=int, default=16)
    parser.add_argument("--repair-feedback", action="store_true")
    parser.add_argument("--crossover", action="store_true",
                        help="sweep batch size in iterations with shared Cranelift and LLVM")
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("at least one block is required")
    os.sched_setaffinity(0, {args.cpu})
    workloads = {
        "single_short": [case(8, 123)],
        "batch_short": [case(16 + i, 123 + i) for i in range(32)],
        "batch_long": [case(128 + i, 123 + i) for i in range(32)],
        "batch_heavy": [case(1024 + i, 123 + i) for i in range(32)],
    }
    if args.crossover:
        workloads = {"single_short": workloads["single_short"], **{
            f"batch_{rounds}": [case(rounds, 123 + index) for index in range(32)]
            for rounds in (128, 512, 2048, 8192, 16384)
        }}
    with tempfile.TemporaryDirectory(prefix="segel-interpreter-") as staging:
        results = {name: measure(args, name, cases, Path(staging)) for name, cases in workloads.items()}
    args.output.write_text(json.dumps({
        "compiler_revision": args.compiler_revision,
        "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
        "platform": platform.platform(),
        "cpu": args.cpu,
        "samples": args.samples,
        "workloads": results,
    }, indent=2) + "\n")


if __name__ == "__main__":
    main()
