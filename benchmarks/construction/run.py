"""Compare semantic authoring and six source lanes against shared native oracles."""

import argparse
import hashlib
import ipaddress
import json
from pathlib import Path
import platform
import random
import re
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit

from representation import GUIDE, binary, branch, call, integer, node, parse, returns, signed

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "generation"))
import pilot  # noqa: E402

TASKS = {
    "frame": pilot.TASK.split("\n", 1)[1].split("No main", 1)[0].strip(),
    "saturate": (
        "Return the sum of word and length capped at 1000. Both arguments are "
        "arbitrary u32 values. Handle all inputs without overflow, wrapping, "
        "lossy casts, I/O or allocation."
    ),
}

FRAME = """(if (!= length 4) (return 65536)
  (let tag u32 (extract word 0 8)
    (if (!= tag 167) (return 65537)
      (let low u32 (extract word 8 8)
        (let high u32 (extract word 16 8)
          (if (!= (extract word 24 8) (^ (^ tag low) high))
            (return 65538)
            (return (extract word 8 16))))))))"""
SATURATE = """(if (> length 1000) (return 1000)
  (if (> word (- 1000 length)) (return 1000) (return (+ word length))))"""


def cases(task):
    if task == "frame":
        return pilot.corpus()
    rng = random.Random(6395)
    values = (0, 1, 499, 500, 999, 1000, 1001, 2**32 - 1)
    pairs = [(a, b) for a in values for b in values]
    pairs += [(rng.randrange(1500), rng.randrange(1500)) for _ in range(96)]
    return [(a, b, min(a + b, 1000)) for a, b in pairs]


def interface(id, params=(), result="i32"):
    return {"id": id, "parameters": [{"name": p, "ty": t} for p, t in params], "result": result}


DECODE = interface("decode", [("word", "u32"), ("length", "u32")], "u32")


def function(interface, body):
    return {"interface": interface, "body": body}


def test_functions(corpus, target="decode"):
    helpers = []
    main = returns(integer(0))
    for offset in range(0, len(corpus), 12):
        id = f"check_{offset}"
        tests = returns(integer(0))
        for index, (a, b, expected) in reversed(list(enumerate(corpus[offset:offset + 12], offset + 1))):
            tests = branch(binary("ne", call(target, signed(a), signed(b)), signed(expected)),
                           returns(integer(index)), tests)
        helpers.append(function(interface(id), tests))
        local = f"result_{offset}"
        # The return codes fit in the native process status byte.
        main = node("let", binding={"name": local, "ty": "i32"}, value=call(id), next=branch(
            binary("ne", node("value", name=local), integer(0)), returns(node("value", name=local)), main))
    return [*helpers, function(interface("main"), main)]


def wired(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=True)


class Session:
    def __init__(self, argv, *, revision_key="revision", record=True):
        self.process = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.revision = 0
        self.revision_key = revision_key
        self.log = []
        self.record = record

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.stdin.close()
        self.process.stdout.close()
        try:
            self.process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()

    def send(self, op, **fields):
        request = dict(protocol=1, op=op, **fields)
        if self.revision_key == "revision" or op != "open":
            request[self.revision_key] = self.revision
        encoded = wired(request) + "\n"
        start = time.monotonic_ns()
        self.process.stdin.write(encoded)
        self.process.stdin.flush()
        wire = self.process.stdout.readline()
        if not wire:
            raise RuntimeError("construction protocol exited without replying")
        reply = json.loads(wire)
        if self.record:
            self.log.append(dict(request=request, reply=reply, request_bytes=len(encoded),
                                 reply_bytes=len(wire), wall_ns=time.monotonic_ns() - start))
        self.revision = reply[self.revision_key]
        return reply


def sandboxed_compiler(args):
    return pilot.sandbox() + ["--ro-bind", str(args.segel), "/segel", "--", "/segel", "construct"]


def build_graph(args, snapshot):
    with tempfile.TemporaryDirectory(prefix="segel-construction-") as loc:
        work = Path(loc)
        (work / "snapshot.json").write_text(wired(snapshot))
        argv = pilot.sandbox() + ["--bind", loc, "/work", "--chdir", "/work",
                                 "--ro-bind", str(args.segel), "/segel", "--"]
        command = ["/segel", "build-graph", "snapshot.json", "-o", "program"]
        build = pilot.invoke(argv + command, timeout=args.build_timeout, cpu_seconds=args.build_cpu)
        result = {"command": command, "build": build}
        executable = work / "program"
        if build["status"] == 0 and executable.is_file() and not executable.is_symlink():
            result["executable_bytes"] = executable.stat().st_size
            result["validate"] = pilot.invoke(pilot.sandbox() + [
                "--ro-bind", str(executable), "/candidate", "--", "/candidate"], timeout=5)
        return result


