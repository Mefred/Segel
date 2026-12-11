#!/usr/bin/env python3
"""Automated local-Ollama dev-cost experiment for Segel.

Measures observable end-to-end cost of LLM-driven code generation:
prompt -> generate -> compile/check -> repair -> validate.

No paid APIs. No invented metrics: only values observed from the local
Ollama API response, process timings, exit codes, and file contents are
recorded.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import select
import signal
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_TASKS = Path(__file__).resolve().parent / "tasks.json"


def now_ns() -> int:
    return time.perf_counter_ns()


def run(cmd: list[str], cwd: Path, timeout: int = 120) -> dict:
    start = now_ns()
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        try:
            child = subprocess.Popen(cmd, cwd=cwd, stdout=out, stderr=err, start_new_session=True)
        except OSError as error:
            return {"cmd": cmd, "rc": 127, "wall_ms": (now_ns() - start) / 1e6,
                    "stdout": "", "stderr": str(error), "error": "spawn_failed"}
        pidfd = os.pidfd_open(child.pid)
        try:
            finished = bool(select.select([pidfd], [], [], timeout)[0])
            if not finished:
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            _, status, usage = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(status)
        finally:
            os.close(pidfd)

        def tail(stream):
            stream.seek(max(0, stream.tell() - 4000))
            return stream.read().decode(errors="replace")

        return {
            "cmd": cmd,
            "rc": child.returncode if finished else 124,
            "wall_ms": (now_ns() - start) / 1e6,
            "cpu_ms": 1000 * (usage.ru_utime + usage.ru_stime),
            "wait4_peak_kib": usage.ru_maxrss,
            "stdout": tail(out),
            "stderr": tail(err),
            "error": None if finished else f"timeout_after_{timeout}s",
        }


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def ollama_generate(base_url: str, model: str, prompt: str, options: dict, timeout: int,
                    *, response_format: dict | None = None) -> dict:
    payload = {
        "model": model,
        "prompt": prompt,
        "stream": False,
        "options": options,
    }
    if response_format is not None:
        payload["format"] = response_format
    data = json.dumps(payload).encode()
    req = urllib.request.Request(
        base_url.rstrip("/") + "/api/generate",
        data=data,
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    t0 = now_ns()
    try:
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect)
        with opener.open(req, timeout=timeout) as resp:
            body = resp.read()
        err = None
    except Exception as e:
        t1 = now_ns()
        return {
            "ok": False,
            "wall_ms": (t1 - t0) / 1e6,
            "error": str(e),
            "response": None,
        }
    t1 = now_ns()
    try:
        response = json.loads(body)
    except Exception as e:
        return {
            "ok": False,
            "wall_ms": (t1 - t0) / 1e6,
            "error": f"invalid_json: {e}",
            "response_text": body[:2000].decode(errors="replace"),
        }
    # Keep only observable fields from Ollama.
    observed = {}
    for k in (
        "model",
        "created_at",
        "done",
        "done_reason",
        "total_duration",
        "load_duration",
        "prompt_eval_count",
        "prompt_eval_duration",
        "eval_count",
        "eval_duration",
    ):
        if k in response:
            observed[k] = response[k]
    return {
        "ok": True,
        "wall_ms": (t1 - t0) / 1e6,
        "error": err,
        "observed": observed,
        "text": response.get("response", ""),
        "thinking_chars": len(response.get("thinking", "")),
    }


def extract_code(text: str) -> str:
    # Prefer a fenced segel/rust/plain block; otherwise use the whole response.
    fences = []
    lines = text.splitlines()
    i = 0
    while i < len(lines):
        if lines[i].startswith("```"):
            lang = lines[i][3:].strip().lower()
            i += 1
            block = []
            while i < len(lines) and not lines[i].startswith("```"):
                block.append(lines[i])
                i += 1
            fences.append((lang, "\n".join(block).strip() + "\n"))
        i += 1
    for lang, block in fences:
        if lang in ("segel", "sg", ""):
            return block
    return fences[0][1] if fences else (text.strip() + "\n")


SEGEL_SYNTAX_REF = """
Segel syntax reference (follow this exactly):
- No `module` keyword; top-level declarations are functions only.
- Expression-bodied function: `fn name(a: i32, b: i32) -> i32 = a + b;` (only simple expressions after `=`)
- Block-bodied function: `fn name(a: i32) -> i32 { if (a < 0) { return 0; } return a; }` (use `return` inside `{}`)
- Entry point must be `pub fn main() -> i32 { ... return N; }`
- Variables: `let x = value;` (immutable), `var x = value;` (mutable)
- Arrays: `let a: [i32; 4] = [1, 2, 3, 4];` or `let a = [0u32; 4];`
- Indexing: `a[i]`; length: `a.len`
- Loops: `for (i in 0..n) { ... }` or `for (x in array) { ... }` (parens required; no `.iter()`, no `.sum()`)
- Conditionals: `if (cond) { ... } else { ... }` (parens required; `if` is a statement, not an expression after `=`)
- `assert(condition);`
- Statements end with `;`; `return expr;` inside block bodies.

