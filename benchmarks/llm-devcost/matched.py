"""Compare model development workflows against independent matched tests."""

import argparse
import fcntl
import hashlib
import importlib.util
import json
from pathlib import Path
import platform
import random
import shutil
import subprocess
import tempfile
import time
from urllib.parse import urlparse

from run import SEGEL_SYNTAX_REF, extract_code, ollama_generate
import vm_maintenance
import opencode_provider
import packed_records

PILOT = importlib.util.spec_from_file_location(
    "generation_pilot", Path(__file__).resolve().parents[1] / "generation/pilot.py"
)
pilot = importlib.util.module_from_spec(PILOT)
PILOT.loader.exec_module(pilot)

HEADER = "fn solve(x: i32, y: i32) -> i32 "
WORKFLOWS = ("segel-source", "segel-session", "rust", "c", "cpp", "zig", "goose")
HISTORICAL = "segel-historical"
SOURCE_FIRST = "segel-source-first"
PILOT_WORKFLOWS = ("segel-examples", "segel-envelope", "segel-schema")
LLAMA_WORKFLOWS = ("segel-llama", "segel-grammar")
ABLATION_WORKFLOWS = ("segel-terse", "rust-body", "segel-statements")


def target_lane(workflow):
    if workflow.startswith("segel"):
        return "segel"
    return "rust" if workflow == "rust-body" else workflow
BODY_SCHEMA = {
    "type": "object",
    "properties": {"body": {"type": "string"}},
    "required": ["body"],
    "additionalProperties": False,
}
EXAMPLE_BODY = """{
    var n = x;
    for (i in 0..y) { n += 2; }
    if (n > 100) { return 100; }
    return n;
}"""


