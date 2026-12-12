"""Check sustained native performance on the trusted repaired decoder variants."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import resource
import subprocess
import tempfile
import time

import project_maintenance as project
from project_maintenance import matched

FLAGS = {"rust": [], "shared": ["--shared-ir"], "island": ["--llvm-island=app::decode"],
         "llvm": ["--backend=llvm"]}
MASK = 2**32 - 1
TIMED_CHILD = """import json, subprocess, tempfile, time
with tempfile.TemporaryFile() as output:
    start = time.monotonic_ns()
    run = subprocess.run(['/candidate'], stdout=output, stderr=output)
    print(json.dumps({'passed': run.returncode == 0 and output.tell() == 0,
                      'status': run.returncode, 'wall_ns': time.monotonic_ns()-start}))
"""


def checksum(name, iterations):
    _, word, decode, *_ = project.FORMATS[name]
    state = 123
    for _ in range(iterations):
        value = decode(word(bytes((state & 255, (state >> 8) & 255))))
        state = (((state ^ (value & MASK)) * 1664525) + 1013904223) & MASK
    return state


def build(args, work, lane, bodies, want, *, generated=None):
    candidate = generated is not None
    if candidate and (set(generated) != set(project.FUNCTIONS) or
                      not all(isinstance(code, str) and len(code.encode()) <= 8192
                              for code in generated.values())):
        raise ValueError("expected bounded wire and app module sources")
    root = Path("/work") if candidate else work
    if lane == "rust":
        sources = generated if candidate else project.source("rust-body", bodies)
        for module, code in sources.items():
            (work / f"{module}.rs").write_text(code)
        (work / "root.rs").write_text(f"""
mod wire; mod app;
fn main() {{
    let mut state = 123u32;
    for _ in 0..{args.iterations} {{
        let value = app::decode((state & 255) as i32, ((state >> 8) & 255) as i32);
        state = (state ^ (value as u32)).wrapping_mul(1664525).wrapping_add(1013904223);
    }}
    assert_eq!(state, {want}u32);
}}
""")
        command = ["/rust/bin/rustc" if candidate else "rustc",
                   "--edition=2024", "-O", "-C", "overflow-checks=yes", root / "root.rs"]
    else:
        sources = generated if candidate else project.source("segel-statements", bodies)
        project.write_project(work, sources, f"""
