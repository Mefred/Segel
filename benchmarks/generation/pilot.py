"""Run a local-model round of native code generation with independent checks."""

import argparse
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import platform
import random
import re
import resource
import signal
import subprocess
import tempfile
import time
import urllib.parse
import urllib.request


SIGNATURES = {
    "segel": "fn decode(word: u32, length: u32) -> u32",
    "rust": "fn decode(word: u32, length: u32) -> u32",
    "goose": "fn decode(word: u32, length: u32) -> u32",
    "c": "uint32_t decode(uint32_t word, uint32_t length)",
    "cpp": "uint32_t decode(uint32_t word, uint32_t length)",
    "zig": "fn decode(word: u32, length: u32) u32",
}

OPTIONS = {"seed": 84273, "temperature": 0, "num_ctx": 4096, "num_predict": 384,
           "num_thread": 8, "num_gpu": 0}

TASK = """Write only one function with this exact signature: {signature}
Decode a packed four-byte record. The least-significant byte is byte 0.
Evaluate these rules in order and return exactly the specified unsigned integer:
1. If length is not 4, return 65536.
2. If byte 0 is not 167, return 65537.
3. If byte 3 does not equal the bitwise XOR of bytes 0, 1 and 2, return 65538.
4. Return the unsigned little-endian 16-bit value formed by bytes 1 and 2.
The function must handle all 32-bit inputs, use no I/O or allocation, and avoid
out-of-range shifts or lossy conversions. No main, imports, comments, or Markdown.
{notes}"""

NOTES = {
    "segel": "Segel uses braces, semicolons, parenthesized if conditions, let bindings, "
             "and -> return types. For example: fn twice(n: u32) -> u32 = n + n; "
             "Bitwise operators are &, |, ^, <<, and >>. Integer expressions are checked.",
    "goose": "Goose uses braces, semicolons, let bindings, and -> return types. "
             "Bitwise operators are &, |, ^, <<, and >>.",
    "c": "stdint.h is supplied by the runner.",
    "cpp": "stdint.h is supplied by the runner.",
}

EXTENSIONS = {"segel": "sg", "rust": "rs", "goose": "goose", "c": "c",
              "cpp": "cpp", "zig": "zig"}


def oracle(word, length):
    tag, low, high, check = word.to_bytes(4, "little")
    if length != 4:
        return 65536
    if tag != 167:
        return 65537
    if check != tag ^ low ^ high:
        return 65538
    return int.from_bytes(bytes([low, high]), "little")


def corpus():
    rng = random.Random(974617)
    cases = {(0, 4), (0xFFFFFFFF, 4), (0xFFFFFFFF, 0xFFFFFFFF)}
    for low, high in [(0, 0), (0, 255), (255, 0), (255, 255)] + [
        (rng.randrange(256), rng.randrange(256)) for _ in range(24)
    ]:
        packed = int.from_bytes(bytes([167, low, high, 167 ^ low ^ high]), "little")
        cases.update([(packed, 4), (packed ^ (1 << 31), 4), (packed ^ 1, 4),
                      (packed, rng.choice([0, 1, 2, 3, 5, 255, 65536, 4294967295]))])
    cases.update((rng.getrandbits(32), rng.choice([0, 4, 0xFFFFFFFF])) for _ in range(45))
    return [(word, length, oracle(word, length)) for word, length in sorted(cases)]


def runner(lane, candidate, cases):
    before, failure, after = {
        "segel": ("pub fn main() -> i32 {", "if ({} != {}) return 1;", "return 0; }"),
        "rust": ("fn main() {", "if {} != {} {{ std::process::exit(1); }}", "}"),
        "goose": ("fn main() {", "if {} != {} {{ exit(1); }}", "}"),
        "c": ("int main(void) {", "if ({} != {}u) return 1;", "return 0; }"),
        "cpp": ("int main() {", "if ({} != {}u) return 1;", "return 0; }"),
        "zig": ("pub fn main() u8 {", "if ({} != {}) return 1;", "return 0; }"),
    }[lane]
    suffix = "u" if lane in {"c", "cpp"} else ""
    checks = [failure.format(f"decode({word}{suffix}, {length}{suffix})", expected)
              for word, length, expected in cases]
    includes = "#include <stdint.h>\n" if lane in {"c", "cpp"} else ""
    return "\n".join([includes + candidate, before, *checks, after, ""])


