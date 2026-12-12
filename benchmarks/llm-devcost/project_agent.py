"""Matched autonomous decoder agents with host-side, isolated validation."""

import argparse
from contextlib import ExitStack, contextmanager
import fcntl
import hashlib
import json
import multiprocessing
from pathlib import Path
import platform
import random
import resource
import socketserver
import subprocess
import tempfile
import time

import mcp_project
import project_maintenance as project
from project_maintenance import matched, provider

LANES = ("rust-tools", "segel-mcp")
KEYS = ("wire", "app")
MAX_FRAME = 65536
PROXY = """import socket, sys
with socket.socket(socket.AF_UNIX) as s:
    s.connect('/validation/tool.sock')
    answer = s.makefile('rb')
    for request in sys.stdin.buffer:
        s.sendall(request)
        if 'id' not in __import__('json').loads(request):
            continue
        reply = answer.readline()
        if not reply:
            break
        sys.stdout.buffer.write(reply)
        sys.stdout.buffer.flush()
"""

SEGEL_ROOT = (
    "use app::decode;\nfn main(" + mcp_project.MAIN.split("\nfn main(", 1)[1]
).replace(
    "        bytes[0] = (value & 255) as u8;\n        bytes[1] = (value >> 8) as u8;",
    "        var encoded: [u8; 4] = [0; 4];\n"
    "        core::store_le::<u32>(encoded, 0, core::bit_cast::<u32>(value));",
).replace("sent < 2", "sent < 4").replace("&bytes[sent..2]", "&encoded[sent..4]")
RUST_ROOT = """mod app;
mod wire;
use std::io::{self, Read, Write};
fn main() {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut record = [0u8; 2];
    loop {
        match input.read(&mut record[..1]) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => std::process::exit(2),
        }
        if input.read_exact(&mut record[1..]).is_err() { std::process::exit(1); }
        let value = app::decode(i32::from(record[0]), i32::from(record[1]));
        if output.write_all(&value.to_le_bytes()).is_err() { std::process::exit(4); }
    }
    if output.flush().is_err() { std::process::exit(4); }
}
"""
INITIAL = {"wire": "return first | (second << 8);", "app": "return word(first, second);"}


def tool(name, description, **props):
    return {"name": name, "description": description, "inputSchema": {
        "type": "object", "properties": props, "required": list(props), "additionalProperties": False,
    }}


REV = {"type": "integer"}
TEXT = {"type": "string", "maxLength": 4096}
TOOLS = [
    tool("context", "Read the current revision, assigned modules and editable text."),
    tool("edit", "Try one atomic change. Supply both entries and the current revision.",
         revision=REV, wire=TEXT, app=TEXT),
    tool("test", "Run visible checks for this revision.", revision=REV),
    tool("build", "Build the current revision for independent validation.", revision=REV),
]


def build(args, lane, work, sources, root, *, check_only=False):
    work.mkdir(exist_ok=True)
    argv = matched.pilot.sandbox() + ["--bind", str(work), "/work", "--chdir", "/work"]
    if lane == "rust-tools":
        for name, code in {**sources, "root": root}.items():
            (work / f"{name}.rs").write_text(code)
        argv += ["--ro-bind", str(args.rust), "/rust", "--", "/rust/bin/rustc", "--edition=2024",
                 "-C", "overflow-checks=yes", "root.rs"]
        argv += ["--emit=metadata", "-o", "metadata"] if check_only else ["-O", "-o", "program"]
    else:
        project.write_project(work, sources, root)
        manifest = work / "project.sgproject"
        config = json.loads(manifest.read_text())
        config["streams"] = ["stdin", "stdout"]
        manifest.write_text(json.dumps(config))
        argv += ["--ro-bind", str(args.segel), "/segel", "--", "/segel"]
        argv += ["check", "--json", "project.sgproject"] if check_only else [
            "build", "--shared-ir", "project.sgproject", "-o", "program"]
    return matched.pilot.invoke(argv, timeout=30)