def source_runner(lane, candidate, corpus):
    harness = pilot.runner(lane, "__CANDIDATE__", corpus)
    indexes = iter(range(1, len(corpus) + 1))
    harness = re.sub(r"(return |exit\()1\b", lambda m: m[1] + str(next(indexes)), harness)
    return harness.replace("__CANDIDATE__", candidate, 1)


def source_control(lane, task):
    if task == "frame":
        return pilot.control(lane)
    return pilot.SIGNATURES[lane] + """ {
    if (length > 1000) { return 1000; }
    if (word > 1000 - length) { return 1000; }
    return word + length;
}
"""


def graph_attempt(args, client, candidate, corpus):
    try:
        body = parse(candidate)
    except ValueError as error:
        return {"feedback": f"Invalid prefix body: {error}"}
    applied = client.send("apply", edits=[node("replace_body", function="decode", body=body)])
    if applied["status"] != "ok":
        return {"feedback": wired(applied["error"])}
    closed = client.send("snapshot")["result"]
    return build_graph(args, {**closed, "functions": [*closed["functions"], *test_functions(corpus)]})


def initial_prompt(lane, task, client):
    if lane == "graph":
        declared = client.send("apply", edits=[node("declare", interface=DECODE)])
        assert declared["status"] == "ok", declared
        context = client.send("context", function="decode", hole="body")["result"]
        # The host selects the payload fields used by this model-facing projection.
        scope = {key: context[key] for key in ("hole", "effects", "heap_allocation", "intent_operations")}
        return TASKS[task] + "\n" + GUIDE + "\nCompiler context: " + wired(scope)
    return (f"Write only one function with this exact signature: {pilot.SIGNATURES[lane]}\n"
            + TASKS[task] + "\nNo main, imports, comments, or Markdown.\n" + pilot.NOTES.get(lane, ""))


def feedback(result, corpus):
    if "feedback" in result:
        return result["feedback"]
    if result["build"]["status"] != 0:
        return result["build"]["output"] or "Build failed without a diagnostic."
    validation = result.get("validate", {})
    case = validation.get("status", -1)
    if 0 < case <= len(corpus) and not validation["output"]:
        return f"First failing input (word, length, required result): {corpus[case - 1]}."
    return "The executable failed or timed out during validation. " + validation.get("output", "")


def extracted(raw):
    fences = re.findall(r"(?:^|\n)```[^\n]*\n(.*?)\n```(?:\n|$)", raw, flags=re.DOTALL)
    return (fences[0] if len(fences) == 1 else raw).strip()


def try_lane(args, task, lane, client=None):
    corpus = cases(task)
    started = time.monotonic_ns()
    base = prompt = initial_prompt(lane, task, client)
    attempts = []
    for attempt in range(1, 3):
        request = {"model": args.model, "prompt": prompt, "options": options(args),
                   "stream": False, "keep_alive": "10m"}
        start = time.monotonic_ns()
        try:
            response = pilot.api(args.url, "/api/generate", request)
        except (OSError, ValueError) as error:
            attempts.append({"attempt": attempt, "request": request, "request_wall_ns": time.monotonic_ns() - start,
                             "feedback": str(error), "success": False})
            break
        wall = time.monotonic_ns() - start
        candidate = extracted(response["response"])
        result = (graph_attempt(args, client, candidate, corpus) if lane == "graph"
                  else source_attempt(args, lane, candidate, corpus))
        success = pilot.passed(result)
        attempts.append({"attempt": attempt, "request": request, "request_wall_ns": wall,
                         "response": {k: v for k, v in response.items() if k != "context"},
                         "candidate": candidate, "success": success, **result})
        if success:
            break
        prompt = base + "\nPrevious candidate:\n" + candidate + "\nRepair using this feedback:\n" + feedback(result, corpus)
    return {"attempts": attempts, "success": attempts[-1]["success"], "elapsed_ns": time.monotonic_ns() - started,
            "compiler_exchange": client.log if client else []}


def options(args):
    return {**pilot.OPTIONS, "num_predict": args.max_output, "seed": args.seed}


def source_attempt(args, lane, candidate, corpus):
    return pilot.build_and_test(args, lane, source_runner(lane, candidate, corpus),
                                timeout=args.build_timeout, cpu_seconds=args.build_cpu)