def control(lane):
    """Known-good source using the same runner ABI as the candidates."""
    if lane == "zig":
        binds = "const"
    else:
        binds = "let" if lane not in {"c", "cpp"} else "uint32_t"
    statements = """
    if (length != 4) { return 65536; }
    BIND tag = word & 255;
    if (tag != 167) { return 65537; }
    BIND low = (word >> 8) & 255;
    BIND high = (word >> 16) & 255;
    if ((word >> 24) != (tag ^ low ^ high)) { return 65538; }
    return low | (high << 8);
"""
    return SIGNATURES[lane] + " {\n" + statements.replace("BIND", binds) + "}\n"


def sandbox():
    return ["bwrap", "--unshare-all", "--unshare-user", "--disable-userns", "--die-with-parent", "--clearenv",
            "--setenv", "PATH", "/usr/bin", "--setenv", "HOME", "/tmp",
            "--ro-bind", "/usr", "/usr", "--symlink", "usr/lib", "/lib",
            "--symlink", "usr/lib", "/lib64", "--proc", "/proc", "--dev", "/dev",
            "--tmpfs", "/tmp"]


def limits(cpu_seconds=20):
    for which, requested in (
        (resource.RLIMIT_CORE, 0),
        (resource.RLIMIT_FSIZE, 256 * 1024**2),
        (resource.RLIMIT_AS, 6 * 1024**3),
        (resource.RLIMIT_CPU, cpu_seconds),
    ):
        soft, hard = resource.getrlimit(which)
        bounded = min(limit for limit in (requested, soft, hard) if limit != resource.RLIM_INFINITY)
        resource.setrlimit(which, (bounded, bounded))


def invoke(command, timeout, cpu_seconds=20):
    with tempfile.TemporaryFile() as log:
        start = time.monotonic_ns()
        proc = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=log, stderr=log,
                                start_new_session=True, preexec_fn=lambda: limits(cpu_seconds))
        deadline = start + timeout * 10**9
        timed_out = False
        while True:
            pid, status, usage = os.wait4(proc.pid, os.WNOHANG)
            if pid:
                break
            if time.monotonic_ns() >= deadline:
                os.killpg(proc.pid, signal.SIGKILL)
                _, status, usage = os.wait4(proc.pid, 0)
                timed_out = True
                break
            time.sleep(0.002)
        proc.returncode = os.waitstatus_to_exitcode(status)
        log.seek(0)
        return {
            "status": proc.returncode, "timed_out": timed_out, "wall_ns": time.monotonic_ns() - start,
            "cpu_seconds": usage.ru_utime + usage.ru_stime, "max_rss_kib": usage.ru_maxrss,
            "output": log.read(2500).decode("utf-8", errors="replace"),
        }


def build_and_test(args, lane, source, *, timeout=30, cpu_seconds=20, segel_flags=()):
    ext = EXTENSIONS[lane]
    commands = {
        "segel": ["/toolchain/segel", "build", *segel_flags, f"candidate.{ext}", "-o", "program"],
        "rust": ["/toolchain/rust/bin/rustc", "--edition=2024", "-O", "-C", "overflow-checks=yes",
                 f"candidate.{ext}", "-o", "program"],
        "goose": ["/toolchain/goose/goose", "build", f"candidate.{ext}", "--offline", "-o", "program"],
        "c": ["gcc", "-std=c23", "-O2", "-fsanitize=undefined", "-fno-sanitize-recover=all",
              f"candidate.{ext}", "-o", "program"],
        "cpp": ["g++", "-std=c++23", "-O2", "-fsanitize=undefined", "-fno-sanitize-recover=all",
                f"candidate.{ext}", "-o", "program"],
        "zig": ["/toolchain/zig/zig", "build-exe", "-j2", "-O", "ReleaseSafe", f"candidate.{ext}",
                "-femit-bin=program"],
    }
    toolchains = {"segel": args.segel, "rust": args.rust, "goose": args.goose, "zig": args.zig}
    with tempfile.TemporaryDirectory(prefix="segel-generation-") as scratch:
        work = Path(scratch)
        (work / f"candidate.{ext}").write_text(source, encoding="utf-8")
        cmd = sandbox() + ["--bind", scratch, "/work", "--chdir", "/work",
                           "--setenv", "GOOSE_HOME", "/tmp/goose",
                           "--setenv", "ZIG_GLOBAL_CACHE_DIR", "/tmp/zig-global",
                           "--setenv", "ZIG_LOCAL_CACHE_DIR", "/tmp/zig-local"]
        if lane in toolchains:
            cmd += ["--ro-bind", str(toolchains[lane]), f"/toolchain/{lane}"]
        compiled = invoke(cmd + ["--", *commands[lane]], timeout=timeout, cpu_seconds=cpu_seconds)
        result = {"command": commands[lane], "build": compiled}
        executable = work / "program"
        if compiled["status"] == 0 and executable.is_file() and not executable.is_symlink():
            result["executable_bytes"] = executable.stat().st_size
            result["validate"] = invoke(sandbox() + [
                "--ro-bind", str(executable), "/candidate", "--", "/candidate",
            ], timeout=5)
        return result