def oracle(executable, rows, *, truncated=False):
    data = bytes(value for row in rows for value in row[:2])
    expected = b"".join(row[3].to_bytes(4, "little", signed=True) for row in rows)
    if truncated:
        data += b"\x03"
    command = matched.pilot.sandbox() + ["--ro-bind", str(executable), "/candidate", "--", "/candidate"]
    start = time.monotonic_ns()

    def limits():
        matched.pilot.limits(cpu_seconds=4)
        resource.setrlimit(resource.RLIMIT_FSIZE, (65536,) * 2)

    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        try:
            result = subprocess.run(command, input=data, stdout=out, stderr=err, timeout=6, preexec_fn=limits)
        except subprocess.TimeoutExpired:
            return {"passed": False, "timeout": True, "wall_ns": time.monotonic_ns() - start}
        out.seek(0)
        actual = out.read(len(expected) + 1)
    return {"passed": result.returncode == int(truncated) and actual == expected,
            "status": result.returncode, "actual": actual.hex(), "expected": expected.hex(),
            "wall_ns": time.monotonic_ns() - start}


class Tools:
    def __init__(self, args, lane, directory, visible, stack):
        self.args, self.lane, self.directory, self.visible = args, lane, directory, visible
        self.session = None
        self.revision = 1
        self.built_revision = None
        self.log = []
        self.sources = project.source(lane, INITIAL)
        self.root = RUST_ROOT if lane == "rust-tools" else SEGEL_ROOT
        self.application = args.scenario == "application"
        self.schemas = TOOLS
        if self.application:
            self.sources = dict.fromkeys(KEYS, "")
            self.root = ""
            self.schemas = [TOOLS[0], tool("edit", "Try one atomic change containing three complete files.",
                                          revision=REV, wire=TEXT, app=TEXT, root=TEXT), *TOOLS[2:]]
        elif lane == "segel-mcp":
            fixture = directory / "session"
            fixture.mkdir()
            # The persistent project checks both modules. The protected hosted
            # driver is linked only during the explicit native build.
            project.write_project(fixture, self.sources, "fn main() -> i32 = 0;")
            self.session = stack.enter_context(subprocess.Popen(
                [args.segel, "session", fixture / "project.sgproject"], stdin=subprocess.PIPE,
                stdout=subprocess.PIPE, text=True))
            stack.callback(self.session.stdin.close)
        self.executable = directory / "native" / "program"

    def query(self):
        return matched.request(self.session, {"op": "context", "version": self.revision,
            "names": ["wire::word", "app::decode"], "bodies": True})

    def call(self, name, arguments, log):
        if name == "context" and arguments == {}:
            if self.session:
                log["compiler"] = context = self.query()
                modules = {item["module"]: item["header"] + " " + item["body"]
                           for item in context["reply"]["functions"]}
            else:
                modules = {**self.sources, "root": self.root} if self.application else self.sources
            return {"revision": self.revision, "modules": modules}
        if type(arguments.get("revision")) is not int or arguments["revision"] != self.revision:
            return {"revision": self.revision, "error": "stale_revision"}
        fields = {*KEYS, "root"} if self.application else set(KEYS)
        if name == "edit" and arguments.keys() == {"revision", *fields}:
            root = arguments.get("root", self.root)
            if not isinstance(root, str) or len(root.encode()) > 4096:
                raise ValueError("root must be a bounded UTF-8 source string")
            if self.application:
                sources = {key: arguments[key] for key in KEYS}
                if not all(isinstance(text, str) and len(text.encode()) <= 4096 for text in sources.values()):
                    raise ValueError("modules must contain bounded UTF-8 source strings")
            else:
                bodies = project.decode_envelope(json.dumps({key: arguments[key] for key in KEYS}))
                sources = project.source(self.lane, bodies)
            if self.session:
                log["context"] = context = self.query()
                changes = [{"module": item["module"], **item["body_span"], "expected": item["body"],
                            "replacement": sources[item["module"]].split(" -> i32 ", 1)[1].strip()}
                           for item in context["reply"]["functions"]]
                log["edit"] = edit = matched.request(self.session, {
                    "op": "edit_project", "version": self.revision, "edits": changes})
                reply = edit["reply"]
                if not reply.get("valid"):
                    diagnostic = reply.get("candidate_diagnostic", reply)
                    return {"revision": self.revision, "diagnostic": diagnostic}
            else:
                log["check"] = checked = build(self.args, self.lane, self.directory / "check",
                                               sources, root, check_only=True)
                if checked["status"] != 0:
                    return {"revision": self.revision, "diagnostic": checked["output"][:600]}
            if self.session:
                self.revision = reply["version"]
            elif sources != self.sources or root != self.root:
                self.revision += 1
            self.sources, self.root = sources, root
            return {"revision": self.revision, "accepted": True}
        if name == "test" and arguments.keys() == {"revision"}:
            if self.application:
                work = self.directory / "visible"
                log["build"] = compiled = build(self.args, self.lane, work, self.sources, self.root)
                diagnostic = None
                if compiled["status"] != 0:
                    diagnostic = compiled["output"][:600] or "Visible build failed."
                else:
                    log["tests"] = visible = oracle(work / "program", self.visible)
                    if not visible["passed"]:
                        diagnostic = {key: visible[key] for key in ("status", "actual", "expected")
                                      if key in visible} or "The visible run timed out."
            elif self.session:
                log["tests"], diagnostic = project.test_session(self.session, self.revision, self.visible)
            else:
                log["tests"] = result = project.native(self.args, self.lane, self.sources, self.visible)
                diagnostic = None if matched.pilot.passed(result) else project.fail_feedback(result, self.visible)
            return {"revision": self.revision, "passed": diagnostic is None,
                    **({"diagnostic": diagnostic} if diagnostic else {})}
        if name == "build" and arguments.keys() == {"revision"}:
            log["build"] = result = build(self.args, self.lane, self.executable.parent, self.sources, self.root)
            if result["status"] == 0 and self.executable.is_file():
                self.built_revision = self.revision
                return {"revision": self.revision, "built": True}
            return {"revision": self.revision, "diagnostic": result["output"][:600]}
        raise ValueError("Invalid tool arguments")