use app::decode;
fn main() -> i32 {{
    var state = 123u32;
    for (index in 0..{args.iterations}) {{
        let value = decode((state & 255) as i32, ((state >> 8) & 255) as i32);
        state = core::wrapping_add(core::wrapping_mul(state ^ core::bit_cast::<u32>(value), 1664525), 1013904223);
    }}
    assert(state == {want}u32);
    return 0;
}}
""")
        command = ["/segel" if candidate else args.segel, "build", *FLAGS[lane], root / "project.sgproject"]
    if candidate:
        tool = [str(args.rust), "/rust"] if lane == "rust" else [str(args.segel), "/segel"]
        command = matched.pilot.sandbox() + ["--bind", str(work), "/work", "--chdir", "/work",
                   "--ro-bind", *tool, "--", *command]
    target = work / lane
    measurement = matched.pilot.invoke([*command, "-o", root / lane], timeout=30)
    if measurement["status"] != 0 or not target.is_file():
        return None, {"build": measurement}
    return target, {"build": measurement, "bytes": target.stat().st_size,
                    "sha256": hashlib.sha256(target.read_bytes()).hexdigest()}


def timing(executable):
    started = time.monotonic_ns()
    result = subprocess.run([executable], capture_output=True, timeout=5)
    elapsed = time.monotonic_ns() - started
    assert result.returncode == 0 and not (result.stdout or result.stderr), result
    return elapsed


def candidate_timing(executable):
    command = matched.pilot.sandbox() + ["--ro-bind", str(executable), "/candidate", "--",
                                        "/usr/bin/python3", "-c", TIMED_CHILD]
    start = time.monotonic_ns()

    def limits():
        matched.pilot.limits(cpu_seconds=4)
        resource.setrlimit(resource.RLIMIT_FSIZE, (65536,) * 2)

    try:
        result = subprocess.run(command, capture_output=True, timeout=6, preexec_fn=limits)
    except subprocess.TimeoutExpired:
        return {"passed": False, "timeout": True, "sandbox_wall_ns": time.monotonic_ns() - start}
    elapsed = time.monotonic_ns() - start
    if result.returncode or not result.stdout:
        return {"passed": False, "sandbox_status": result.returncode, "sandbox_wall_ns": elapsed}
    return {**json.loads(result.stdout), "sandbox_wall_ns": elapsed}


def audit_checkpoint(args, output, workspace, rng):
    source = args.checkpoint.read_bytes()
    checkpoint = json.loads(source)
    metadata = checkpoint["metadata"]
    output["checkpoint_sha256"] = hashlib.sha256(source).hexdigest()
    if metadata["compiler_sha256"] != output["compiler_sha256"] or metadata["rustc"] != output["rustc"]:
        raise SystemExit("native audit requires the compiler and Rust version pinned in the checkpoint")
    args.rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parent.parent
    blocks = {}
    for row in checkpoint["results"]:
        if row["task"] not in project.FORMATS or row["lane"] not in project.LANES or type(row["repetition"]) is not int:
            raise ValueError("checkpoint contains an unknown task, lane, or repetition")
        blocks.setdefault((row["task"], row["repetition"]), []).append(row)
    for (name, repetition), rows in blocks.items():
        if args.task and name != args.task:
            continue
        if {row["lane"] for row in rows} != set(metadata["lanes"]):
            continue
        want = checksum(name, args.iterations)
        table = output["tasks"][f"{name}/{repetition}"] = {"checksum": want, "candidates": {}, "samples": []}
        executables = {}
        candidates = []
        for row in rows:
            lane = row["lane"]
            if row["solved"]:
                profiles = ("rust",) if lane.startswith("rust") else args.generated_segel_profiles
                candidates.extend((row, profile) for profile in profiles)
            else:
                table["candidates"][lane] = {"development_validated": False}
        for row, native in candidates:
            lane = row["lane"]
            if native != "rust" and len(args.generated_segel_profiles) > 1:
                lane = f"{lane}/{native}"
            work = workspace / f"{name}-{repetition}-{lane.replace('/', '-')}"
            work.mkdir()
            compiled, evidence = build(args, work, native, None, want, generated=row["attempts"][-1]["sources"])
            evidence["development_validated"] = True
            table["candidates"][lane] = evidence
            if compiled is None:
                continue
            evidence["warmup"] = candidate_timing(compiled)
            if not evidence["warmup"]["passed"]:
                continue
            executables[lane] = compiled
            if args.peak_rss:
                command = matched.pilot.sandbox() + ["--ro-bind", str(args.peak_rss), "/peak",
                    "--ro-bind", str(compiled), "/candidate", "--", "/peak", "/candidate"]
                evidence["rss_probe"] = probe = matched.pilot.invoke(command, timeout=6, cpu_seconds=4)
                if probe["status"] == 0 and probe["output"].strip().isdigit():
                    evidence["executable_peak_kib"] = int(probe["output"].strip())
        for _ in range(args.samples):
            order = list(executables)
            rng.shuffle(order)
            table["samples"].append({lane: candidate_timing(executables[lane]) for lane in order})
        matched.save_report(args.out, output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--samples", type=int, default=18)
    parser.add_argument("--iterations", type=int, default=1_000_000)
    parser.add_argument("--checkpoint", type=Path, help="audit native code returned in a frozen controlled report")
    parser.add_argument("--task", choices=tuple(project.FORMATS), help="measure a single decoder task")
    parser.add_argument("--generated-segel-profiles", nargs="+", choices=("shared", "island", "llvm"),
                        default=["shared"], help="Segel native profiles for a checkpoint audit")
    parser.add_argument("--peak-rss", type=lambda p: Path(p).resolve(strict=True),
                        help="optional peak-rss helper for the isolated generated-code audit")
    args = parser.parse_args()
    if not 1 <= args.iterations <= 10_000_000 or args.samples < 1:
        parser.error("select positive iterations up to ten million and at least one sample")
    if len(set(args.generated_segel_profiles)) != len(args.generated_segel_profiles):
        parser.error("select unique Segel profiles")
    os.sched_setaffinity(0, {args.cpu})
    rng = random.Random(786529)
    output = {"platform": platform.platform(), "cpu": args.cpu, "iterations": args.iterations,
              "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(), "lanes": FLAGS,
              "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
              "clang": subprocess.check_output(["clang", "--version"], text=True).splitlines()[0],
              "tasks": {}}
    if args.checkpoint:
        output["generated_segel_profiles"] = args.generated_segel_profiles
    with tempfile.TemporaryDirectory(prefix="segel-maintenance-runtime-") as directory:
        work = Path(directory)
        if args.checkpoint:
            audit_checkpoint(args, output, work, rng)
            return
        for name, (_, _, _, wire, app) in project.FORMATS.items():
            if args.task and name != args.task:
                continue
            want = checksum(name, args.iterations)
            builds = {lane: build(args, work, lane, {"wire": wire, "app": app}, want) for lane in FLAGS}
            for executable, _ in builds.values():
                assert executable is not None, builds
                timing(executable)
            samples = []
            for _ in range(args.samples):
                order = list(FLAGS)
                rng.shuffle(order)
                samples.append({lane: timing(builds[lane][0]) for lane in order})
            output["tasks"][name] = {"checksum": want,
                "builds": {lane: evidence for lane, (_, evidence) in builds.items()}, "samples_ns": samples}
            matched.save_report(args.out, output)


if __name__ == "__main__":
    main()