def passed(result):
    return result.get("validate", {}).get("status") == 0


def api(base, path, payload=None, *, timeout=180):
    body = json.dumps(payload).encode("utf-8") if payload is not None else None
    request = urllib.request.Request(base + path, data=body,
                                     headers={"Content-Type": "application/json"})
    # Prevent proxy environment variables or HTTP redirects from changing the endpoint.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect)
    with opener.open(request, timeout=timeout) as reply:
        return json.load(reply)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def write_json(path, data):
    path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


def measure(args, lane, directory, cases):
    prompt = TASK.format(signature=SIGNATURES[lane], notes=NOTES.get(lane, ""))
    attempts = []
    start = time.monotonic_ns()
    for number in (1, 2):
        payload = {"model": args.model, "prompt": prompt, "options": OPTIONS, "stream": False,
                   "keep_alive": "10m"}
        sent = time.monotonic_ns()
        response = api(args.url, "/api/generate", payload)
        request_wall = time.monotonic_ns() - sent
        raw = response["response"]
        fenced = re.fullmatch(r"\s*```[^\n]*\n(.*?)\n```\s*", raw, flags=re.DOTALL)
        candidate = fenced.group(1) if fenced else raw
        validation = build_and_test(args, lane, runner(lane, candidate, cases))
        entry = {"number": number, "request_wall_ns": request_wall, **validation}
        attempts.append(entry)
        write_json(directory / f"{lane}-{number}.json", {
            "request": payload, "response": {k: v for k, v in response.items() if k != "context"},
            "validation": entry,
        })
        if passed(validation):
            break
        if validation["build"]["status"] == 0:
            diagnostic = "The executable failed at least one withheld correctness check."
        else:
            diagnostic = validation["build"]["output"] or "Compilation failed without diagnostics."
        prompt = (TASK.format(signature=SIGNATURES[lane], notes=NOTES.get(lane, ""))
                  + "\nPrevious candidate:\n" + candidate
                  + "\nRepair it using this feedback:\n" + diagnostic)
    return {"attempts": attempts, "success": passed(attempts[-1]),
            "total_wall_ns": time.monotonic_ns() - start}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for tool in ("segel", "rust", "goose", "zig"):
        parser.add_argument(f"--{tool}", type=Path, required=True)
    parser.add_argument("--url", default="http://127.0.0.1:11439")
    parser.add_argument("--model", default="qwen2.5-coder:1.5b")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--controls-only", action="store_true")
    args = parser.parse_args()
    url = urllib.parse.urlparse(args.url)
    if url.scheme != "http" or not url.hostname or not ipaddress.ip_address(url.hostname).is_loopback:
        parser.error("the Ollama server must use an HTTP loopback address")
    cases = corpus()
    args.output.mkdir(parents=True, exist_ok=True)
    controls = {}
    for lane in SIGNATURES:
        print(f"checking trusted {lane} control", flush=True)
        controls[lane] = build_and_test(args, lane, runner(lane, control(lane), cases))
    write_json(args.output / "controls.json", controls)
    if not all(map(passed, controls.values())):
        raise SystemExit("At least one trusted control failed")
    if args.controls_only:
        return
    order = list(SIGNATURES)
    random.Random(82731).shuffle(order)
    model = next(item for item in api(args.url, "/api/tags")["models"] if item["name"] == args.model)
    warmup = api(args.url, "/api/generate", {"model": args.model, "prompt": "Example.",
                                           "options": {**OPTIONS, "num_predict": 1},
                                           "stream": False, "keep_alive": "10m"})
    report = {"system": platform.platform(), "model": model, "server": api(args.url, "/api/version"),
              "options": OPTIONS, "toolchains": {
                  "segel_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
                  "rust": subprocess.check_output([args.rust / "bin/rustc", "--version"], text=True).strip(),
                  "goose": subprocess.check_output([args.goose / "goose", "--version"], text=True).strip(),
                  "c": subprocess.check_output(["gcc", "-dumpfullversion"], text=True).strip(),
                  "cpp": subprocess.check_output(["g++", "-dumpfullversion"], text=True).strip(),
                  "zig": subprocess.check_output([args.zig / "zig", "version"], text=True).strip(),
              }, "case_count": len(cases), "order": order, "results": {},
              "warmup": {k: v for k, v in warmup.items() if k != "context"}}
    for lane in order:
        print(f"generating {lane}", flush=True)
        report["results"][lane] = measure(args, lane, args.output, cases)
        write_json(args.output / "results.json", report)


if __name__ == "__main__":
    main()