@contextmanager
def transport(directory, tools):
    state_path = directory.parent / "tool-state.json"

    class Handler(socketserver.StreamRequestHandler):
        def handle(self):
            while wire := self.rfile.readline(MAX_FRAME + 1):
                if len(wire) > MAX_FRAME:
                    break
                request = json.loads(wire)
                if "id" not in request:
                    continue
                started = time.monotonic_ns()
                method = request.get("method")
                log = {"request_bytes": len(wire), "method": method}
                try:
                    if method == "initialize":
                        result = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                                  "serverInfo": {"name": "decoder", "version": "1"}}
                    elif method == "tools/list":
                        result = {"tools": tools.schemas}
                    elif method == "tools/call":
                        params = request["params"]
                        log["tool"] = params["name"]
                        reply = tools.call(params["name"], params.get("arguments", {}), log)
                        result = {"content": [{"type": "text", "text": json.dumps(reply, separators=(",", ":"))}]}
                    elif method == "ping":
                        result = {}
                    else:
                        raise ValueError("Unknown method")
                except (ValueError, KeyError, TypeError, OSError) as error:
                    result = {"isError": True, "content": [{"type": "text", "text": str(error)}]}
                encoded = (json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}) + "\n").encode()
                tools.log.append({**log, "reply_bytes": len(encoded),
                                  "wall_ns": time.monotonic_ns() - started})
                matched.save_report(state_path, {"log": tools.log, "revision": tools.revision,
                                                 "built_revision": tools.built_revision})
                self.wfile.write(encoded)

    directory.mkdir()
    with socketserver.UnixStreamServer(str(directory / "tool.sock"), Handler) as server:
        worker = multiprocessing.get_context("fork").Process(target=server.serve_forever)
        worker.start()
        try:
            yield
        finally:
            worker.terminate()
            worker.join(timeout=3)
            if worker.is_alive():
                worker.kill()
                worker.join()
            if state_path.exists():
                state = json.loads(state_path.read_text())
                tools.log, tools.revision = state["log"], state["revision"]
                tools.built_revision = state["built_revision"]


