#!/usr/bin/env python3
"""Matched complete SDL application screen with simulated frame oracles."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import tempfile
import time

from authoring_screen import pilot, provider

ROOT = Path(__file__).resolve().parents[2]
TASK = (
    "Implement a complete tiny graphical application. Create each 5-by-3 RGBA8 frame in a "
    "fixed byte array, in row order, with all alpha bytes 255. Use the supplied host API. "
    "Maintain a direction flag, initially forward. Poll once before making each frame, "
    "exiting 0 if the window closed. A flip action pressed at that poll reverses direction "
    "before drawing. On frame k (starting at 0), light column k going forward or 4-k "
    "going backward. The lit column has RGB (240,30,90) in all rows, all others are black. "
    "Present one frame and sleep 2 ms. Exit 3 if either operation fails. Stop after "
    "five successful frames and exit 0. Return the complete source file alone."
)
REFERENCE = {
    "segel": "The manifest already configures the display and flip action. Write "
             "`pub fn main() -> i32 effects(io)`. Use `host::poll()`, `host::pressed(.flip)`, "
             "`host::present(&pixels)`, and `host::sleep_ms(2)`, all returning bool. "
             "Use `var pixels = [0u8; 60];` for a mutable array, "
             "`for y in 0usize..3 { ... }` for an index loop and `return value;` to exit.",
    "rust": "The project already configures the display and flip action. Write "
            "`fn run(host: &mut Host) -> i32`. Host and Action are already in scope. "
            "Use `host.poll()`, `host.pressed(Action::Flip)`, `host.present(&pixels)`, "
            "and `host.sleep_ms(2)`, all returning bool. Use `let mut pixels = [0u8; 60];` "
            "for a mutable array, `for y in 0usize..3 { ... }` for an index loop and "
            "`return value;` to exit.",
}
PROFILES = [(5, (), False), (4, (2, 4), False), (0, (), False), (5, (), True)]
REPAIR = (
    "The first visible frame had the wrong bytes for a black pixel. "
    "Opaque black is [0, 0, 0, 255]. The entire frame must be rebuilt or cleared "
    "to opaque black at the start of each frame so prior lit pixels go black."
)
MANIFEST = {
    "format": 1, "root": "app", "modules": [{"name": "app", "path": "candidate.sg"}],
    "capabilities": {
        "window": {"title": "Segel screen", "width": 300, "height": 180},
        "graphics": {"width": 5, "height": 3},
        "input": {"keyboard": True, "bindings": {"flip": ["Space"]}},
        "timing": {"sleep": True},
    },
}

RUST_HOST = r"""
enum Action { Flip }
#[derive(Default)]
struct Host {
    polls: u32, open: u32, flip: u32, fail: bool, millis: u32, frames: Vec<u64>,
}
#[cfg(native)]
unsafe extern "C" {
    fn __segel_application(op: u32, value: u64, data: *const u8, size: u64) -> u64;
}
#[cfg(native)]
fn native_call(op: u32, value: u64, data: &[u8]) -> bool {
    unsafe { __segel_application(op, value, data.as_ptr(), data.len() as u64) != 0 }
}
impl Host {
    fn poll(&mut self) -> bool {
        #[cfg(native)] { native_call(0, 0, &[]) }
        #[cfg(not(native))] { self.polls += 1; self.polls <= self.open }
    }
    fn pressed(&self, _: Action) -> bool {
        #[cfg(native)] { native_call(5, 0, &[]) }
        #[cfg(not(native))] { self.flip & (1 << self.polls) != 0 }
    }
    fn present(&mut self, pixels: &[u8]) -> bool {
        #[cfg(native)] { native_call(1, 0, pixels) }
        #[cfg(not(native))] {
            if pixels.len() != 60 || self.fail || self.frames.len() >= 256 { return false; }
            let hash = pixels.iter().fold(0xcbf29ce484222325_u64, |h, &p| {
                (h ^ u64::from(p)).wrapping_mul(0x100000001b3)
            });
            self.frames.push(hash);
            true
        }
    }
    fn sleep_ms(&mut self, ms: u32) -> bool {
        #[cfg(native)] { native_call(3, ms.into(), &[]) }
        #[cfg(not(native))] {
            if ms > 1000 { return false; }
            self.millis += ms;
            true
        }
    }
}
#[cfg(native)]
#[unsafe(no_mangle)]
extern "C" fn segel_entry() -> i32 { run(&mut Host::default()) }
#[cfg(not(native))]
fn main() {
    for (open, flip, fail) in [
        /* PROFILES */
    ] {
        let mut host = Host { open, flip, fail, ..Host::default() };
        let status = run(&mut host);
        print!("{status} {} {}", host.polls, host.millis);
        for frame in host.frames { print!(" {frame:016x}"); }
        println!();
    }
}
"""

# Same provider source, settings and opcode IDs as the Segel native build.
RUST_CONFIG = """
#define SEGEL_POLL 1
#define SEGEL_PRESENT 1
#define SEGEL_SLEEP_MS 1
#define OP_POLL 0
#define OP_PRESENT 1
#define OP_SLEEP_MS 3
#define OP_HELD 4
#define OP_PRESSED 5
#define OP_RELEASED 6
#define WINDOW_WIDTH 300
#define WINDOW_HEIGHT 180
#define WINDOW_RESIZABLE 0
#define FRAME_WIDTH 5
#define FRAME_HEIGHT 3
#define FRAME_BYTES 60
#define FRAME_VSYNC 0
#define MAX_SLEEP_MS 1000
#define INPUT_ACTIONS 1
static const char title[] = "Segel screen";
static const SDL_Scancode bindings[INPUT_ACTIONS][8] = {{ SDL_SCANCODE_SPACE }};
"""


def checksum(data):
    value = 0xCBF29CE484222325
    for byte in data:
        value = ((value ^ byte) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return f"{value:016x}"


def oracle(open_polls, flips, fail):
    if fail:
        return 3, 1, 0, []
    stripes = [
        (4 - k if sum(flip <= k + 1 for flip in flips) % 2 else k)
        for k in range(min(5, open_polls))
    ]
    black = bytes([0, 0, 0, 255])
    lit = bytes([240, 30, 90, 255])
    frames = [checksum((black * x + lit + black * (4 - x)) * 3) for x in stripes]
    return 0, min(5, open_polls + 1), 2 * len(frames), frames


def build_command(workspace, extra):
    return pilot.sandbox() + ["--bind", str(workspace), "/work", "--chdir", "/work", *extra]


def run_executable(path, capture=None):
    flags = [
        "--setenv", "SDL_VIDEODRIVER", "dummy", "--setenv", "SDL_RENDER_DRIVER", "software",
        "--ro-bind", str(capture), "/frames.so", "--setenv", "LD_PRELOAD", "/frames.so",
    ] if capture else []
    return pilot.invoke(pilot.sandbox() + flags + ["--ro-bind", str(path), "/application", "--", "/application"],
                        timeout=5, cpu_seconds=2)


def evaluate_segel(work, compiler, source):
    (work / "candidate.sg").write_text(source)
    (work / "project.sgproject").write_text(json.dumps(MANIFEST))
    cases = []
    expected_counts = []
    for open_polls, flips, fail in PROFILES:
        status, polls, millis, frames = oracle(open_polls, flips, fail)
        keys = [{"poll": poll, "change": {kind: "Space"}} for poll in flips for kind in ("down", "up")]
        cases.append({"host": {"application": {"open_polls": open_polls, "keys": keys, "fail_present": fail}},
                      "expect": {"status": "return", "value": {"type": "i32", "value": status}},
                      "expect_frames": frames})
        expected_counts.append((polls, millis))
    start = time.monotonic_ns()
    check = subprocess.run(
        [compiler, "test-ir", work / "project.sgproject"], input=json.dumps({"function": "app::main", "cases": cases}),
        text=True, capture_output=True, timeout=8,
    )
    outcome = {"wall_ns": time.monotonic_ns() - start, "status": check.returncode,
               "stderr": check.stderr, "stdout": check.stdout}
    if check.returncode == 0:
        outcomes = [item["host"]["application"] for item in json.loads(check.stdout)["cases"]]
        outcome["passed"] = [(item["polls"], item["time_ms"]) for item in outcomes] == expected_counts
    result = {"development": outcome}
    if outcome.get("passed"):
        result["native_build"] = pilot.invoke(build_command(work, [
            "--ro-bind", str(compiler), "/segel", "--", "/segel",
            "build", "project.sgproject", "-o", "application"]), timeout=20)
    return result


def evaluate_rust(work, rust, source, runtime):
    frames = ", ".join(f"({polls}, {sum(1 << f for f in flips)}, {str(fail).lower()})"
                       for polls, flips, fail in PROFILES)
    (work / "candidate.rs").write_text(RUST_HOST.replace("/* PROFILES */", frames) + source)
    build = build_command(work, ["--ro-bind", str(rust), "/rust", "--", "/rust/bin/rustc",
                                 "--edition=2024", "-C", "overflow-checks=yes", "-O", "candidate.rs"])
    local = pilot.invoke([*build, "-o", "simulated"], timeout=20)
    result = {"development": {"compile": local}}
    if local["status"] != 0:
        return result
    run = run_executable(work / "simulated")
    expected = [" ".join(map(str, [status, polls, millis, *frames]))
                for status, polls, millis, frames in (oracle(*profile) for profile in PROFILES)]
    result["development"].update(execute=run, passed=run["status"] == 0 and run["output"].splitlines() == expected)
    if not result["development"]["passed"]:
        return result
    (work / "application.c").write_bytes(runtime)
    (work / "application_config.h").write_text(RUST_CONFIG)
    native = pilot.invoke([*build, "--cfg", "native", "-C", "panic=abort",
                           "--crate-type=staticlib", "-o", "application.a"], timeout=20)
    if native["status"] == 0:
        flags = shlex.split(subprocess.check_output(["pkg-config", "--cflags", "--libs", "sdl3"], text=True))
        native["link"] = pilot.invoke(build_command(work, [
            "--", "cc", "-no-pie", "-O2", "-DSEGEL_SDL", "-std=c11", "-Wl,--build-id=none",
            "application.c", "application.a", *flags, "-ldl", "-lpthread", "-lm", "-o", "application",
        ]), timeout=20)
    result["native_build"] = native
    return result


def verify(lane, compiler, rust, runtime, source, capture):
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        result = evaluate_segel(work, compiler, source) if lane == "segel" else evaluate_rust(work, rust, source, runtime)
        native = work / "application"
        if native.exists():
            result["bytes"] = native.stat().st_size
            result["executable_sha256"] = hashlib.sha256(native.read_bytes()).hexdigest()
            observed = run_executable(native, capture)
            wanted = ["frame " + frame for frame in oracle(5, (), False)[3]]
            actual = [line for line in observed["output"].splitlines() if line.startswith("frame ")]
            result["native_frames"] = {**observed, "passed": observed["status"] == 0 and actual == wanted}
        result["passed"] = result.get("native_frames", {}).get("passed", False)
        return result


def record_trial(report, args, compiler, rust, runtime, capture):
    for lane, source in CONTROLS.items():
        control = verify(lane, compiler, rust, runtime, source, capture)
        assert control["passed"], control
        report["controls"][lane] = control
    args.out.write_text(json.dumps(report, indent=2) + "\n")
    if args.controls_only:
        return
    if args.replay:
        previous = json.loads(args.replay.read_bytes())
        assert previous["compiler_sha256"] == report["compiler_sha256"]
        assert previous["runtime_sha256"] == report["runtime_sha256"]
        report["replay_sha256"] = hashlib.sha256(args.replay.read_bytes()).hexdigest()
        attempts = ((row["lane"], row["prompt"], row["generation"]) for row in previous["results"])
    else:
        attempts = model_attempts(args)
        if args.repair_from:
            report["repair_parent_sha256"] = hashlib.sha256(args.repair_from.read_bytes()).hexdigest()
    for lane, prompt, generation in attempts:
        row = {"lane": lane, "prompt": prompt, "generation": generation}
        if generation["ok"]:
            source = re.sub(r"\A```[^\n]*\n|\n```\Z", "", generation["text"].strip()).strip()
            if 0 < len(source.encode()) <= 8192:
                try:
                    row["validation"] = verify(lane, compiler, rust, runtime, source, capture)
                except subprocess.TimeoutExpired:
                    row["validation"] = {"passed": False, "failure": "validation_timeout"}
            else:
                row["validation"] = {"passed": False, "failure": "source_size"}
        report["results"].append(row)
        data = json.dumps(report, indent=2) + "\n"
        if os.environ.get("NVIDIA_API_KEY") and os.environ["NVIDIA_API_KEY"] in data:
            raise ValueError("possible credential in provider response")
        temporary = args.out.with_suffix(".tmp")
        temporary.write_text(data)
        temporary.replace(args.out)
        print(lane, row.get("validation", {}).get("passed"), generation["failure"], flush=True)
        if generation["failure"] == "rate_limit":
            break


def model_attempts(args):
    previous = {}
    if args.repair_from:
        for row in json.loads(args.repair_from.read_bytes())["results"]:
            if row.get("generation", {}).get("ok") and not row.get("validation", {}).get("passed"):
                previous[row["lane"]] = row["generation"]["text"]
    for lane in (("segel", "rust") if args.reverse else ("rust", "segel")):
        if args.repair_from and lane not in previous:
            continue
        with tempfile.TemporaryDirectory() as directory:
            session = provider.Session(args.opencode.resolve(strict=True), Path(directory))
            session.config["providers"] = {"nvidia": {"models": {
                "z-ai/glm-5.3-flash": {"body": {"reasoning_effort": "low"}},
            }}}
            session.config_path.write_text(json.dumps(session.config))
            prompt = TASK + "\n\n" + REFERENCE[lane]
            if args.repair_from:
                prompt += "\n\nEarlier response:\n" + previous[lane] + "\n\nVisible feedback:\n" + REPAIR
            generation = session.generate(prompt, args.timeout, 0)
        yield lane, prompt, generation


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("opencode", "segel", "out"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    parser.add_argument("--timeout", type=int, default=120)
    parser.add_argument("--reverse", action="store_true", help="generate Segel before Rust")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--controls-only", action="store_true")
    mode.add_argument("--replay", type=Path)
    mode.add_argument("--repair-from", type=Path)
    args = parser.parse_args()
    if args.out.exists():
        parser.error("output already exists")
    compiler = args.segel.resolve(strict=True)
    rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parents[1]
    runtime = (ROOT / "crates/segel-native/src/application.c").read_bytes()
    report = {
        "model": provider.MODEL, "reasoning_effort": "low", "timeout_s": args.timeout,
        "lane_order": ["segel", "rust"] if args.reverse else ["rust", "segel"],
        "opencode_version": subprocess.check_output([args.opencode, "--version"], text=True).strip(),
        "sdl_version": subprocess.check_output(["pkg-config", "--modversion", "sdl3"], text=True).strip(),
        "compiler_sha256": hashlib.sha256(compiler.read_bytes()).hexdigest(),
        "runtime_sha256": hashlib.sha256(runtime).hexdigest(),
        "rust_version": subprocess.check_output([rust / "bin/rustc", "--version"], text=True).strip(),
        "controls": {}, "results": [],
    }
    with tempfile.TemporaryDirectory() as directory:
        capture = Path(directory) / "frames.so"
        flags = shlex.split(subprocess.check_output(["pkg-config", "--cflags", "--libs", "sdl3"], text=True))
        subprocess.run(["cc", "-O2", "-shared", "-fPIC", Path(__file__).with_name("native_frames.c"),
                        *flags, "-ldl", "-o", capture], check=True, timeout=20)
        record_trial(report, args, compiler, rust, runtime, capture)


CONTROLS = {
    "segel": """
        pub fn main() -> i32 effects(io) {
            var reverse = false;
            for frame in 0usize..5 {
                if !host::poll() { return 0; }
                if host::pressed(.flip) { reverse = !reverse; }
                let column = if reverse { 4 - frame } else { frame };
                var pixels = [0u8; 60];
                for i in 0usize..15 {
                    pixels[i * 4 + 3] = 255;
                    if i % 5 == column {
                        pixels[i * 4] = 240;
                        pixels[i * 4 + 1] = 30;
                        pixels[i * 4 + 2] = 90;
                    }
                }
                if !host::present(&pixels) || !host::sleep_ms(2) { return 3; }
            }
            return 0;
        }
    """,
    "rust": """
        fn run(host: &mut Host) -> i32 {
            let mut reverse = false;
            for frame in 0..5 {
                if !host.poll() { return 0; }
                if host.pressed(Action::Flip) { reverse = !reverse; }
                let column = if reverse { 4 - frame } else { frame };
                let mut pixels = [0u8; 60];
                for (i, pixel) in pixels.chunks_exact_mut(4).enumerate() {
                    pixel.copy_from_slice(if i % 5 == column { &[240, 30, 90, 255] } else { &[0, 0, 0, 255] });
                }
                if !host.present(&pixels) || !host.sleep_ms(2) { return 3; }
            }
            0
        }
    """,
}

if __name__ == "__main__":
    main()