def cpu_name():
    for line in Path("/proc/cpuinfo").read_text().splitlines():
        if line.startswith("model name"):
            return line.split(":", 1)[1].strip()
    return platform.processor()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for tool in ("segel", "rust", "goose", "zig"):
        parser.add_argument(f"--{tool}", type=lambda p: Path(p).resolve(), required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--url", default="http://127.0.0.1:11439")
    parser.add_argument("--model", default="qwen2.5-coder:1.5b")
    parser.add_argument("--seed", type=int, default=84273)
    parser.add_argument("--max-output", type=int, default=384)
    parser.add_argument("--build-timeout", type=int, default=30)
    parser.add_argument("--build-cpu", type=int, default=20)
    parser.add_argument("--controls-only", action="store_true")
    parser.add_argument("--fragment-pair", action="store_true")
    parser.add_argument("--fragment-format", choices=("plain", "json", "json-uint"), default="plain")
    parser.add_argument("--fragment-ir", action="store_true",
                        help="validate development cases in shared IR before a held-out native build")
    parser.add_argument("--fragment-context", choices=("sketch", "scoped"), default="sketch")
    parser.add_argument("--tasks", choices=TASKS, nargs="+", default=list(TASKS))
    parser.add_argument("--lanes", choices=[*pilot.SIGNATURES, "graph"], nargs="+",
                        default=[*pilot.SIGNATURES, "graph"])
    args = parser.parse_args()
    if (args.fragment_ir or args.fragment_context != "sketch") and not args.fragment_pair:
        parser.error("fragment validation and context options require --fragment-pair")
    if args.fragment_format == "json-uint" and args.fragment_context != "scoped":
        parser.error("the integer expression grammar requires scoped bindings")
    url = urlsplit(args.url)
    if url.scheme != "http" or not url.hostname or not ipaddress.ip_address(url.hostname).is_loopback:
        parser.error("Ollama URL must use an HTTP loopback address")
    tooling = [
        ("segel_sha256", None), ("rust", [args.rust / "bin/rustc", "--version"]),
        ("goose", [args.goose / "goose", "--version"]), ("zig", [args.zig / "zig", "version"]),
        ("c", ["gcc", "-dumpfullversion"]), ("cpp", ["g++", "-dumpfullversion"]),
        ("sandbox", ["bwrap", "--version"]),
    ]
    lanes = ("source-fragment", "graph-fragment") if args.fragment_pair else args.lanes
    order = [(task, lane) for task in args.tasks for lane in lanes]
    random.Random(args.seed).shuffle(order)
    report = {"system": platform.platform(), "cpu": cpu_name(), "options": options(args), "order": order,
              "build_limits": {"wall_seconds": args.build_timeout, "cpu_seconds": args.build_cpu},
              "case_counts": {task: len(cases(task)) for task in args.tasks}, "controls": {}, "results": {},
              "toolchains": {name: subprocess.check_output(cmd, text=True).strip() if cmd
                             else hashlib.sha256(args.segel.read_bytes()).hexdigest() for name, cmd in tooling}}
    if args.fragment_pair:
        from fragments import run
        run(args, report, order)
        return
    for task, lane in order:
        print("control", task, lane, flush=True)
        corpus = cases(task)
        if lane == "graph":
            snapshot = {"format": 1, "functions": [
                function(DECODE, parse(FRAME if task == "frame" else SATURATE)), *test_functions(corpus)]}
            result = build_graph(args, snapshot)
        else:
            result = source_attempt(args, lane, source_control(lane, task), corpus)
        report["controls"][f"{task}/{lane}"] = result
        pilot.write_json(args.output, report)
        if not pilot.passed(result):
            raise SystemExit(f"control failed: {task}/{lane}: {result}")
    if args.controls_only:
        return
    report["model"] = next(item for item in pilot.api(args.url, "/api/tags")["models"] if item["name"] == args.model)
    report["server"] = pilot.api(args.url, "/api/version")
    warmup = pilot.api(args.url, "/api/generate", {"model": args.model, "prompt": "Example.",
                        "options": {**options(args), "num_predict": 1}, "stream": False, "keep_alive": "10m"})
    report["warmup"] = {k: v for k, v in warmup.items() if k != "context"}
    for task, lane in order:
        print("generate", task, lane, flush=True)
        if lane == "graph":
            with Session(sandboxed_compiler(args)) as client:
                result = try_lane(args, task, lane, client)
        else:
            result = try_lane(args, task, lane)
        report["results"][f"{task}/{lane}"] = result
        pilot.write_json(args.output, report)


if __name__ == "__main__":
    main()