def trial(args, lane, name, rows):
    started = time.monotonic_ns()
    with tempfile.TemporaryDirectory(prefix="segel-agent-") as directory, ExitStack() as stack:
        root = Path(directory)
        tools = Tools(args, lane, root, rows[:16], stack)
        socket_dir = root / "transport"
        agent = provider.Session(args.opencode, root, model=args.model)
        agent.attach_mcp("decoder", ["/usr/bin/python3", "-c", PROXY],
                         ["--ro-bind", str(socket_dir), "/validation"], [tool["name"] for tool in tools.schemas],
                         "Use the decoder tools for the assigned project.")
        syntax = ("Use Rust block bodies." if lane == "rust-tools" else
                  "Use Segel blocks with explicit return, semicolons, and parentheses around conditions. "
                  "Call the imported word helper by its short name.")
        prompt = ("Maintain the two-module binary decoder. The first and second arguments are bytes in 0..255. "
                  "Change word in wire and decode in app, preserving their signatures. "
                  f"decode calls word. New record format: {project.FORMATS[name][0]} "
                  f"{syntax} Inspect context, atomically edit both bodies, run visible tests, and build. "
                  "Pass the latest revision to each tool.")
        if tools.application:
            language = ("Rust edition 2024. Available module files are root.rs, app.rs and wire.rs."
                        if lane == "rust-tools" else
                        "Segel. The closed project contains root.sg, app.sg and wire.sg. It grants stdin and stdout. "
                        "Use root fn main(input: &mut host::Reader, output: &mut host::Writer) -> i32 effects(io). "
                        "host::read(input, &mut array[start..end]) and host::write(output, &array[start..end]) "
                        "return Result<usize, host::IoError> with contextual .Ok/.Err variants. Use match and explicit return. "
                        "core::store_le::<u32>(array, 0, core::bit_cast::<u32>(value)) writes a signed value as four bytes.")
            prompt = ("Implement a complete binary utility from empty files. Read two-byte binary records "
                      "from stdin and write each decoded result to stdout as a signed 32-bit little-endian value. "
                      "Exit 0 for clean EOF, 1 for a truncated record, and preserve any completed output. "
                      f"Record format: {project.FORMATS[name][0]} In that specification, word is an intermediate "
                      "value and decode supplies the output. Use app/wire modules as useful. "
                      f"{language} Use context, edit, test and build with the latest revision.")
        with transport(socket_dir, tools):
            generated = agent.generate(prompt, args.timeout, retries=0)
        evidence = {"prompt": prompt, "generation": generated, "tools": tools.log,
                    "config": agent.config, "native": []}
        if tools.built_revision == tools.revision:
            evidence["native"] = [oracle(tools.executable, rows[16:]), oracle(tools.executable, []),
                                  oracle(tools.executable, rows[16:18], truncated=True)]
        evidence["solved"] = bool(evidence["native"]) and all(run["passed"] for run in evidence["native"])
        evidence["wall_ms"] = (time.monotonic_ns() - started) / 1e6
        return evidence


