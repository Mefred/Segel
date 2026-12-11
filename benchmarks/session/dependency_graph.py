"""Measure session edits on closed projects with deterministic call dependencies."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile
import time


def fixture(directory, functions, nominal):
    count = min(100, max(1, functions // 100))
    base, extra = divmod(functions - 1, count)
    declarations = [{"name": "app", "path": "app.sg"}]
    (directory / "app.sg").write_text(
        f"use m{count - 1:03}::link{count - 1};\nfn main() -> i32 = link{count - 1}(0);\n"
    )
    for module in range(count):
        name = f"m{module:03}"
        path = f"{name}.sg"
        declarations.append({"name": name, "path": path})
        size = base + int(module < extra)
        imported = f"use m{module - 1:03}::link{module - 1};\n" if module else ""
        anchor = f"link{module - 1}(x)" if module else "x"
        declaration = "struct Sample { value: i32 }\n" if nominal else ""
        parameter = "Sample" if nominal else "i32"
        zero = "Sample { value: 0 }" if nominal else "0"
        value = "x.value" if nominal else "x"
        prefix = f"{imported}{declaration}pub fn link{module}(x: i32) -> i32 = {anchor} + local0({zero});\n"
        first = f"fn local0(x: {parameter}) -> i32 = {value} + 1;\n"
        if not module:
            edit_at = len(prefix) + first.rfind("1")
        independent = "".join(
            f"fn local{i}(x: {parameter}) -> i32 = local{(i - 1) // 2}(x) + {i};\n"
            for i in range(1, size - 1)
        )
        (directory / path).write_text(prefix + first + independent)
    manifest = directory / "project.sgproject"
    manifest.write_text(json.dumps({"format": 1, "root": "app", "modules": declarations}))
    return manifest, count, edit_at


def memory_and_cpu(pid):
    info = Path(f"/proc/{pid}/status").read_text().splitlines()
    stat = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return {
        "cpu_ns": (int(stat[11]) + int(stat[12])) * 1_000_000_000 // os.sysconf("SC_CLK_TCK"),
        "rss_kib": int(next(line.split()[1] for line in info if line.startswith("VmRSS:"))),
        "peak_kib": int(next(line.split()[1] for line in info if line.startswith("VmHWM:"))),
    }


def measure(compiler, functions, samples, replacement, nominal, named_body=False):
    with tempfile.TemporaryDirectory(prefix="segel-dependency-graph-") as staging:
        manifest, modules, offset = fixture(Path(staging), functions, nominal)
        expected = modules
        start = time.perf_counter_ns()
        with subprocess.Popen([compiler, "session", manifest], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
            def exchange(op, revision, **fields):
                request = json.dumps({"protocol": 1, "op": op, "version": revision, **fields},
                                     separators=(",", ":")).encode() + b"\n"
                begun = time.perf_counter_ns()
                child.stdin.write(request)
                child.stdin.flush()
                wire = child.stdout.readline()
                elapsed = time.perf_counter_ns() - begun
                response = json.loads(wire)
                assert response["status"] == "ok", response
                return response, {
                    "wall_ns": elapsed, "request_bytes": len(request), "reply_bytes": len(wire)
                }

            def probe(version, expected):
                response, timing = exchange("test_ir", version, function="app::main", cases=[{
                    "expect": {"status": "return", "value": {"type": "i32", "value": expected}}
                }])
                assert response["passed"], response
                return timing

            first, _ = exchange("check", 1)
            assert first["valid"], first
            open_ns = time.perf_counter_ns() - start
            discovered, cold_find = exchange("find", 1, prefix="m000::local")
            assert "m000::local0" in discovered["functions"], discovered
            interpreter_cold = probe(1, expected)
            before = memory_and_cpu(child.pid)
            edits = []
            for i in range(samples):
                old, new = ("1", replacement) if i % 2 == 0 else (replacement, "1")
                if named_body:
                    value = "x.value" if nominal else "x"
                    response, transaction = exchange("replace_body", i + 1, function="m000::local0",
                                                     body=f"= {value} + {new};")
                else:
                    response, transaction = exchange("edit_project", i + 1, edits=[{
                        "module": "m000", "start": offset, "end": offset + len(old),
                        "expected": old, "replacement": new
                    }])
                assert response["valid"] and response["version"] == i + 2, response
                transaction["rechecked_functions"] = response.get("rechecked_functions")
                edits.append(transaction)
            after = memory_and_cpu(child.pid)
            final = expected + (int(replacement) - 1 if samples % 2 else 0)
            interpreter_after_edit = probe(samples + 1, final)
            hot_probe = probe(samples + 1, final)
            current, hot_find = exchange("find", samples + 1, prefix="m000::local")
            assert current["functions"] == discovered["functions"], current
            child.stdin.close()
            assert child.wait(timeout=5) == 0
        return {
            "functions": functions, "modules": modules + 1, "open_ns": open_ns,
            "discovery": {"first": cold_find, "after_edits": hot_find,
                          "matched": discovered["function_count"]},
            "edit_cpu_ns": after["cpu_ns"] - before["cpu_ns"], "session_memory": after,
            "edits": edits, "initial_interpreter": interpreter_cold,
            "interpreter_after_edits": interpreter_after_edit, "hot_interpreter": hot_probe,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", type=lambda path: Path(path).resolve(strict=True), required=True)
    parser.add_argument("--compiler-revision", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--functions", nargs="+", type=int, default=[1000, 10000, 100000])
    parser.add_argument("--samples", type=int, default=7)
    parser.add_argument("--variable-width", action="store_true")
    parser.add_argument("--nominal", action="store_true",
                        help="use a module-local struct in the dependency graph")
    parser.add_argument("--named-body", action="store_true",
                        help="identify the modified function by name and replace its body")
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    args = parser.parse_args()
    if min(args.functions) < 100 or args.samples < 1:
        parser.error("require at least 100 functions and one measured edit")
    os.sched_setaffinity(0, {args.cpu})
    replacement = "12" if args.variable_width else "2"
    results = [measure(args.segel, size, args.samples, replacement, args.nominal, args.named_body)
               for size in args.functions]
    for row in results:
        edit_ms = statistics.median(edit["wall_ns"] for edit in row["edits"]) / 1e6
        print(f"{row['functions']} functions: {edit_ms:.3f} ms median edit")
    args.output.write_text(json.dumps({
        "platform": platform.platform(), "cpu": args.cpu, "compiler_revision": args.compiler_revision,
        "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
        "replacement": replacement,
        "fixture": "nominal" if args.nominal else "scalar",
        "edit": "replace_body" if args.named_body else "edit_project",
        "profiles": results,
    }, indent=2) + "\n")


if __name__ == "__main__":
    main()