Examples:
fn add(a: i32, b: i32) -> i32 = a + b;
pub fn main() -> i32 { return add(1, 2); }

fn clamp(x: u16, lo: u16, hi: u16) -> u16 {
    if (x < lo) { return lo; }
    if (x > hi) { return hi; }
    return x;
}
pub fn main() -> i32 { return 0; }

pub fn main() -> i32 {
    let a: [i32; 4] = [1, 2, 3, 4];
    var sum = 0;
    for (x in a) { sum = sum + x; }
    return sum;
}
"""

def build_prompt(task: dict, attempt: int, previous: dict | None) -> str:
    base = f"""You are writing Segel code.
Return ONLY the complete Segel source file. No explanation.

Task name: {task['name']}
Specification:
{task['spec']}

Required interface/signature:
{task.get('signature', '(see spec)')}

{SEGEL_SYNTAX_REF}

Constraints:
- Use valid Segel syntax (see reference above).
- Keep behavior deterministic and safe.
- The program must compile with `segel check`.
"""
    if task.get("entry"):
        base += f"- Entry/main requirement:\n{task['entry']}\n"
    if attempt > 1 and previous is not None:
        validation = previous.get("validation", {})
        check = validation.get("run") or validation.get("build") or validation.get("checks", [{}])[0]
        base += f"""
Previous attempt failed.
Compiler/check command: {' '.join(check.get('cmd', []))}
Exit code: {check.get('rc', '?')}
Stdout:
{check.get('stdout', '')}
Stderr:
{check.get('stderr', '')}

