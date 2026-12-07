"""Run matched source and project-session repairs of the hosted stream filter."""

import argparse
import hashlib
import json
from pathlib import Path
import random
import re
import shutil
import subprocess
import tempfile
import time
import urllib.request

HERE = Path(__file__).resolve().parent
PROJECT = HERE.parents[1] / "examples/stream-project"
NAME = "ascii::uppercase"
SCHEMA = {
    "type": "object", "properties": {"body": {"type": "string"}},
    "required": ["body"], "additionalProperties": False,
}
EXPRESSIONS = {
    "type": "object", "properties": {"when": {"type": "string"}, "replacement": {"type": "string"}},
    "required": ["when", "replacement"], "additionalProperties": False,
}
TASKS = {
    "lowercase": (
        "Convert uppercase ASCII A through Z (65 to 90) to lowercase by adding 32. Preserve all other bytes.",
        bytes(range(256)).lower(),
    ),
    "mask_digits": (
        "Replace ASCII digits 0 through 9 (48 to 57) with # (35). Preserve all other bytes.",
        bytes(35 if 48 <= n <= 57 else n for n in range(256)),
    ),
}


def api(endpoint, route, value=None):
    body = None if value is None else json.dumps(value).encode()
    request = urllib.request.Request(endpoint + route, data=body, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(request, timeout=120) as reply:
        return json.load(reply)


class Session:
    def __init__(self, compiler, manifest):
        self.child = subprocess.Popen([compiler, "session", manifest], stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    def exchange(self, row, **request):
        wire = json.dumps({"protocol": 1, **request}, separators=(",", ":")).encode() + b"\n"
        start = time.perf_counter_ns()
        self.child.stdin.write(wire)
        self.child.stdin.flush()
        response = self.child.stdout.readline()
        row["interactions"].append({
            "operation": request["op"], "request_bytes": len(wire), "reply_bytes": len(response),
            "wall_ns": time.perf_counter_ns() - start,
        })
        return json.loads(response)

    def close(self):
        self.child.stdin.close()
        try:
            self.child.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.child.kill()
            self.child.wait()
        self.child.stdout.close()
        self.child.stderr.close()


def prompt_for(header, body, task, expressions=False, byte_literals=False, prior=None):
    if expressions:
        prompt = (
            f"Task: {task}\n"
            "The Segel stream filter visits each byte, with value: u8 equal to the original byte. "
            "It changes that byte exactly when your condition is true. "
            "Return JSON strings when (a bool Segel expression) and replacement (a u8 Segel expression). "
            "Use value, decimal integers and && as needed. Provide expressions without statements.\n"
        )
        if byte_literals:
            prompt += "Write a printable constant as decimal digits or a byte literal like b'X'. Always quote a glyph with b'…'.\n"
        if prior:
            prompt += f"Previous attempt: {prior['source']}\nValidation: {prior['diagnostic']}\n"
        return prompt
    prompt = (
        "Edit the Segel function below in a hosted stream filter. The caller stays unchanged.\n"
        f"Task: {task}\n"
        "Use the existing Segel syntax. A var is mutable, *byte reads or updates the current element, "
        "and integer arithmetic is checked. Return one JSON object. Its body string must contain a "
        "complete braced function body with no surrounding function declaration or Markdown.\n"
        f"{header} {body}\n"
    )
    if prior:
        prompt += f"Previous replacement:\n{prior['source']}\nValidation: {prior['diagnostic']}\n"
    return prompt


def candidate(text, header, accept_definition):
    body = json.loads(text)["body"].strip()
    if accept_definition and body.startswith(header):
        body = body[len(header):].lstrip()
    if not (body.startswith("{") and body.endswith("}")):
        raise ValueError("expected a braced body")
    return body


def expression_candidate(text):
    result = json.loads(text)
    condition, replacement = result["when"], result["replacement"]
    if any(not isinstance(value, str) or not value.strip() for value in (condition, replacement)):
        raise ValueError("expected two expressions")
    return (
        "{\n    for (&mut byte in bytes) {\n        let value = *byte;\n"
        f"        if ({condition}) {{ *byte = {replacement}; }}\n    }}\n}}"
    )


def build_and_verify(compiler, manifest, program, table, attempt):
    start = time.perf_counter_ns()
    build = subprocess.run([compiler, "build", manifest, "-o", program], capture_output=True, timeout=20)
    attempt["build_ns"] = time.perf_counter_ns() - start
    if build.returncode:
        diagnostics = build.stderr.decode(errors="replace")
        message = re.search(r"\[(S[0-9]+)\] (.*)", diagnostics)
        if message:
            code, description = message.groups()
            return "build", f"error[{code}]: {description}"
        return "build", f"Build exited with status {build.returncode}."
    start = time.perf_counter_ns()
    for data in (b"", bytes(range(256)), bytes(range(255, -1, -1)) * 140):
        expected = data.translate(table)
        result = subprocess.run([program], input=data, capture_output=True, timeout=5)
        if (result.returncode, result.stderr, result.stdout) != (0, b"", expected):
            attempt["validation_ns"] = time.perf_counter_ns() - start
            if result.returncode:
                return "validate", f"Executable exited with status {result.returncode}."
            for i, (got, wanted) in enumerate(zip(result.stdout, expected)):
                if got != wanted:
                    return "validate", f"For input byte {data[i]}, got {got}; expected {wanted}."
            return "validate", f"Unexpected output length or stderr. Output length was {len(result.stdout)}."
    attempt["validation_ns"] = time.perf_counter_ns() - start
    return "pass", ""


def trial(args, model, task, lane, repeat):
    result = {"model": model, "task": task, "lane": lane, "repeat": repeat, "attempts": [], "interactions": []}
    task_text, table = TASKS[task]
    with tempfile.TemporaryDirectory(prefix="segel-stream-author-") as directory:
        root = Path(directory) / "project"
        shutil.copytree(PROJECT, root)
        manifest = root / "project.sgproject"
        source_path = root / "ascii.sg"
        program = Path(directory) / "candidate"
        start = time.perf_counter_ns()
        source = source_path.read_text()
        cut = source.index("{")
        header, original = source[:cut].rstrip(), source[cut:].rstrip()
        session = Session(args.segel, manifest) if lane == "session" else None
        try:
            version = 1
            previous = original
            if session:
                ctx = session.exchange(result, op="context", version=version, names=[NAME], bodies=True)
                function = ctx["functions"][0]
                header, original = function["header"], function["body"]
                previous = original
                assert cut == function["body_span"]["start"]
            prior = None
            for _ in range(2):
                prompt = prompt_for(header, original, task_text, args.expressions, args.byte_literals, prior)
                infer_start = time.perf_counter_ns()
                reply = api(args.endpoint, "/api/generate", {
                    "model": model, "stream": False, "keep_alive": "5m",
                    "format": EXPRESSIONS if args.expressions else SCHEMA,
                    "prompt": prompt, "options": args.generation,
                })
                attempt = {
                    "prompt": prompt, "reply": reply,
                    "model_wall_ns": time.perf_counter_ns() - infer_start,
                }
                result["attempts"].append(attempt)
                try:
                    if args.expressions:
                        body = expression_candidate(reply["response"])
                    else:
                        body = candidate(reply["response"], header, args.accept_definition)
                except (ValueError, KeyError, AttributeError, TypeError):
                    expected = "two Segel expression strings" if args.expressions else "a braced function body in the JSON body string"
                    attempt.update(status="format", diagnostic=f"Return {expected}.")
                    prior = {"source": reply.get("response", ""), "diagnostic": attempt["diagnostic"]}
                    continue
                if session:
                    edit = session.exchange(result, op="edit_project", version=version, edits=[{
                        "module": "ascii", "start": cut, "end": cut + len(previous.encode()),
                        "expected": previous, "replacement": body,
                    }])
                    if edit["status"] == "rejected":
                        diagnostic = edit["candidate_diagnostic"]
                        message = f"error[{diagnostic['code']}]: {diagnostic['message']}"
                        attempt.update(status="check", diagnostic=message)
                        prior = {"source": reply["response"] if args.expressions else body, "diagnostic": message}
                        continue
                    assert edit["status"] == "ok", edit
                    version, previous = edit["version"], body
                    if args.expressions:
                        probe = session.exchange(result, op="probe_streams", version=version,
                                                 input=list(range(256)), chunk=63)["probe"]
                        if probe["outcome"] != {"status": "return", "value": 0} or bytes(probe["output"]) != table:
                            message = f"Reference probe failed: {probe['outcome']}."
                            for i, (got, wanted) in enumerate(zip(probe["output"], table)):
                                if got != wanted:
                                    message = f"For input byte {i}, got {got}; expected {wanted}."
                                    break
                            attempt.update(status="probe", diagnostic=message)
                            prior = {"source": reply["response"], "diagnostic": message}
                            continue
                source_path.write_text(source[:cut] + body + "\n")
                try:
                    status, message = build_and_verify(args.segel, manifest, program, table, attempt)
                except subprocess.TimeoutExpired as error:
                    status, message = "timeout", f"Time limit after {error.timeout} seconds."
                attempt.update(status=status, diagnostic=message)
                if status == "pass":
                    break
                prior = {"source": reply["response"] if args.expressions else body, "diagnostic": message}
        finally:
            if session:
                session.close()
            result["wall_ns"] = time.perf_counter_ns() - start
    result["passed"] = result["attempts"][-1]["status"] == "pass"
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", type=lambda x: Path(x).resolve(), required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--endpoint", default="http://127.0.0.1:11439")
    parser.add_argument("--models", nargs="+", required=True)
    parser.add_argument("--repeats", type=int, default=1)
    parser.add_argument("--accept-definition", action="store_true")
    parser.add_argument("--expressions", action="store_true")
    parser.add_argument("--byte-literals", action="store_true")
    args = parser.parse_args()
    args.generation = {
        "temperature": 0, "seed": 83471, "num_ctx": 4096, "num_predict": 380, "num_thread": 8,
        "num_gpu": 0,
    }
    manifest = api(args.endpoint, "/api/tags")["models"]
    metadata = {entry["name"]: entry for entry in manifest if entry["name"] in args.models}
    assert set(metadata) == set(args.models), "requested models must be available"
    report = {
        "models": metadata, "ollama": api(args.endpoint, "/api/version"),
        "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
        "generation": args.generation, "accept_definition": args.accept_definition,
        "expressions": args.expressions, "byte_literals": args.byte_literals, "trials": [],
    }
    rng = random.Random(82747)
    for model in args.models:
        api(args.endpoint, "/api/generate", {"model": model, "prompt": "Ready.", "stream": False,
            "keep_alive": "5m", "options": {**args.generation, "num_predict": 2}})
        for task in TASKS:
            for repeat in range(args.repeats):
                lanes = ["source", "session"]
                rng.shuffle(lanes)
                for lane in lanes:
                    result = trial(args, model, task, lane, repeat)
                    report["trials"].append(result)
                    args.output.write_text(json.dumps(report, indent=2) + "\n")
                    print(model, task, lane, [attempt["status"] for attempt in result["attempts"]], flush=True)


if __name__ == "__main__":
    main()
