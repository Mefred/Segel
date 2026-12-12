"""Compare controlled Rust and Segel edits to an existing two-module decoder."""

import argparse
from contextlib import ExitStack
import fcntl
import hashlib
import json
from pathlib import Path
import platform
import random
import subprocess
import tempfile
import time

import matched
import opencode_provider as provider

LANES = ("rust-source", "rust-body", "segel-source", "segel-statements")
FUNCTIONS = {"wire": "word", "app": "decode"}
FILES = ("wire", "app", "root")
FORMATS = {
    "network_bias": (
        "Decode a big-endian unsigned word. Return its value minus 500, floored at zero.",
        lambda data: int.from_bytes(data, "big"), lambda word: max(word - 500, 0),
        "return (first << 8) | second;",
        "let value = word(first, second); if (value < 500) { return 0; } return value - 500;",
    ),
    "signed_center": (
        "Decode a little-endian signed two's-complement word. Return its distance from -120.",
        lambda data: int.from_bytes(data, "little", signed=True), lambda word: abs(word + 120),
        "let raw = first | (second << 8); if (raw >= 32768) { return raw - 65536; } return raw;",
        "let value = word(first, second) + 120; if (value < 0) { return -value; } return value;",
    ),
    "seven_bit_groups": (
        "Decode an unsigned base-128 word, first byte least significant. Both bytes must be below 128. "
        "Return -1 from both functions for an invalid input. Otherwise return the decoded word "
        "from word and twice the word plus one from decode.",
        lambda data: int.from_bytes(data, "little") - 128 * data[1] if max(data) < 128 else -1,
        lambda word: -1 if word < 0 else 2 * word + 1,
        "if (first >= 128 || second >= 128) { return -1; } return first | (second << 7);",
        "let value = word(first, second); if (value < 0) { return -1; } return 2 * value + 1;",
    ),
    "tagged_counter": (
        "A big-endian word is valid only if its top three bits represent 5. The other 13 bits "
        "hold the counter. Return -1 on invalid input in both functions. Otherwise word "
        "returns the counter and decode returns the counter rounded up to the next multiple of 32.",
        lambda data: int.from_bytes(data, "big") % 8192 if data[0] // 32 == 5 else -1,
        lambda word: -1 if word < 0 else ((word + 31) // 32) * 32,
        "if (first >> 5 != 5) { return -1; } return ((first & 31) << 8) | second;",
        "let value = word(first, second); if (value < 0) { return -1; } return ((value + 31) / 32) * 32;",
    ),
    "decimal_record": (
        "Read four packed decimal digits, first byte before second and high nibble before low. "
        "Reject any digit above 9 with -1 in both functions. Otherwise word returns its decimal "
        "value and decode returns the amount by which it exceeds 1200, floored at zero.",
        lambda data: int(data.hex()) if data.hex().isdigit() else -1,
        lambda word: -1 if word < 0 else max(word - 1200, 0),
        "let a = first >> 4; let b = first & 15; let c = second >> 4; let d = second & 15; "
        "if (a > 9 || b > 9 || c > 9 || d > 9) { return -1; } return a * 1000 + b * 100 + c * 10 + d;",
        "let value = word(first, second); if (value < 0) { return -1; } "
        "if (value < 1200) { return 0; } return value - 1200;",
    ),
}
EDGES = [(0, 0), (1, 2), (255, 0), (0, 255), (127, 128), (128, 127),
         (0xA0, 0), (0xBF, 255), (0x12, 0x99), (0x99, 0x99), (127, 255), (255, 255)]


def cases(name, seed):
    _, word, decode, *_ = FORMATS[name]
    rng = random.Random(f"{seed}:{name}")
    candidates = dict.fromkeys(EDGES)
    while len(candidates) < 64:
        # Balance valid tags, decimal records and unrestricted bytes in every trial.
        a, b = rng.randrange(256), rng.randrange(256)
        mode = len(candidates) % 3
        if mode == 1:
            a = 0xA0 | (a & 31)
        elif mode == 2:
            a, b = (int(f"{byte % 100:02d}", 16) for byte in (a, b))
        candidates[a, b] = None
    output = []
    for a, b in candidates:
        value = word(bytes((a, b)))
        output.append([a, b, value, decode(value)])
    return output


def source(lane, bodies):
    rust = lane.startswith("rust")
    sources = {}
    for module, fn in FUNCTIONS.items():
        prefix = ("use crate::wire::word;\n" if rust else "use wire::word;\n") if module == "app" else ""
        head = f"pub fn {fn}(first: i32, second: i32) -> i32 "
        body = bodies[module].strip()
        if not body.startswith(("{", "=")):
            body = "{\n" + body + "\n}"
        sources[module] = prefix + head + body + "\n"
    return sources


def write_project(directory, sources, main):
    for name in FILES:
        (directory / f"{name}.sg").write_text(main if name == "root" else sources[name])
    (directory / "project.sgproject").write_text(json.dumps({
        "format": 1, "root": "root",
        "modules": [{"name": name, "path": f"{name}.sg"} for name in FILES],
    }))


def native(args, lane, sources, rows):
    rust = lane.startswith("rust")
    with tempfile.TemporaryDirectory(prefix="segel-maintenance-native-") as workspace:
        work = Path(workspace)
        checks = []
        for index, (first, second, word, result) in enumerate(rows, 1):
            for fn, want in (("word", word), ("decode", result)):
                check = f"{fn}({first}, {second}) != {want}"
                code = 2 * index - (fn == "word")
                checks.append(f"if {check} {{ std::process::exit({code}); }}" if rust
                              else f"if ({check}) return {code};")
        statements = "\n".join(checks)
        argv = matched.pilot.sandbox() + ["--bind", workspace, "/work", "--chdir", "/work"]
        if rust:
            for name, text in sources.items():
                (work / f"{name}.rs").write_text(text)
            (work / "root.rs").write_text("mod wire; mod app; use wire::word; use app::decode;\n"
                                         f"fn main() {{\n{statements}\n}}")
            argv += ["--ro-bind", str(args.rust), "/rust", "--", "/rust/bin/rustc", "--edition=2024",
                     "-O", "-C", "overflow-checks=yes", "root.rs", "-o", "program"]
        else:
            main = "use wire::word; use app::decode;\n" + f"fn main() -> i32 {{\n{statements}\nreturn 0; }}"
            write_project(work, sources, main)
            argv += ["--ro-bind", str(args.segel), "/segel", "--", "/segel", "build",
                     "--shared-ir", "project.sgproject", "-o", "program"]
        build = matched.pilot.invoke(argv, timeout=30)
        evidence = {"build": build}
        if build["status"] == 0 and (work / "program").is_file():
            evidence["validate"] = matched.pilot.invoke(matched.pilot.sandbox() +
                ["--ro-bind", str(work / "program"), "/candidate", "--", "/candidate"], timeout=5)
        return evidence


def fail_feedback(outcome, rows):
    stage = outcome.get("validate", outcome["build"])
    if "validate" in outcome and 1 <= stage["status"] <= 2 * len(rows):
        index = stage["status"] - 1
        a, b, word, result = rows[index // 2]
        return f"word({a}, {b}) must return {word}." if index % 2 == 0 else f"decode({a}, {b}) must return {result}."
    return stage["output"][:600] or f"Validation exited with {stage['status']}."


def test_session(session, version, rows):
    evidence = []
    for col, (module, name) in enumerate(FUNCTIONS.items(), 2):
        run = matched.request(session, {"op": "test_ir", "version": version,
            "function": f"{module}::{name}", "first_failure": True,
            "cases": [{"args": row[:2], "expect": {"status": "return", "value":
                     {"type": "i32", "value": row[col]}}} for row in rows]})
        evidence.append(run)
        reply = run["reply"]
        if not reply.get("passed"):
            if failure := reply.get("failure"):
                row = rows[failure["index"]]
                return evidence, f"{name}{tuple(row[:2])} expected {row[col]}; {failure['case']['result']}"
            return evidence, str(reply)[:600]
    return evidence, None


def prompt_for(lane, spec, context, rows):
    rust = lane.startswith("rust")
    if lane.endswith("source"):
        output = "Return both complete updated module files as JSON strings."
    elif rust:
        output = "Return only the new braced function bodies as JSON strings; the headers stay fixed."
    else:
        output = "Return only statements for each function as JSON strings; the tool adds the outer braces."
    syntax = ("Rust edition 2024; overflow checks are enabled."
              if rust else "Segel uses var for mutable bindings, explicit return and semicolons. "
              "Conditionals use parentheses. Integers have no methods. Call the imported helper as word(first, second).")
    return (f"Maintain a binary decoder for a new record format. Both inputs are bytes in 0..255. "
            f"Change word in wire and decode in app. Keep both signatures and call word from decode. "
            f"New format: {spec}\n{syntax}\n{output} Keys wire and app only.\n"
            + "\n".join(f"{key}:\n{value}" for key, value in context.items())
            + "\nVisible rows [first, second, word, decode]: " + json.dumps(rows, separators=(",", ":")))


def decode_envelope(text):
    payload = json.loads(matched.extract_code(text).strip())
    if not isinstance(payload, dict) or set(payload) != set(FUNCTIONS):
        raise ValueError("expected wire and app keys")
    if not all(isinstance(v, str) and 0 < len(v.encode()) <= 4096 for v in payload.values()):
        raise ValueError("expected two bounded nonempty source strings")
    return payload


def trial(args, lane, name, rows):
    started = time.monotonic_ns()
    visible, hidden = rows[:16], rows[16:]
    initial = source(lane, {"wire": "return first | (second << 8);", "app": "return word(first, second);"})
    revision, attempts = 1, []
    with tempfile.TemporaryDirectory(prefix="segel-maintenance-model-") as directory, ExitStack() as cleanup:
        root = Path(directory)
        agent = provider.Session(args.opencode, root, model=args.model)
        session = None
        semantic = lane == "segel-statements"
        context_log = None
        initial_context = None
        if semantic:
            write_project(root, initial, "fn main() -> i32 = 0;")
            session = cleanup.enter_context(subprocess.Popen(
                [args.segel, "session", root / "project.sgproject"], stdin=subprocess.PIPE,
                stdout=subprocess.PIPE, text=True))
            cleanup.callback(session.stdin.close)
            context_log = matched.request(session, {"op": "context", "version": revision,
                "names": ["wire::word", "app::decode"], "bodies": True})
            initial_context = context_log
            context = {entry["module"]: entry["header"] + " " + entry["body"]
                       for entry in context_log["reply"]["functions"]}
        else:
            context = initial
        prompt = prompt_for(lane, FORMATS[name][0], context, visible)
        for _ in range(args.attempts):
            generation = agent.generate(prompt, args.timeout, retries=0)
            attempt = {"prompt": prompt, "generation": generation}
            attempts.append(attempt)
            if not generation["ok"]:
                break
            try:
                candidate = decode_envelope(generation["text"])
            except (ValueError, RecursionError):
                prompt = "Repair the response. Return a JSON object with exactly two string keys, wire and app."
                attempt["diagnostic"] = prompt
                continue
            sources = candidate if lane.endswith("source") else source(lane, candidate)
            if semantic:
                spans = context_log["reply"]["functions"]
                changes = []
                for entry in spans:
                    module = entry["module"]
                    body = sources[module].split(" -> i32 ", 1)[1].strip()
                    changes.append({"module": module, **entry["body_span"],
                                    "expected": entry["body"], "replacement": body})
                edit = matched.request(session, {"op": "edit_project", "version": revision, "edits": changes})
                attempt["edit"] = edit
                reply = edit["reply"]
                diagnostic = None
                if reply["status"] == "ok" and reply["valid"]:
                    revision = reply["version"]
                    context_log = matched.request(session, {"op": "context", "version": revision,
                        "names": ["wire::word", "app::decode"], "bodies": True})
                    attempt["updated_context"] = context_log
                    attempt["development_ir"], diagnostic = test_session(session, revision, visible)
                else:
                    diagnostic = str(reply.get("candidate_diagnostic", reply))[:600]
            else:
                outcome = native(args, lane, sources, visible)
                attempt["development_native"] = outcome
                diagnostic = None if matched.pilot.passed(outcome) else fail_feedback(outcome, visible)
            if diagnostic is None:
                attempt["held_out"] = native(args, lane, sources, hidden)
                attempt["sources"] = sources
                break
            attempt["diagnostic"] = diagnostic
            prompt = "Repair both entries and return the JSON object. Development failure: " + diagnostic
    return {"attempts": attempts, "context": initial_context,
            "wall_ms": (time.monotonic_ns() - started) / 1e6,
            "solved": matched.pilot.passed(attempts[-1].get("held_out", {}))}


def controls(args, names):
    output = {}
    for name in names:
        _, _, _, wire, app = FORMATS[name]
        rows = cases(name, args.seed)
        for lane in ("rust-body", "segel-statements"):
            # Rust accepts these statement bodies too, with its ordinary conditional spelling.
            sources = source(lane, {"wire": wire, "app": app})
            evidence = native(args, lane, sources, rows)
            if not matched.pilot.passed(evidence):
                raise SystemExit(f"Trusted control failed for {name}/{lane}: {evidence}")
            output[f"{name}/{lane}"] = evidence
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("opencode", "segel"):
        parser.add_argument(f"--{name}", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--model", choices=provider.MODELS, default=provider.MODEL)
    parser.add_argument("--lanes", nargs="+", choices=LANES, default=LANES)
    parser.add_argument("--tasks", nargs="+", choices=tuple(FORMATS), default=tuple(FORMATS))
    parser.add_argument("--seed", type=int, default=48157)
    parser.add_argument("--repeats", type=int, default=4)
    parser.add_argument("--attempts", type=int, default=2)
    parser.add_argument("--timeout", type=int, default=85)
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--controls-only", action="store_true")
    args = parser.parse_args()
    if min(args.repeats, args.attempts, args.timeout) < 1:
        parser.error("repeats, attempts and timeout must be positive")
    if len(set(args.tasks)) < len(args.tasks) or len(set(args.lanes)) < len(args.lanes):
        parser.error("duplicate tasks or lanes")
    args.rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parent.parent
    metadata = {key: getattr(args, key) for key in ("model", "seed", "repeats", "attempts", "timeout")}
    metadata.update(lanes=list(args.lanes), tasks=list(args.tasks), platform=platform.platform(),
                    opencode=subprocess.check_output([args.opencode, "--version"], text=True).strip(),
                    rustc=subprocess.check_output([args.rust / "bin/rustc", "--version"], text=True).strip(),
                    compiler_sha256=hashlib.sha256(args.segel.read_bytes()).hexdigest(),
                    harness_sha256=hashlib.sha256(Path(__file__).read_bytes()).hexdigest())
    with args.out.with_suffix(args.out.suffix + ".lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            parser.error("another maintenance runner owns this report")
        if args.resume:
            report = json.loads(args.out.read_text())
            if metadata != report["metadata"]:
                parser.error("resume requires an identical trial configuration and toolchain")
        else:
            if args.out.exists():
                parser.error("choose a new output or use --resume")
            started = time.monotonic_ns()
            report = {"metadata": metadata, "controls": controls(args, args.tasks), "results": [],
                      "started_unix": int(time.time())}
            report["setup_ms"] = (time.monotonic_ns() - started) / 1e6
            matched.save_report(args.out, report)
        if args.controls_only:
            return
        if report.get("resume_after_unix", 0) > time.time():
            return
        report.pop("resume_after_unix", None)
        report.pop("stopped", None)
        done = {(row["task"], row["repetition"], row["lane"]) for row in report["results"]}
        order = random.Random(args.seed)
        consecutive_timeouts = 0
        for repetition in range(args.repeats):
            for task in args.tasks:
                rows = cases(task, args.seed + repetition)
                lanes = list(args.lanes)
                order.shuffle(lanes)
                for lane in lanes:
                    if (task, repetition, lane) in done:
                        continue
                    started = time.monotonic_ns()
                    try:
                        result = trial(args, lane, task, rows)
                    except KeyboardInterrupt:
                        report.setdefault("interruptions", []).append({
                            "task": task, "repetition": repetition, "lane": lane,
                            "wall_ms": (time.monotonic_ns() - started) / 1e6,
                        })
                        report["stopped"] = "interrupted"
                        matched.save_report(args.out, report)
                        return
                    report["results"].append({"task": task, "repetition": repetition, "lane": lane,
                                              "cases": rows, **result})
                    generation = result["attempts"][-1]["generation"]
                    failure = generation.get("failure")
                    consecutive_timeouts = consecutive_timeouts + 1 if failure == "timeout" else 0
                    if failure and (failure != "timeout" or consecutive_timeouts == 2):
                        report["stopped"] = failure
                        wait = generation["provider_error"].get("retryAfterMs")
                        if failure == "rate_limit":
                            delay = max(1, wait / 1000) if isinstance(wait, (int, float)) else 300
                            report["resume_after_unix"] = int(time.time() + delay + 1)
                    matched.save_report(args.out, report)
                    print(f"{task}/{repetition}/{lane}: {result['solved']} ({failure or 'completed'})", flush=True)
                    if "stopped" in report:
                        return
        matched.save_report(args.out, report)


if __name__ == "__main__":
    main()
