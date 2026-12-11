"""Isolated OpenCode V2 sessions for the hosted benchmark lanes."""

import contextlib
import copy
import json
import os
from pathlib import Path
import resource
import signal
import subprocess
import tempfile
import time

MODEL = "nvidia/z-ai/glm-5.3-flash"
FREE_MODEL = "opencode/big-pickle"
MODELS = (MODEL, FREE_MODEL)
CONFIG = {
    "update": "disable",
    "warming": False,
    "default_agent": "segel",
    "permissions": [{"action": "*", "resource": "*", "effect": "deny"}],
    "agents": {"segel": {"mode": "primary",
                         "system": "Reply with only the requested result. Use no tools."}},
}
MAX_LOG = 8 * 1024 * 1024


def parse_events(wire, *, status, timed_out=False, allow_tools=False):
    events, usage, text, errors = [], [], [], []
    sessions = set()
    malformed = 0
    tool_call = False
    for line in wire.splitlines():
        try:
            item = json.loads(line)
        except (ValueError, RecursionError):
            malformed += 1
            continue
        if not isinstance(item, dict):
            malformed += 1
            continue
        kind = item.get("type")
        session = item.get("sessionID")
        if isinstance(session, str):
            sessions.add(session)
        if kind == "error":
            error = item.get("error") or {}
            # Keep provider error details without response headers or credential metadata.
            if isinstance(error, dict):
                safe = {key: error[key] for key in ("type", "message", "status", "retryAfterMs")
                        if key in error}
                errors.append(safe)
                item = {**item, "error": safe}
        part = item.get("part") or {}
        if isinstance(part, dict):
            if kind == "text" and isinstance(part.get("text"), str):
                text.append(part["text"])
            if kind == "step_finish":
                usage.append({key: part[key] for key in ("tokens", "cost", "reason") if key in part})
            if kind in ("tool_use", "tool") or part.get("type") in ("tool", "tool-invocation"):
                tool_call = True
        events.append(item)
    error = next((e for e in errors if e.get("status") == 429 or e.get("type") == "provider.free-limit"),
                 errors[-1] if errors else {})
    if error.get("status") == 429 or error.get("type") == "provider.free-limit":
        failure = "rate_limit"
    elif timed_out:
        failure = "timeout"
    elif errors:
        failure = "provider"
    elif tool_call and not allow_tools:
        failure = "unexpected_tool"
    elif status or malformed or len(sessions) != 1 or not (text or usage):
        failure = "infrastructure"
    else:
        failure = None
    return {"ok": failure is None, "text": "\n".join(text), "events": events, "usage": usage,
            "session_id": next(iter(sessions)) if len(sessions) == 1 else None,
            "status": status, "timed_out": timed_out, "malformed_events": malformed,
            "failure": failure, "error": error.get("message", failure), "provider_error": error}


def limits():
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    resource.setrlimit(resource.RLIMIT_FSIZE, (MAX_LOG, MAX_LOG))


