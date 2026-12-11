"""A fixed-scope MCP bridge for one checked Segel construction obligation."""

import argparse
import json
from pathlib import Path
import sys

from run import Session, wired

MAX_FRAME = 64 * 1024
REVISION = {"type": "integer", "minimum": 0}


def tool(name, description, **properties):
    return {"name": name, "description": description, "inputSchema": {
        "type": "object", "properties": properties, "required": list(properties),
        "additionalProperties": False,
    }}


TOOLS = [
    tool("context", "Get the current revision, expected type and bindings for the assigned hole."),
    tool("fill", "Atomically try one Segel expression in the assigned typed hole.",
         revision=REVISION, source={"type": "string", "maxLength": 16384}),
    tool("test", "Run the visible cases and report the first mismatch.", revision=REVISION),
]


class Obligation:
    def __init__(self, session, snapshot, function, hole, cases, output):
        self.session, self.function, self.hole, self.cases = session, function, hole, cases
        self.output = output
        opened = session.send("open", snapshot=snapshot)
        if opened["status"] != "ok" or opened["result"]["open_holes"] != 1:
            raise ValueError("the supplied snapshot must have exactly one checked hole")
        view = session.send("context", function=function, hole=hole)
        if view["status"] != "ok":
            raise ValueError("the supplied function and hole do not identify the checked obligation")
        self.context = {key: view["result"][key] for key in
                        ("hole", "effects", "heap_allocation", "intent_operations", "calls")}
        self.sketch = next(entry["body"] for entry in snapshot["functions"]
                           if entry["interface"]["id"] == function)
        self.filled = False

    def call(self, name, arguments):
        if name == "context" and arguments == {}:
            return {"revision": self.session.revision, "function": self.function, **self.context}
        if name not in ("fill", "test") or not isinstance(arguments, dict):
            raise ValueError("unknown tool or invalid arguments")
        revision = arguments.get("revision")
        if type(revision) is not int or revision != self.session.revision:
            return {"error": "stale_revision", "revision": self.session.revision}
        if name == "fill" and arguments.keys() == {"revision", "source"}:
            source = arguments["source"]
            if not isinstance(source, str) or len(source.encode()) > 16384:
                raise ValueError("source must be a bounded UTF-8 expression")
            edits = []
            if self.filled:
                edits.append({"op": "replace_body", "function": self.function, "body": self.sketch})
            edits.append({"op": "fill_source", "function": self.function,
                          "hole": self.hole, "source": source})
            reply = self.session.send("apply", edits=edits)
            if reply["status"] == "ok":
                self.filled = True
                if self.output:
                    closed = self.session.send("snapshot")
                    pending = self.output.with_suffix(".pending")
                    pending.write_text(wired(closed["result"]) + "\n")
                    pending.replace(self.output)
            return reply
        if name == "test" and arguments.keys() == {"revision"}:
            reply = self.session.send("test_ir", function=self.function, cases=self.cases, first_failure=True)
            failure = reply.get("result", {}).get("failure")
            if failure is not None:
                expected = self.cases[failure["index"]]
                failure.update(inputs=expected.get("args", []), expected=expected["expect"])
            return reply
        raise ValueError("invalid tool arguments")


def handle(obligation, request):
    method = request["method"]
    if method == "initialize":
        return {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "segel-obligation", "version": "1"}}
    if method == "tools/list":
        return {"tools": TOOLS}
    if method == "ping":
        return {}
    if method == "tools/call":
        params = request["params"]
        try:
            result = obligation.call(params["name"], params.get("arguments", {}))
        except (KeyError, ValueError) as error:
            return {"isError": True, "content": [{"type": "text", "text": str(error)}]}
        return {"content": [{"type": "text", "text": wired(result)}]}
    raise KeyError(method)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for path in ("segel", "snapshot", "cases"):
        parser.add_argument(f"--{path}", required=True, type=lambda value: Path(value).resolve(strict=True))
    parser.add_argument("--function", required=True)
    parser.add_argument("--hole", required=True)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    cases = json.loads(args.cases.read_text())
    if not isinstance(cases, list) or not 1 <= len(cases) <= 16 or any("expect" not in case for case in cases):
        parser.error("supply 1–16 visible cases with expected results")
    with Session([args.segel, "construct"]) as session:
        obligation = Obligation(session, json.loads(args.snapshot.read_text()),
                                args.function, args.hole, cases, args.output)
        while wire := sys.stdin.buffer.readline(MAX_FRAME + 1):
            if len(wire) > MAX_FRAME:
                break
            request_id = None
            try:
                request = json.loads(wire)
                if not isinstance(request, dict):
                    raise ValueError("expected a JSON-RPC object")
                if "id" not in request:
                    continue
                request_id = request["id"]
                reply = {"result": handle(obligation, request)}
            except KeyError:
                reply = {"error": {"code": -32601, "message": "Unknown method"}}
            except (ValueError, TypeError):
                reply = {"error": {"code": -32600, "message": "Invalid request"}}
            print(wired({"jsonrpc": "2.0", "id": request_id, **reply}), flush=True)


if __name__ == "__main__":
    main()