Previous code:
```segel
{previous.get('code', '')}
```
Fix the code. Return ONLY the complete corrected Segel source file.
"""
    return base


def validate(task: dict, source_path: Path, cwd: Path, segel: str) -> dict:
    # Observable validation only: compile/check, optional build+run with expected exit/output.
    checks = []
    checks.append(run([segel, "check", str(source_path)], cwd))
    result = {"checks": checks, "ok": checks[-1]["rc"] == 0}
    if not result["ok"]:
        return result
    if task.get("build_and_run"):
        exe = cwd / "task_exe"
        build = run([segel, "build", str(source_path), "-o", str(exe)], cwd)
        result["build"] = build
        result["ok"] = build["rc"] == 0
        if not result["ok"]:
            return result
        run_res = run([str(exe.resolve())], cwd)
        result["run"] = run_res
        expected_rc = task.get("expected_exit", 0)
        result["ok"] = run_res["rc"] == expected_rc
        if "expected_stdout" in task:
            result["ok"] = result["ok"] and run_res["stdout"] == task["expected_stdout"]
    return result


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base-url", default=os.environ.get("OLLAMA_BASE_URL", "http://127.0.0.1:11434"))
    ap.add_argument("--model", required=True, help="Local Ollama model name, e.g. qwen2.5-coder:3b")
    ap.add_argument("--segel", default=str(ROOT / "target/release/segel"))
    ap.add_argument("--tasks", default=str(DEFAULT_TASKS))
    ap.add_argument("--max-attempts", type=int, default=3)
    ap.add_argument("--timeout", type=int, default=120)
    ap.add_argument("--temperature", type=float, default=0.2)
    ap.add_argument("--seed", type=int, default=0)
    ap.add_argument("--out", default="")
    ap.add_argument("--limit", type=int, default=0)
    args = ap.parse_args()

    tasks = json.loads(Path(args.tasks).read_text())
    if args.limit:
        tasks = tasks[: args.limit]
    segel = args.segel
    if not Path(segel).exists():
        # allow PATH lookup
        found = shutil.which(segel)
        if found:
            segel = found

    task_bytes = Path(args.tasks).read_bytes()
    meta = {
        "kind": "local-ollama-devcost",
        "timestamp_unix": int(time.time()),
        "platform": platform.platform(),
        "python": sys.version,
        "machine": platform.machine(),
        "cwd": os.getcwd(),
        "base_url": args.base_url,
        "model": args.model,
        "segel": segel,
        "segel_sha256": __import__("hashlib").sha256(Path(segel).read_bytes()).hexdigest() if Path(segel).exists() else None,
        "tasks_sha256": __import__("hashlib").sha256(task_bytes).hexdigest(),
        "options": {"temperature": args.temperature, "seed": args.seed},
        "max_attempts": args.max_attempts,
        "tasks_file": str(Path(args.tasks).resolve()),
    }
    # capture versions (observable)
    for name, cmd in [("git_head", ["git", "rev-parse", "HEAD"]), ("rustc", ["rustc", "--version"]), ("ollama", ["ollama", "--version"])]:
        try:
            meta[name] = subprocess.check_output(cmd, cwd=ROOT, text=True).strip()
        except Exception as e:
            meta[name] = f"unavailable: {e}"

    results = []
    overall_t0 = now_ns()
    for task in tasks:
        task_t0 = now_ns()
        attempts = []
        previous = None
        solved = False
        for attempt in range(1, args.max_attempts + 1):
            prompt = build_prompt(task, attempt, previous)
            gen = ollama_generate(args.base_url, args.model, prompt, {"temperature": args.temperature, "seed": args.seed}, args.timeout)
            record = {"attempt": attempt, "prompt_chars": len(prompt), "generation": {k: v for k, v in gen.items() if k != "text"}}
            if not gen["ok"]:
                record["status"] = "generation_error"
                attempts.append(record)
                previous = record
                break
            code = extract_code(gen["text"])
            record["response_chars"] = len(gen["text"])
            record["code_chars"] = len(code)
            with tempfile.TemporaryDirectory(prefix="segel-llm-task-") as td:
                td_path = Path(td)
                src = td_path / "main.sg"
                src.write_text(code)
                validation = validate(task, src, td_path, segel)
                record["validation"] = validation
                record["code"] = code
            record["status"] = "ok" if validation["ok"] else "failed_validation"
            attempts.append(record)
            previous = record
            if validation["ok"]:
                solved = True
                break
        task_t1 = now_ns()
        results.append({
            "task": task["name"],
            "solved": solved,
            "attempts": attempts,
            "attempt_count": len(attempts),
            "wall_ms": (task_t1 - task_t0) / 1e6,
        })
        print(json.dumps({"task": task["name"], "solved": solved, "attempts": len(attempts)}), flush=True)

    overall_t1 = now_ns()
    out = {
        "meta": meta,
        "summary": {
            "tasks": len(results),
            "solved": sum(1 for r in results if r["solved"]),
            "unsolved": sum(1 for r in results if not r["solved"]),
            "total_attempts": sum(r["attempt_count"] for r in results),
            "wall_ms": (overall_t1 - overall_t0) / 1e6,
        },
        "results": results,
    }

    if args.out:
        Path(args.out).write_text(json.dumps(out, indent=2))
        print(f"WROTE {args.out}")
    else:
        json.dump(out, sys.stdout, indent=2)
        print()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