class Session:
    """Isolate configuration, filesystem and credentials. Keep only this trial's history."""

    def __init__(self, binary, directory, *, model=MODEL, workspace=None):
        if model not in MODELS:
            raise ValueError("unsupported OpenCode model")
        home = directory / "home"
        config = home / ".config/opencode"
        config.mkdir(parents=True)
        configuration = copy.deepcopy(CONFIG)
        configuration.update(model=model, small_model=model)
        configuration["agents"]["segel"]["model"] = model
        self.model = model
        self.allow_tools = workspace is not None
        if self.allow_tools:
            for name in workspace:
                for action in ("read",) if name == "TASK.md" else ("read", "edit"):
                    configuration["permissions"].extend(
                        {"action": action, "resource": resource, "effect": "allow"}
                        for resource in (name, f"/work/{name}")
                    )
            configuration["agents"]["segel"]["system"] = (
                "Improve the assigned file using the visible specification. "
                "Use the workspace's file tools and report completion."
            )
            configuration["agents"]["segel"]["steps"] = 8
        self.config = configuration
        self.config_path = config / "opencode.json"
        self.config_path.write_text(json.dumps(configuration), encoding="utf-8")
        work = directory / "work"
        work.mkdir()
        if workspace is not None:
            for name, source in workspace.items():
                if name not in ("solve.rs", "solve.sg", "TASK.md"):
                    raise ValueError("unexpected benchmark workspace file")
                (work / name).write_text(source, encoding="utf-8")
        self.work = work
        self.command = [
            "bwrap", "--unshare-all", "--unshare-user", "--share-net", "--disable-userns",
            "--die-with-parent", "--setenv", "PATH", "/usr/bin",
            "--setenv", "HOME", "/home/bench", "--setenv", "USER", "bench",
            "--setenv", "OPENCODE_DISABLE_PROJECT_CONFIG", "1",
            "--ro-bind", "/usr", "/usr", "--symlink", "usr/lib", "/lib",
            "--symlink", "usr/lib", "/lib64", "--proc", "/proc", "--dev", "/dev",
            "--tmpfs", "/tmp", "--ro-bind", "/etc/resolv.conf", "/etc/resolv.conf",
            "--ro-bind", "/etc/ssl/certs", "/etc/ssl/certs", "--bind", str(home), "/home/bench",
            "--bind" if self.allow_tools else "--ro-bind", str(work), "/work", "--chdir", "/work",
            "--ro-bind", str(binary), "/opencode", "--",
            "/opencode", "--standalone", "run", "--model", model, "--agent", "segel",
            "--archived", "--title", "Segel benchmark", "--format", "json",
        ]
        self.session_id = None

    def attach_obligation(self, command, mounts):
        self.attach_mcp("obligation", command, mounts, ("context", "fill", "test"),
                        "Use the obligation tools to fill and test the assigned typed hole.")

    def attach_mcp(self, name, command, mounts, tools, system):
        """Mount one trusted, fixed-scope MCP command before the first prompt."""
        self.allow_tools = True
        self.config["mcp"] = {"servers": {name: {
            "type": "local", "protocol": "legacy", "codemode": False, "command": command,
        }}}
        self.config["permissions"].extend(
            {"action": f"{name}_{tool}", "resource": "*", "effect": "allow"}
            for tool in tools
        )
        self.config["agents"]["segel"].update(system=system, steps=8)
        self.config_path.write_text(json.dumps(self.config), encoding="utf-8")
        index = self.command.index("--")
        self.command[index:index] = mounts

    def generate(self, prompt, timeout, retries):
        transmissions = []
        started = time.monotonic_ns()
        for attempt in range(retries + 1):
            result = self.send(prompt, timeout)
            transmissions.append(result)
            # Retry only an explicit upstream error in a fresh session with
            # no output or tool activity. Keep every transmission in the cost.
            if (result["ok"] or self.session_id
                    or any(event.get("type") not in ("step_start", "error") for event in result["events"])
                    or result["provider_error"].get("status") not in (502, 503, 504)
                    or attempt == retries):
                break
            time.sleep(min(2**attempt, 4))
        if result["ok"]:
            self.session_id = result["session_id"]
        return {**result, "transmissions": transmissions,
                "wall_ms": (time.monotonic_ns() - started) / 1e6}

    def send(self, prompt, timeout):
        command = self.command.copy()
        if self.session_id is not None:
            command.extend(("--session", self.session_id))
        started = time.monotonic_ns()
        environment = {"PATH": os.defpath}
        api_key = None
        if self.model == MODEL:
            api_key = os.environ.get("NVIDIA_API_KEY")
            if not api_key:
                return {**parse_events("", status=-1), "failure": "credential_required",
                        "error": "The isolated NVIDIA route requires NVIDIA_API_KEY.",
                        "wall_ms": (time.monotonic_ns() - started) / 1e6}
            environment["NVIDIA_API_KEY"] = api_key
        with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
            try:
                with subprocess.Popen([*command, "--", prompt], stdin=subprocess.DEVNULL,
                                      stdout=stdout, stderr=stderr, start_new_session=True,
                                      env=environment, preexec_fn=limits) as child:
                    timed_out = False
                    try:
                        child.wait(timeout=timeout)
                    except subprocess.TimeoutExpired:
                        timed_out = True
                    finally:
                        if child.poll() is None:
                            with contextlib.suppress(ProcessLookupError):
                                os.killpg(child.pid, signal.SIGKILL)
                            child.wait()
                    status = child.returncode
            except OSError as exc:
                return {**parse_events("", status=-1), "error": str(exc),
                        "wall_ms": (time.monotonic_ns() - started) / 1e6}
            stdout.seek(0)
            stderr.seek(0)
            wire = stdout.read(MAX_LOG).decode(errors="replace")
            diagnostics = stderr.read(65536).decode(errors="replace")
            if api_key:
                wire = wire.replace(api_key, "[redacted]")
                diagnostics = diagnostics.replace(api_key, "[redacted]")
            result = parse_events(wire,
                                  status=status, timed_out=timed_out, allow_tools=self.allow_tools)
            return {**result, "stderr": diagnostics,
                    "wall_ms": (time.monotonic_ns() - started) / 1e6}