def controls(args, names):
    report = {}
    for task in names:
        _, _, _, wire, app = project.FORMATS[task]
        for lane in LANES:
            with tempfile.TemporaryDirectory(prefix="segel-agent-control-") as directory, ExitStack() as stack:
                rows = project.cases(task, args.seed)
                tools = Tools(args, lane, Path(directory), rows[:16], stack)
                log = {}
                if tools.application:
                    syntax = "rust-body" if lane == "rust-tools" else "segel-statements"
                    complete = project.source(syntax, {"wire": wire, "app": app})
                    complete["root"] = RUST_ROOT if lane == "rust-tools" else SEGEL_ROOT
                    assert tools.call("edit", {"revision": 1, **complete}, log)["accepted"]
                    assert tools.call("test", {"revision": 2}, log)["passed"]
                    assert tools.call("build", {"revision": 2}, log)["built"]
                    result = [oracle(tools.executable, rows[16:]), oracle(tools.executable, []),
                              oracle(tools.executable, rows[:2], truncated=True)]
                    assert all(row["passed"] for row in result), result
                    report[f"{task}/{lane}"] = {"tools": log, "native": result}
                    continue
                assert tools.call("edit", {"revision": 1, "wire": wire, "app": "return 0;"}, log)["accepted"]
                assert not tools.call("test", {"revision": 2}, log)["passed"]
                assert tools.call("edit", {"revision": 2, "wire": wire, "app": app}, log)["accepted"]
                assert tools.call("test", {"revision": 3}, log)["passed"]
                assert tools.call("build", {"revision": 3}, log)["built"]
                result = [oracle(tools.executable, rows[16:]), oracle(tools.executable, rows[:2], truncated=True)]
                assert all(row["passed"] for row in result), result
                report[f"{task}/{lane}"] = {"tools": log, "native": result}
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("opencode", "segel"):
        parser.add_argument(f"--{name}", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--model", choices=provider.MODELS, default=provider.MODEL)
    parser.add_argument("--scenario", choices=("maintenance", "application"), default="maintenance")
    parser.add_argument("--tasks", nargs="+", choices=tuple(project.FORMATS))
    parser.add_argument("--seed", type=int, default=48157)
    parser.add_argument("--repeats", type=int, default=4)
    parser.add_argument("--timeout", type=int, default=160)
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--controls-only", action="store_true")
    args = parser.parse_args()
    args.tasks = args.tasks or (("seven_bit_groups",) if args.scenario == "application" else tuple(project.FORMATS))
    if args.repeats < 1 or args.timeout < 1 or len(set(args.tasks)) != len(args.tasks):
        parser.error("provide positive repeat and timeout limits and unique tasks")
    args.rust = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()).resolve().parent.parent
    metadata = {name: getattr(args, name) for name in ("model", "scenario", "seed", "repeats", "timeout")}
    metadata.update(tasks=list(args.tasks), lanes=list(LANES), platform=platform.platform(),
                    opencode=subprocess.check_output([args.opencode, "--version"], text=True).strip(),
                    rustc=subprocess.check_output([args.rust / "bin/rustc", "--version"], text=True).strip(),
                    compiler_sha256=hashlib.sha256(args.segel.read_bytes()).hexdigest(),
                    harness_sha256={file.name: hashlib.sha256(file.read_bytes()).hexdigest()
                                    for file in map(Path, (__file__, project.__file__, provider.__file__))})
    with args.out.with_suffix(args.out.suffix + ".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.resume:
            report = json.loads(args.out.read_text())
            if report["metadata"] != metadata:
                parser.error("resume requires the original harness, configuration and compiler")
        else:
            if args.out.exists():
                parser.error("choose a new output or use --resume")
            started = time.monotonic_ns()
            report = {"metadata": metadata, "category": "autonomous", "controls": controls(args, args.tasks),
                      "setup_ms": (time.monotonic_ns() - started) / 1e6, "results": []}
            matched.save_report(args.out, report)
        if args.controls_only or report.get("resume_after_unix", 0) > time.time():
            return
        report.pop("stopped", None)
        report.pop("resume_after_unix", None)
        done = {(item["task"], item["repetition"], item["lane"]) for item in report["results"]}
        rng = random.Random(args.seed)
        timeouts = 0
        for repetition in range(args.repeats):
            for task in args.tasks:
                lanes = list(LANES)
                rng.shuffle(lanes)
                rows = project.cases(task, args.seed + repetition)
                for lane in lanes:
                    if (task, repetition, lane) in done:
                        continue
                    started = time.monotonic_ns()
                    try:
                        result = trial(args, lane, task, rows)
                    except KeyboardInterrupt:
                        report.setdefault("interruptions", []).append({"task": task, "lane": lane,
                            "repetition": repetition, "wall_ms": (time.monotonic_ns() - started) / 1e6})
                        report["stopped"] = "interrupted"
                        matched.save_report(args.out, report)
                        return
                    report["results"].append({"task": task, "repetition": repetition, "lane": lane,
                                              "cases": rows, **result})
                    failure = result["generation"].get("failure")
                    timeouts = timeouts + 1 if failure == "timeout" else 0
                    if failure and (failure != "timeout" or timeouts == 2):
                        report["stopped"] = failure
                        if failure == "rate_limit":
                            wait = result["generation"]["provider_error"].get("retryAfterMs")
                            delay = max(1, wait / 1000) if isinstance(wait, (int, float)) else 300
                            report["resume_after_unix"] = int(time.time() + delay + 1)
                    matched.save_report(args.out, report)
                    print(f"{task}/{repetition}/{lane}: {result['solved']} ({failure or 'completed'})", flush=True)
                    if "stopped" in report:
                        return


if __name__ == "__main__":
    main()
