"""Measure isolated OpenCode ACP startup and fresh-session creation without inference."""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import platform
import random
import select
import subprocess
import tempfile
import time

import matched
import opencode_provider as provider


class Client:
    def __init__(self, process):
        self.process = process
        self.pending = b""
        self.sequence = 0

    def request(self, method, params):
        self.sequence += 1
        request = {"jsonrpc": "2.0", "id": self.sequence, "method": method, "params": params}
        self.process.stdin.write((json.dumps(request) + "\n").encode())
        expires = time.monotonic() + 10
        while True:
            line, newline, tail = self.pending.partition(b"\n")
            if newline:
                self.pending = tail
                reply = json.loads(line)
                if reply.get("id") == self.sequence:
                    if "error" in reply:
                        raise RuntimeError(reply["error"])
                    return reply["result"]
                if "id" in reply:
                    raise RuntimeError(f"unexpected ACP request or response: {reply}")
                continue
            seconds = expires - time.monotonic()
            if seconds <= 0 or not select.select([self.process.stdout], [], [], seconds)[0]:
                raise TimeoutError(method)
            data = os.read(self.process.stdout.fileno(), 8192)
            if not data:
                raise RuntimeError(f"OpenCode ACP exited during {method}")
            self.pending += data
            if len(self.pending) > provider.MAX_LOG:
                raise RuntimeError("OpenCode ACP frame exceeds log limit")

    def new_session(self):
        return self.request("session/new", {"cwd": "/work", "mcpServers": []})["sessionId"]

    def delete_session(self, session):
        self.request("session/delete", {"sessionId": session})


@contextmanager
def server(binary):
    with tempfile.TemporaryDirectory(prefix="segel-opencode-acp-") as directory:
        root = Path(directory)
        config = root / "opencode.json"
        config.write_text(json.dumps(provider.CONFIG))
        work = root / "work"
        work.mkdir()
        argv = matched.pilot.sandbox() + [
            "--ro-bind", str(config), "/tmp/.config/opencode/opencode.json",
            "--ro-bind", str(work), "/work", "--chdir", "/work",
            "--ro-bind", str(binary), "/opencode", "--", "/opencode", "acp",
        ]
        started = time.monotonic_ns()
        with subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              bufsize=0, preexec_fn=provider.limits) as process:
            client = Client(process)
            try:
                initialized = client.request("initialize", {"protocolVersion": 1, "clientCapabilities": {}})
                yield client, initialized["agentInfo"], time.monotonic_ns() - started
            finally:
                process.terminate()
                try:
                    process.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


def measure(client):
    start = time.monotonic_ns()
    session = client.new_session()
    wall = time.monotonic_ns() - start
    client.delete_session(session)
    return wall


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--opencode", type=lambda path: Path(path).resolve(strict=True), required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--samples", type=int, default=20)
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("samples must be positive")
    rng = random.Random(57120)
    rows = []
    with server(args.opencode) as (persistent, info, setup):
        warmup = measure(persistent)
        for _ in range(args.samples):
            order = ["cold", "persistent"]
            rng.shuffle(order)
            row = {"order": order}
            for lane in order:
                if lane == "cold":
                    with server(args.opencode) as (cold, _, startup):
                        row["cold_setup_ns"] = startup
                        row["cold_session_ns"] = measure(cold)
                else:
                    row["persistent_session_ns"] = measure(persistent)
            rows.append(row)
    matched.save_report(args.out, {"agent": info, "platform": platform.platform(),
                                   "setup_ns": setup, "warmup_ns": warmup, "samples": rows})


if __name__ == "__main__":
    main()