def corpus(seed):
    tasks = [
        ("clamped_sum", "Return the sum of x and y clamped to [-25, 25]. Both inputs are in [-500, 500].",
         lambda x, y: max(-25, min(25, x + y)), (-500, 500), (-500, 500), [(-25, 0), (25, 0), (0, 0)]),
        ("normalized_remainder", "Return the unique remainder r in [0, y) with x - r divisible by y. x is in [-500, 500], y is in [1, 29].",
         lambda x, y: x % y, (-500, 500), (1, 29), [(-29, 29), (-1, 7), (0, 1)]),
        ("decimal_digit", "Return the y-th decimal digit of x, counting the units digit as zero. Missing digits are zero. x is in [0, 1000000], y in [0, 6].",
         lambda x, y: (x // (10**y)) % 10, (0, 1000000), (0, 6), [(1000000, 6), (123, 4), (9, 0)]),
        ("integer_intersection", "Return the number of integers shared by the closed intervals [x, x+12] and [y, y+4]. x and y are in [-500, 500].",
         lambda x, y: max(0, min(x + 12, y + 4) - max(x, y) + 1), (-500, 500), (-500, 500), [(0, 12), (0, 13), (0, -4), (0, 0)]),
        ("centered_distance", "Return the distance from x to the nearest multiple of y. x is in [0, 10000], y is in [1, 100].",
         lambda x, y: min(x % y, y - x % y), (0, 10000), (1, 100), [(5, 3), (14, 7), (16, 32)]),
    ]
    rng = random.Random(seed)
    for name, spec, oracle, xs, ys, edges in tasks:
        pairs = [*edges, *((rng.randint(*xs), rng.randint(*ys)) for _ in range(48))]
        yield name, spec, [(x, y, oracle(x, y)) for x, y in pairs]


def prompt_for(workflow, spec, prior, context="full"):
    if workflow in (HISTORICAL, SOURCE_FIRST):
        workflow = "segel-source"
    if workflow in ABLATION_WORKFLOWS:
        output = (f"Return only the block body for `{HEADER.strip()}`, including its outer braces. "
                  "Omit the header and Markdown.")
        if workflow == "segel-statements":
            output = (f"Return only the statements inside `{HEADER.strip()}`. "
                      "The tool adds the outer braces. Omit the header and Markdown.")
            reference = ("Segel requires an explicit `return n;`. Use `let` for immutable "
                         "bindings and `var` for mutable bindings. Use parentheses around `if` "
                         "conditions and semicolons after bindings and assignments. "
                         "Use arithmetic and loops for integer calculations. Integers have no methods. "
                         "Example syntax: `var n = x; if (n < y) { n += 1; } return n;`.")
        elif workflow == "segel-terse":
            reference = "Segel block syntax: `var n = x; if (n < y) { n += 1; } return n;`."
        else:
            reference = "Rust block syntax: `let mut n = x; if n < y { n += 1; } n`."
    elif workflow in PILOT_WORKFLOWS + LLAMA_WORKFLOWS:
        reference = (
            "Only x and y are provided. Use integer arithmetic and comparisons, "
            "local bindings, and the control forms in the example. Use == and !=. "
            "Use var for mutable locals and let for immutable locals. There are no "
            "integer methods or library functions in scope. End each assignment, "
            "binding and return with a semicolon.\n"
            "Example for a different task (increase x by 2, y times, with a ceiling of 100):\n"
            + EXAMPLE_BODY
        )
        output = "Return the Segel block for `fn solve(x: i32, y: i32) -> i32`."
        if workflow in ("segel-examples", *LLAMA_WORKFLOWS):
            output += " Output only the block, including braces."
        else:
            output += ' Output only a JSON object {"body":"{ ... }"} with the block as the string.'
    elif workflow.startswith("segel"):
        if context == "focused":
            example = """{
    if (x < y) { return x; }
    return y;
}"""
            if workflow == "segel-source":
                example = HEADER.replace("solve", "smaller") + example
            reference = (
                "Segel uses explicit return statements with semicolons, and parentheses around "
                "conditions. Use let for immutable locals and var for mutable locals. Operators "
                "+, -, *, /, %, < and > use their ordinary signed-integer meaning. "
                "Follow this exact shape for the answer (this is an unrelated example):\n"
                + example
            )
            if workflow == "segel-session":
                output = "Return a Segel block beginning with { and ending with }. Omit the function header and Markdown."
            else:
                output = f"Return only a Segel function beginning with `{HEADER}{{` and ending with `}}`. Use a block body, omit main and Markdown."
        else:
            reference = SEGEL_SYNTAX_REF
            output = ("Return only the body for `fn solve(x: i32, y: i32) -> i32`, including braces or an equals expression and trailing semicolon."
                      if workflow == "segel-session"
                      else f"Return only the complete function `{HEADER.strip()}` and any helpers. Omit main.")
    elif workflow == "rust":
        reference = "Stable Rust, edition 2024. Signed integers use i32. Overflow checks are enabled."
        output = "Return only Rust code defining `fn solve(x: i32, y: i32) -> i32`. Omit main."
    elif workflow == "zig":
        reference = "Zig ReleaseSafe mode. Integer expressions use i32."
        output = "Return only Zig code defining `fn solve(x: i32, y: i32) i32`. Omit main."
    elif workflow == "goose":
        reference = "Goose uses braces, semicolons, let bindings and -> return types."
        output = "Return only Goose code defining `fn solve(x: i32, y: i32) -> i32`. Omit main."
    else:
        reference = "Two signed 32-bit integers. Undefined behaviour checks are enabled."
        output = "Return only code defining `int32_t solve(int32_t x, int32_t y)`. The harness supplies <stdint.h> and main."
    prompt = f"{output}\n\nTask\n{spec}\n\nReference\n{reference}\n"
    if prior is not None:
        prompt += f"\nPrevious code\n{prior['output']}\n\nValidation failure\n{prior['diagnostic']}\nRepair the previous code.\n"
    return prompt


def transport_body(workflow, source):
    if workflow == "segel-statements" and not source.startswith(("{", "=")):
        return "{\n" + source + "\n}"
    return source


def generated_body(workflow, response):
    if workflow not in ("segel-envelope", "segel-schema"):
        return extract_code(response).strip()
    try:
        envelope = json.loads(response)
    except (ValueError, RecursionError) as error:
        raise ValueError("Return a valid JSON object containing a body string.") from error
    if isinstance(envelope, dict) and envelope.keys() == {"body"} and isinstance(envelope["body"], str):
        return envelope["body"].strip()
    raise ValueError('Return exactly {"body":"{ ... }"} without other keys.')


def generate(args, workflow, prompt, seed):
    if workflow not in LLAMA_WORKFLOWS:
        return ollama_generate(args.base_url, args.model, prompt, {
            "temperature": args.temperature, "seed": seed, "num_predict": args.max_output,
            "num_thread": args.threads, "num_gpu": 0,
        }, args.timeout, response_format=BODY_SCHEMA if workflow == "segel-schema" else None)
    start = time.perf_counter_ns()
    try:
        messages = [{"role": "user", "content": prompt}]
        formatted = pilot.api(args.llama_url, "/apply-template", {"messages": messages},
                              timeout=args.timeout)["prompt"]
        payload = {"prompt": formatted, "temperature": args.temperature, "seed": seed,
                   "n_predict": args.max_output, "cache_prompt": False, "stream": False}
        if workflow == "segel-grammar":
            payload["grammar"] = args.grammar
        response = pilot.api(args.llama_url, "/completion", payload, timeout=args.timeout)
    except (OSError, ValueError, KeyError) as error:
        return {"ok": False, "error": str(error), "wall_ms": (time.perf_counter_ns() - start) / 1e6}
    return {"ok": True, "text": response["content"], "wall_ms": (time.perf_counter_ns() - start) / 1e6,
            "formatted_prompt": formatted, "timings": response.get("timings"),
            "observed": {"prompt_eval_count": response["tokens_evaluated"],
                         "eval_count": response["tokens_predicted"]},
            "stop_type": response.get("stop_type"), "truncated": response.get("truncated")}


def request(session, payload):
    wire = json.dumps({"protocol": 1, **payload}, separators=(",", ":")) + "\n"
    start = time.perf_counter_ns()
    session.stdin.write(wire)
    session.stdin.flush()
    reply = session.stdout.readline()
    return {"wall_ms": (time.perf_counter_ns() - start)/1e6,
            "input_bytes": len(wire.encode()), "output_bytes": len(reply.encode()),
            "reply": json.loads(reply)}


def save_report(path, report):
    pending = path.with_suffix(path.suffix + ".tmp")
    pilot.write_json(pending, report)
    pending.replace(path)


def scalar_driver(lane, source, cases):
    header, check, end = {
        "segel": ("pub fn main() -> i32 {", "if ({call} != {want}) return {index};", "return 0; }"),
        "rust": ("fn main() {", "if {call} != {want} {{ std::process::exit({index}); }}", "}"),
        "goose": ("fn main() {", "if {call} != {want} {{ exit({index}); }}", "}"),
        "zig": ("pub fn main() u8 {", "if ({call} != {want}) return {index};", "return 0; }"),
        "c": ("int main(void) {", "if ({call} != {want}) return {index};", "return 0; }"),
        "cpp": ("int main() {", "if ({call} != {want}) return {index};", "return 0; }"),
    }[lane]
    include = "#include <stdint.h>\n" if lane in ("c", "cpp") else ""
    checks = [
        check.format(call=f"solve({x}, {y})", want=want, index=index)
        for index, (x, y, want) in enumerate(cases, 1)
    ]
    return "\n".join([include + source, header, *checks, end, ""])


def native(args, workflow, source, cases):
    if workflow == HISTORICAL:
        args = argparse.Namespace(**{**vars(args), "segel": args.historical_segel})
    lane = target_lane(workflow)
    driver = (vm_maintenance.driver(lane, source, cases) if args.corpus == "vm"
              else scalar_driver(lane, source, cases))
    return pilot.build_and_test(args, lane, driver, timeout=30, cpu_seconds=20)


def trial(args, workflow, spec, cases, trial_seed):
    started = time.perf_counter_ns()
    records = []
    previous = None
    template = HEADER + "= 0;"
    current = template
    revision = 0
    development, held_out = cases[:16], cases[16:]
    session = None
    initial = None
    isolated = tempfile.TemporaryDirectory(prefix="segel-opencode-") if args.opencode else None
    if workflow in ("segel-session", "segel-terse", "segel-statements", SOURCE_FIRST,
                    *PILOT_WORKFLOWS, *LLAMA_WORKFLOWS):
        session = subprocess.Popen([args.segel, "session"], stdin=subprocess.PIPE,
                                   stdout=subprocess.PIPE, text=True)
        initial = request(session, {"op": "open", "source": template})
        revision = initial["reply"]["version"]
    try:
        provider = (opencode_provider.Session(args.opencode, Path(isolated.name), model=args.model)
                    if isolated else None)
        for attempt in range(1, args.attempts + 1):
            prompt = prompt_for(workflow, spec, previous, args.context)
            if provider is None:
                result = generate(args, workflow, prompt, trial_seed)
            else:
                if not args.opencode_history:
                    provider.session_id = None
                if provider.session_id and previous:
                    prompt = f"Repair the previous answer. Validation failure:\n{previous['diagnostic']}"
                result = provider.generate(prompt, args.timeout, args.provider_retries)
            record = {"attempt": attempt, "prompt": prompt, "generation": result}
            records.append(record)
            if not result["ok"]:
                record["diagnostic"] = result["error"]
                if provider:
                    break
                continue
            try:
                output = generated_body(workflow, result["text"])
            except ValueError as error:
                record.update(output=result["text"], diagnostic=str(error), rejected_at="envelope")
                previous = record
                continue
            record["output"] = output
            source = HEADER + output if workflow == "rust-body" else output
            if session is not None:
                output = transport_body(workflow, output)
                source = HEADER + output
                if args.named_body or workflow == SOURCE_FIRST:
                    edit = request(session, {"op": "replace_body", "version": revision,
                                             "function": "solve", "body": output})
                else:
                    edit = request(session, {"op": "edit", "version": revision, "edits": [{
                        "start": len(HEADER), "end": len(current.encode()),
                        "expected": current[len(HEADER):], "replacement": output,
                    }]})
                record["edit"] = edit
                reply = edit["reply"]
                if reply["status"] != "ok" or not reply["valid"]:
                    record["diagnostic"] = str(reply.get("candidate_diagnostic", reply))
                    previous = record
                    continue
                revision = reply["version"]
                current = source
                feedback_options = {"first_failure": True} if args.compact_feedback else {}
                tests = request(session, {"op": "test_ir", "version": revision, **feedback_options,
                    "function": "solve", "cases": [{
                        "args": [x, y],
                        "expect": {"status": "return", "value": {"type": "i32", "value": want}},
                    } for x, y, want in development]})
                record["interpreted"] = tests
                if not tests["reply"].get("passed"):
                    outcomes = tests["reply"].get("cases", [])
                    witness = tests["reply"].get("failure")
                    failure = ((witness["index"], witness["case"]) if witness else
                               next(((idx, outcome) for idx, outcome in enumerate(outcomes)
                                     if not outcome.get("matched")), None))
                    if failure:
                        idx, outcome = failure
                        x, y, want = development[idx]
                        record["diagnostic"] = f"solve({x}, {y}) should return {want}. Got {outcome['result']}."
                    else:
                        record["diagnostic"] = str(tests["reply"])
                    previous = record
                    continue
                if args.named_body or workflow == SOURCE_FIRST:
                    accepted = request(session, {"op": "context", "version": revision,
                                                 "names": ["solve"], "bodies": True})
                    record["accepted_source"] = accepted
                    function = accepted["reply"]["functions"][0]
                    source = function["header"] + " " + function["body"]
            if session is None:
                validated = native(args, workflow, source, development)
                record["development_native"] = validated
                stage = validated.get("validate", validated["build"])
            else:
                stage = {"status": 0}
            if stage["status"] == 0:
                final = native(args, workflow, source, held_out)
                record["held_out_native"] = final
                record["passed"] = pilot.passed(final)
                break
            diagnostic = stage["output"]
            if "validate" in validated and not diagnostic and 1 <= stage["status"] <= len(development):
                x, y, want = development[stage["status"] - 1]
                diagnostic = f"solve({x}, {y}) should return {want}."
            elif "SGL1" in diagnostic:
                diagnostic = "A development execution check trapped."
            record["diagnostic"] = diagnostic or f"exit status {stage['status']}"
            previous = record
    finally:
        if isolated:
            isolated.cleanup()
        if session is not None:
            session.stdin.close()
            session.stdout.close()
            session.wait(timeout=10)
    return {
        "wall_ms": (time.perf_counter_ns() - started) / 1e6,
        "solved": bool(records and records[-1].get("passed")),
        "attempts": records, "session_open": initial,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", type=lambda p: Path(p).resolve(strict=True), required=True)
    parser.add_argument("--model", help="model on the selected local inference server")
    parser.add_argument("--opencode", type=lambda p: Path(p).resolve(strict=True),
                        help="use the installed OpenCode V2 binary")
    parser.add_argument("--opencode-model", choices=opencode_provider.MODELS, default=opencode_provider.MODEL)
    parser.add_argument("--opencode-history", action="store_true",
                        help="continue the same OpenCode session on repair")
    parser.add_argument("--provider-retries", type=int, choices=range(3), default=0)
    parser.add_argument("--base-url", default="http://127.0.0.1:11434")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--workflow", nargs="+",
                        choices=WORKFLOWS + PILOT_WORKFLOWS + LLAMA_WORKFLOWS + ABLATION_WORKFLOWS
                        + (HISTORICAL, SOURCE_FIRST),
                        default=WORKFLOWS[:5])
    parser.add_argument("--llama-url")
    parser.add_argument("--context", choices=("full", "focused"), default="full")
    parser.add_argument("--corpus", choices=("scalar", "vm", "records"), default="scalar")
    parser.add_argument("--vm-example", action="store_true",
                        help="give a disjoint input/output example of the guest instruction")
    parser.add_argument("--tasks", type=int, default=5)
    parser.add_argument("--task-names", nargs="+", help="run these named tasks from the selected corpus")
    parser.add_argument("--trials", type=int, default=2)
    parser.add_argument("--attempts", type=int, default=3)
    parser.add_argument("--seed", type=int, default=1729)
    parser.add_argument("--temperature", type=float, default=0.15)
    parser.add_argument("--timeout", type=int, default=120)
    parser.add_argument("--transport-timeout-budget", type=int, default=1,
                        help="stop after this many hosted request timeouts across independent trials")
    parser.add_argument("--max-output", type=int, default=384)
    parser.add_argument("--named-body", action="store_true",
                        help="send revisioned whole-body edits by function name")
    parser.add_argument("--compact-feedback", action="store_true",
                        help="stop interpreted development tests at the first mismatch")
    parser.add_argument("--threads", type=int, default=8)
    parser.add_argument("--compiler-revision")
    parser.add_argument("--historical-segel", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--historical-revision")
    parser.add_argument("--controls-only", action="store_true")
    parser.add_argument("--resume", action="store_true", help="continue a matching checkpoint")
    args = parser.parse_args()
    if args.resume and args.controls_only:
        parser.error("resume requires model evaluation")
    if HISTORICAL in args.workflow and not args.historical_segel:
        parser.error("segel-historical requires --historical-segel")
    if SOURCE_FIRST in args.workflow and args.context != "focused":
        parser.error("segel-source-first uses the single-function focused prompt")
    for endpoint in (args.base_url, args.llama_url):
        if endpoint is not None:
            url = urlparse(endpoint)
            if url.scheme != "http" or url.hostname not in ("127.0.0.1", "::1", "localhost"):
                parser.error("use HTTP endpoints on local inference servers")
    if any(lane in LLAMA_WORKFLOWS for lane in args.workflow) and args.llama_url is None:
        parser.error("llama.cpp workflows require --llama-url")
    if args.opencode and any(lane in ("segel-schema", *LLAMA_WORKFLOWS) for lane in args.workflow):
        parser.error("OpenCode supports source and prompt-only envelope lanes")
    if args.opencode:
        if args.model is not None:
            parser.error("use --opencode-model to select the OpenCode model")
        args.model = args.opencode_model
    elif args.opencode_history or args.provider_retries or args.transport_timeout_budget != 1:
        parser.error("OpenCode options require --opencode")
    else:
        args.model = args.model or "qwen2.5-coder:3b"
    if args.corpus == "vm" and any(target_lane(lane) not in ("rust", "segel") for lane in args.workflow):
        parser.error("the VM comparison has Segel and Rust drivers")
    if args.vm_example and args.corpus != "vm":
        parser.error("--vm-example requires the VM corpus")
    args.grammar = Path(__file__).with_name("scalar-body.gbnf").read_text()
    if min(args.tasks, args.trials, args.attempts, args.timeout, args.threads,
           args.max_output, args.transport_timeout_budget) < 1:
        parser.error("task, trial, attempt, timeout, thread and output limits must be positive")
    if any(target_lane(lane) == "rust" for lane in args.workflow):
        rustc = Path(subprocess.check_output(["rustup", "which", "rustc"], text=True).strip())
        args.rust = rustc.resolve(strict=True).parent.parent
    else:
        args.rust = None
    for tool in ("goose", "zig"):
        executable = shutil.which(tool) if tool in args.workflow else None
        if tool in args.workflow and executable is None:
            parser.error(f"{tool} must be available on PATH")
        setattr(args, tool, Path(executable).resolve().parent if executable else None)
    toolchains = {name: [name, "--version"] for name in ("rustc", "gcc", "g++", "bwrap")}
    if args.opencode:
        toolchains["opencode"] = [args.opencode, "--version"]
    else:
        toolchains["ollama"] = ["ollama", "--version"]
    if args.goose:
        toolchains["goose"] = [args.goose / "goose", "--version"]
    if args.zig:
        toolchains["zig"] = [args.zig / "zig", "version"]
    metadata = {
        "model": args.model, "base_url": args.base_url, "platform": platform.platform(),
        "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
        "compiler_revision": args.compiler_revision,
        "seed": args.seed, "temperature": args.temperature, "attempt_limit": args.attempts,
        "workflows": args.workflow, "task_limit": args.tasks,
        "context": args.context,
        "trial_limit": args.trials, "timeout_seconds": args.timeout,
        "inference_threads": args.threads, "gpu_layers": 0,
        "max_output_tokens": args.max_output, "named_body": args.named_body,
        "compact_feedback": args.compact_feedback,
        "corpus": args.corpus, "vm_example": args.vm_example,
        "schema": BODY_SCHEMA if "segel-schema" in args.workflow else None,
        "cpu": next((line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines()
                     if line.startswith("model name")), None),
        "toolchains": {name: subprocess.check_output(command, text=True).splitlines()[0]
                       for name, command in toolchains.items()},
    }
    if HISTORICAL in args.workflow:
        metadata["historical_compiler"] = {
            "sha256": hashlib.sha256(args.historical_segel.read_bytes()).hexdigest(),
            "revision": args.historical_revision,
        }
    if args.task_names:
        metadata["task_names"] = args.task_names
    if args.opencode:
        for key in ("base_url", "temperature", "inference_threads", "gpu_layers", "max_output_tokens"):
            metadata.pop(key)
        metadata.update(provider="opencode", provider_config={**opencode_provider.CONFIG,
                        "model": args.model, "small_model": args.model},
                        opencode_history=args.opencode_history, provider_retries=args.provider_retries,
                        transport_timeout_budget=args.transport_timeout_budget,
                        experiment_date=time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()))
    control_sources = {
        "segel": HEADER + "= x + y;",
        "rust": "fn solve(x: i32, y: i32) -> i32 { x + y }",
        "c": "int32_t solve(int32_t x, int32_t y) { return x + y; }",
        "cpp": "int32_t solve(int32_t x, int32_t y) { return x + y; }",
        "goose": HEADER + "{ return x + y; }",
        "zig": "fn solve(x: i32, y: i32) i32 { return x + y; }",
    }
    controls = {}
    results = []
    report = {"metadata": metadata, "controls": controls, "results": results}
    if not args.controls_only and not args.opencode and any(lane not in LLAMA_WORKFLOWS for lane in args.workflow):
        models = pilot.api(args.base_url, "/api/tags")["models"]
        metadata["model_details"] = next(item for item in models if item["name"] == args.model)
        metadata["server"] = pilot.api(args.base_url, "/api/version")
    if args.llama_url and not args.controls_only:
        metadata["llama_models"] = pilot.api(args.llama_url, "/v1/models")
        metadata["llama_url"] = args.llama_url
        metadata["grammar"] = args.grammar if "segel-grammar" in args.workflow else None
    lock = args.out.with_suffix(args.out.suffix + ".lock").open("a")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        parser.error("another process owns this checkpoint")
    if args.resume:
        report = json.loads(args.out.read_text())
        if args.opencode:
            metadata["experiment_date"] = report["metadata"].get("experiment_date")
        if report["metadata"] != metadata:
            parser.error("resume requires the same compiler, model, and trial configuration")
        results = report["results"]
        if any(row["attempts"][0]["prompt"] != prompt_for(
                row["workflow"], row["spec"], None, args.context) for row in results):
            parser.error("resume requires the same first-round prompts")
        report.pop("stopped", None)
    elif args.out.exists():
        parser.error("choose a new output path or use --resume")
    if not args.resume and any(lane in PILOT_WORKFLOWS + LLAMA_WORKFLOWS for lane in args.workflow):
        example = scalar_driver("segel", HEADER + EXAMPLE_BODY, [(2, 3, 8), (99, 2, 100), (3, 0, 3)])
        report["example_control"] = pilot.build_and_test(args, "segel", example, timeout=30, cpu_seconds=20)
        save_report(args.out, report)
        if not pilot.passed(report["example_control"]):
            raise SystemExit(f"example control failed: {report['example_control']}")
    for workflow in [] if args.resume else args.workflow:
        lane = target_lane(workflow)
        source = control_sources[lane]
        control_cases = [(-3, 10, 7), (4, -10, -6)]
        if args.corpus == "vm":
            source = (HEADER + "= (x & 255) | ((y & 255) << 8);" if lane == "segel"
                      else HEADER + "{ (x & 255) | ((y & 255) << 8) }")
            _, _, control_cases = next(vm_maintenance.corpus(args.seed))
        controls[workflow] = native(args, workflow, source, control_cases)
        save_report(args.out, report)
        if not pilot.passed(controls[workflow]):
            raise SystemExit(f"control failed: {workflow}: {controls[workflow]}")
    if args.controls_only:
        return
    order = random.Random(args.seed)
    done = {(row["task"], row["workflow"], row["repetition"]) for row in results}
    transport_timeouts = 0
    task_sets = {"scalar": corpus, "vm": vm_maintenance.corpus, "records": packed_records.corpus}
    tasks = list(task_sets[args.corpus](args.seed))
    if args.task_names:
        if set(args.task_names) - {name for name, _, _ in tasks}:
            parser.error("unknown task for the selected corpus")
        tasks = [task for task in tasks if task[0] in args.task_names]
    else:
        tasks = tasks[:args.tasks]
    for name, spec, cases in tasks:
        if args.vm_example:
            x, y, value = vm_maintenance.DEMONSTRATION
            assert all((a, b) != (x, y) for a, b, _ in cases)
            spec += f" Example: x = {x:#06x}, y = {y:#06x}, expected result = {value:#06x}."
        for repetition in range(args.trials):
            workflows = list(args.workflow)
            order.shuffle(workflows)
            for workflow in workflows:
                if (name, workflow, repetition) in done:
                    continue
                measured = trial(args, workflow, spec, cases, args.seed + repetition)
                results.append({"task": name, "spec": spec, "cases": cases, "workflow": workflow,
                                "repetition": repetition, **measured})
                print(f"{name}/{workflow}/{repetition}: {measured['solved']} in {len(measured['attempts'])} attempts", flush=True)
                save_report(args.out, report)
                if args.opencode and not measured["attempts"][-1]["generation"]["ok"]:
                    failure = measured["attempts"][-1]["generation"]["failure"]
                    if failure == "timeout":
                        transport_timeouts += 1
                        if transport_timeouts < args.transport_timeout_budget:
                            continue
                    report["stopped"] = failure
                    save_report(args.out, report)
                    return


if __name__ == "__main__":
    main()
