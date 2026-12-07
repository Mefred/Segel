"""Measure cached function queries and checked edits in bounded local projects."""

import argparse
import hashlib
import json
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile
import time


def fixture(directory, count):
    app = "use m000::f0;\nfn main() -> i32 = f0();\n"
    (directory / "app.sg").write_text(app)
    modules = [{"name": "app", "path": "app.sg"}]
    for i in range(count):
        name = f"m{i:03}"
        path = f"{name}.sg"
        declaration = "pub fn f0() -> i32 = 1;\n"
        other = "".join(f"fn f{n}() -> i32 = {n};\n" for n in range(1, 50))
        (directory / path).write_text(declaration + other)
        modules.append({"name": name, "path": path})
    manifest = directory / "project.sgproject"
    manifest.write_text(json.dumps({"format": 1, "root": "app", "modules": modules}))
    return manifest, declaration.index("1")


def measure(compiler, count, samples):
    with tempfile.TemporaryDirectory(prefix="segel-project-session-") as staging:
        manifest, offset = fixture(Path(staging), count)
        start = time.perf_counter_ns()
        child = subprocess.Popen([compiler, "session", manifest], stdin=subprocess.PIPE, stdout=subprocess.PIPE)

        def exchange(op, version, **fields):
            wire = json.dumps({"protocol": 1, "op": op, "version": version, **fields},
                              separators=(",", ":")).encode() + b"\n"
            t = time.perf_counter_ns()
            child.stdin.write(wire)
            child.stdin.flush()
            line = child.stdout.readline()
            dt = time.perf_counter_ns() - t
            reply = json.loads(line)
            assert reply["status"] == "ok", reply
            return reply, {"wall_ns": dt, "request_bytes": len(wire), "reply_bytes": len(line)}

        try:
            reply, _ = exchange("check", 1)
            cold_open = time.perf_counter_ns() - start
            assert reply["valid"] is True
            names = ["app::main", "m000::f0"]
            reply, cold_context = exchange("context", 1, names=names, bodies=True)
            assert reply["functions"][1]["body"] == "= 1;"
            _, symbols = exchange("symbols", 1)
            hot_context, edits = [], []
            for i in range(samples):
                old, new = ("1", "2") if i % 2 == 0 else ("2", "1")
                _, query = exchange("context", i + 1, names=names, bodies=True)
                hot_context.append(query)
                answer, edit = exchange("edit_project", i + 1, edits=[{
                    "module": "m000", "start": offset, "end": offset + 1,
                    "expected": old, "replacement": new,
                }])
                assert answer["version"] == i + 2 and answer["valid"]
                # Each accepted edit resets the index. Record the first query again.
                result, reindex = exchange("context", i + 2, names=names, bodies=True)
                assert result["functions"][1]["body"] == f"= {new};"
                edits.append({"transaction": edit, "context_after_edit": reindex})
        finally:
            memory = {}
            try:
                for line in Path(f"/proc/{child.pid}/status").read_text().splitlines():
                    for key, name in (("VmRSS:", "rss_kib"), ("VmHWM:", "peak_kib")):
                        if line.startswith(key):
                            memory[name] = int(line.split()[1])
            except OSError:
                pass
            child.stdin.close()
            child.stdout.close()
            assert child.wait(timeout=5) == 0
        return {
            "modules": count + 1, "functions": count * 50 + 1, "cold_open_ns": cold_open,
            "initial_context": cold_context, "symbols": symbols, "hot_context": hot_context, "edits": edits,
            "session_memory": memory,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", type=lambda path: Path(path).resolve(), required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--samples", type=int, default=21)
    args = parser.parse_args()
    report = {
        "platform": platform.platform(),
        "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
        "profiles": [measure(args.segel, size, args.samples) for size in (1, 20, 200)],
    }
    for row in report["profiles"]:
        print(row["functions"],
              round(statistics.median(s["wall_ns"] for s in row["hot_context"]) / 1e3, 1),
              round(statistics.median(s["transaction"]["wall_ns"] for s in row["edits"]) / 1e6, 3))
    args.output.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
