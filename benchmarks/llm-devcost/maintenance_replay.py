"""Replay equivalent rejected and corrected project edits without model variance."""

import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import subprocess
import tempfile
import time

import project_maintenance as project
from project_maintenance import matched

LANES = ("rust-fresh", "rust-incremental", "segel-fresh", "segel-session")


def file_test(args, lane, work, sources, rows):
    rust = lane.startswith("rust")
    outer = [] if args.direct_trusted else matched.pilot.sandbox() + ["--bind", str(work), "/work"]
    inner = work if args.direct_trusted else Path("/work")
    if outer:
        outer += ["--chdir", str(inner)]
    checks = [f"if {name}({a}, {b}) != {want} {{ std::process::exit({code}); }}"
              if rust else f"if ({name}({a}, {b}) != {want}) return {code};"
              for i, (a, b, word, decode) in enumerate(rows, 1)
              for name, want, code in (("word", word, 2*i-1), ("decode", decode, 2*i))]
    body = "\n".join(checks)
    if rust:
        for name, text in sources.items():
            (work / f"{name}.rs").write_text(text)
        (work / "root.rs").write_text("mod wire; mod app; use wire::word; use app::decode;\n"
                                      f"fn main() {{\n{body}\n}}")
        argv = ([args.rust / "bin/rustc"] if args.direct_trusted else
                [*outer, "--ro-bind", str(args.rust), "/rust", "--", "/rust/bin/rustc"])
        argv += ["--edition=2024", "-C", "overflow-checks=yes"]
        if lane == "rust-incremental":
            argv += ["-C", f"incremental={inner / 'incremental'}"]
        argv += [str(inner / "root.rs"), "-o", str(inner / "program")]
    else:
        project.write_project(work, sources,
            "use wire::word; use app::decode;\n" + f"fn main() -> i32 {{\n{body}\nreturn 0; }}")
        argv = ([args.segel] if args.direct_trusted else
                [*outer, "--ro-bind", str(args.segel), "/segel", "--", "/segel"])
        argv += ["build", "--shared-ir", "--no-opt", str(inner / "project.sgproject"),
                 "-o", str(inner / "program")]
    build = matched.pilot.invoke(argv, timeout=30)
    assert build["status"] == 0, build
    command = [work / "program"] if args.direct_trusted else matched.pilot.sandbox() + [
        "--ro-bind", str(work / "program"), "/candidate", "--", "/candidate"]
    execution = matched.pilot.invoke(command, timeout=5)
    assert not execution["timed_out"] and 0 <= execution["status"] <= 2 * len(rows), execution
    return {"build": build, "execution": execution, "passed": execution["status"] == 0}


def run(args, lane, name, rows):
    _, _, _, wire, app = project.FORMATS[name]
    initial_bodies = {"wire": "return first | (second << 8);", "app": "return word(first, second);"}
    syntax = "rust-body" if lane.startswith("rust") else "segel-statements"
    initial = project.source(syntax, initial_bodies)
    visible, holdout = rows[:16], rows[16:]
    edit_bodies = ({"wire": wire, "app": "return 0;"}, {"wire": wire, "app": app})
    stages = []
    with tempfile.TemporaryDirectory(prefix="segel-maintenance-replay-") as directory, ExitStack() as stack:
        work = Path(directory)
        start = time.monotonic_ns()
        session = None
        if lane == "segel-session":
            project.write_project(work, initial, "fn main() -> i32 = 0;")
            session = stack.enter_context(subprocess.Popen(
                [args.segel, "session", work / "project.sgproject"],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True))
            stack.callback(session.stdin.close)
            version = 1
        old = [[a, b, a + 256*b, a + 256*b] for a, b, *_ in visible]
        setup = (project.test_session(session, version, old) if session
                 else file_test(args, lane, work, initial, old))
        setup_passed = setup[1] is None if session else setup["passed"]
        assert setup_passed, setup
        setup_ns = time.monotonic_ns() - start
        for index, bodies in enumerate(edit_bodies):
            start = time.monotonic_ns()
            candidate = project.source(syntax, bodies)
            if session:
                context = matched.request(session, {"op": "context", "version": version,
                    "names": ["wire::word", "app::decode"], "bodies": True})
                edits = [{"module": entry["module"], **entry["body_span"], "expected": entry["body"],
                          "replacement": candidate[entry["module"]].split(" -> i32 ", 1)[1].strip()}
                         for entry in context["reply"]["functions"]]
                edit = matched.request(session, {"op": "edit_project", "version": version, "edits": edits})
                assert edit["reply"]["valid"], edit
                version = edit["reply"]["version"]
                tests, diagnostic = project.test_session(session, version, visible)
                evidence = {"context": context, "edit": edit, "tests": tests, "diagnostic": diagnostic,
                            "passed": diagnostic is None}
            else:
                evidence = file_test(args, lane, work, candidate, visible)
            assert evidence["passed"] == bool(index), evidence
            stages.append({"wall_ns": time.monotonic_ns() - start, **evidence})
        start = time.monotonic_ns()
        final = project.native(args, syntax, candidate, holdout)
        assert matched.pilot.passed(final), final
        result = {"setup_ns": setup_ns, "stages": stages, "native_holdout": final,
                  "native_holdout_ns": time.monotonic_ns() - start}
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--repeats", type=int, default=6)
    parser.add_argument("--direct-trusted", action="store_true",
                        help="run the hardcoded development fixtures without Bubblewrap")
    parser.add_argument("--demo", choices=tuple(project.FORMATS),
                        help="show one scripted Segel repair and its native holdout")
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("repeats must be positive")
    os.sched_setaffinity(0, {args.cpu})
    args.rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parent.parent
    if args.demo:
        rows = project.cases(args.demo, 90381)
        evidence = run(args, "segel-session", args.demo, rows)
        first, second = evidence["stages"]
        names = [item["name"] for item in first["context"]["reply"]["functions"]]
        print(f"Revision 1 finds {', '.join(names)}.")
        print(f"Revision {first['edit']['reply']['version']} fails its visible test. {first['diagnostic']}")
        print(f"Revision {second['edit']['reply']['version']} passes all {len(rows[:16])} visible inputs.")
        print(f"Built a native executable and validated {len(rows[16:])} independent holdout inputs.")
        matched.save_report(args.out, evidence)
        return
    rng = random.Random(90381)
    metadata = {"cpu": args.cpu, "repeats": args.repeats, "lanes": LANES, "tasks": list(project.FORMATS),
                "platform": platform.platform(), "direct_trusted": args.direct_trusted,
                "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
                "rustc": subprocess.check_output([args.rust / "bin/rustc", "--version"], text=True).strip()}
    results = []
    for repetition in range(args.repeats):
        for task in project.FORMATS:
            rows = project.cases(task, 90381 + repetition)
            lanes = list(LANES)
            rng.shuffle(lanes)
            results.append({"task": task, "repetition": repetition, "order": lanes, "cases": rows,
                            "lanes": {lane: run(args, lane, task, rows) for lane in lanes}})
            matched.save_report(args.out, {"metadata": metadata, "results": results})


if __name__ == "__main__":
    main()
