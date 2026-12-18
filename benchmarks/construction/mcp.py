"""Serve a checked Segel project or construction obligation over MCP stdio."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from run import Session, pilot, wired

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

STRING = {"type": "string", "maxLength": 16384}


def array(items, maximum):
    return {"type": "array", "items": items, "maxItems": maximum}


BODY = tool("body", "", function=STRING, body=STRING)["inputSchema"]
BODY["properties"]["form"] = {"enum": ["body", "expression", "statements"]}
PATCH = tool("patch", "", module=STRING, start=REVISION, end=REVISION, expected=STRING,
             replacement=STRING)["inputSchema"]
PROJECT_TOOLS = [
    tool("context", "Get the revision, function headers and bodies, constants, or named type declarations and ownership flags. "
         "An empty list discovers up to 32 function names.", names=array(STRING, 32)),
    tool("edit", "Atomically replace named bodies or patch module-local UTF-8 byte ranges. "
         "A named body can be a complete function with its checked declaration. "
         "Every byte patch must include the exact previous text.",
         revision=REVISION, changes=array({"oneOf": [BODY, PATCH]}, 16)),
    tool("test", "Run the visible interpreter suite and report the first mismatch.",
         revision=REVISION, suite=STRING),
]
PROJECT_TOOLS[0]["inputSchema"]["properties"]["prefix"] = {
    "type": "string", "description": "Qualified name prefix when names is empty."
}
PROJECT_TOOLS[0]["inputSchema"]["properties"]["bodies"] = {
    "type": "boolean", "description": "Set false to return checked headers without bodies."
}
PROJECT_TOOLS[0]["inputSchema"]["properties"]["callees"] = {
    "type": "boolean", "description": "Include direct callee signatures."
}
PROJECT_TOOLS[1]["inputSchema"]["properties"]["suite"] = {
    **STRING, "description": "Visible suite to run immediately after accepting the edit."
}
BUILD = tool("build", "Compile the current revision to the configured native artifact.",
             revision=REVISION)


class Obligation:
    name = "segel-obligation"
    tools = TOOLS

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


class Project:
    name = "segel-project"

    def __init__(self, session, segel, suites, output):
        self.session, self.segel, self.suites, self.output = session, segel, suites, output
        self.tools = [*PROJECT_TOOLS, BUILD] if output else PROJECT_TOOLS
        session.revision = 1
        opened = session.send("check")
        if not opened.get("valid"):
            raise ValueError("the project must open as a checked project")

    def call(self, name, arguments):
        if name == "context" and "names" in arguments and arguments.keys() <= {"names", "prefix", "bodies", "callees"}:
            names = arguments["names"]
            if not isinstance(names, list) or len(names) > 32 or not all(isinstance(n, str) for n in names):
                raise ValueError("supply at most 32 names")
            if names:
                if "prefix" in arguments:
                    raise ValueError("use prefix with an empty names list")
                bodies = arguments.get("bodies", True)
                callees = arguments.get("callees", False)
                if not isinstance(bodies, bool) or not isinstance(callees, bool):
                    raise ValueError("bodies and callees must be booleans")
                return self.send("context", names=names, bodies=bodies, callees=callees)
            if arguments.keys() & {"bodies", "callees"}:
                raise ValueError("use bodies or callees with selected names")
            prefix = arguments.get("prefix", "")
            if not isinstance(prefix, str):
                raise ValueError("prefix must be a string")
            reply = {**self.send("find", prefix=prefix), "suites": sorted(self.suites)}
            limits = {suite: spec["limits"] for suite, spec in self.suites.items() if "limits" in spec}
            if limits:
                reply["suite_limits"] = limits
            return reply
        revision = arguments.get("revision")
        if type(revision) is not int or revision != self.session.revision:
            return {"error": "stale_revision", "revision": self.session.revision}
        if name == "edit" and arguments.keys() in (
                {"revision", "changes"}, {"revision", "changes", "suite"}):
            suite = self.suites[arguments["suite"]] if "suite" in arguments else None
            reply = self.edit(arguments["changes"])
            if suite is not None and reply.get("valid"):
                reply["test"] = self.test(suite)
            return reply
        if name == "test" and arguments.keys() == {"revision", "suite"}:
            return self.test(self.suites[arguments["suite"]])
        if name == "build" and self.output and arguments.keys() == {"revision"}:
            return self.build()
        raise ValueError("unknown tool or invalid arguments")

    def send(self, operation, **arguments):
        reply = self.session.send(operation, **arguments)
        return {"revision": reply["version"], **{
            key: value for key, value in reply.items() if key not in ("protocol", "version")
        }}

    def test(self, suite):
        request = {key: value for key, value in suite.items() if key != "return_limit"}
        if "return_limit" in suite:
            request["observe"] = {"return_limit": suite["return_limit"]}
        reply = self.send("test_ir", **request, first_failure=True)
        if failure := reply.get("failure"):
            expected = suite["cases"][failure["index"]]
            failure["input"] = {key: expected[key] for key in ("args", "host") if key in expected}
            failure["expected"] = {key: value for key, value in expected.items()
                                   if key.startswith("expect")}
        return reply

    def edit(self, changes):
        if not isinstance(changes, list) or not 1 <= len(changes) <= 16:
            raise ValueError("supply one to 16 changes")
        bodies, patches = [], []
        for change in changes:
            if not isinstance(change, dict):
                raise ValueError("each change must be an object")
            if (change.keys() - {"form"} == {"function", "body"}
                    and all(isinstance(v, str) for v in change.values())
                    and change.get("form", "body") in ("body", "expression", "statements")):
                bodies.append(change)
            elif (change.keys() == {"module", "start", "end", "expected", "replacement"}
                  and all(isinstance(change[key], str) for key in ("module", "expected", "replacement"))
                  and all(type(change[key]) is int and change[key] >= 0 for key in ("start", "end"))):
                patches.append(change)
            else:
                raise ValueError("each change must be a named body or a module byte patch")
        if not patches:
            return self.send("replace_bodies", bodies=bodies)
        if bodies:
            if any(item.get("form", "body") != "body" for item in bodies):
                raise ValueError("use complete body fragments when mixing named edits and byte patches")
            context = self.send("context", names=[item["function"] for item in bodies], bodies=True)
            if context["status"] != "ok":
                return context
            for item, found in zip(bodies, context["functions"], strict=True):
                patches.append(dict(module=found["module"], **found["body_span"],
                                    expected=found["body"], replacement=item["body"]))
        return self.send("edit_project", edits=patches)

    def build(self):
        reply = self.send("project_snapshot")
        if "project" not in reply:
            return reply
        project = reply["project"]
        with tempfile.TemporaryDirectory(prefix=".segel-build-", dir=self.output.parent) as directory:
            work = Path(directory)
            modules = []
            for index, module in enumerate(project["modules"]):
                file = f"{index}.sg"
                (work / file).write_text(module["source"], encoding="utf-8")
                modules.append({"name": module["name"], "path": file})
            (work / "build.sgproject").write_text(wired({**project, "format": 1, "modules": modules}))
            try:
                build = pilot.invoke(
                    [self.segel, "build", work / "build.sgproject", "-o", work / "program"], timeout=30)
            except subprocess.SubprocessError as error:
                return {"error": "build_spawn_failed", "revision": self.session.revision,
                        "diagnostic": str(error)}
            if build["timed_out"]:
                return {"error": "build_timeout", "revision": self.session.revision}
            if build["status"]:
                return {"error": "build_failed", "revision": self.session.revision,
                        "diagnostic": build["output"]}
            size = (work / "program").stat().st_size
            os.replace(work / "program", self.output)
        return {"revision": self.session.revision, "built": True, "bytes": size,
                "build_wall_ns": build["wall_ns"]}


def handle(server, request):
    method = request["method"]
    if method == "initialize":
        return {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": server.name, "version": "1"}}
    if method == "tools/list":
        return {"tools": server.tools}
    if method == "ping":
        return {}
    if method == "tools/call":
        params = request["params"]
        try:
            arguments = params.get("arguments", {})
            if not isinstance(arguments, dict):
                raise ValueError("expected a tool arguments object")
            result = server.call(params["name"], arguments)
        except (KeyError, ValueError, TypeError, OSError) as error:
            return {"isError": True, "content": [{"type": "text", "text": str(error)}]}
        return {"content": [{"type": "text", "text": wired(result)}]}
    raise KeyError(method)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    existing = lambda value: Path(value).resolve(strict=True)
    parser.add_argument("--segel", required=True, type=existing)
    parser.add_argument("--cases", required=True, type=existing)
    scope = parser.add_mutually_exclusive_group(required=True)
    scope.add_argument("--snapshot", type=existing)
    scope.add_argument("--project", type=existing)
    parser.add_argument("--function")
    parser.add_argument("--hole")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    cases = json.loads(args.cases.read_text())
    def valid_cases(items):
        return (isinstance(items, list) and 1 <= len(items) <= 16
                and all(isinstance(case, dict) and "expect" in case for case in items))

    def valid_suite(suite):
        if (not isinstance(suite, dict) or suite.keys() - {"limits", "return_limit"} != {"function", "cases"}
                or not isinstance(suite["function"], str) or not valid_cases(suite["cases"])):
            return False
        limits = suite.get("limits", {})
        returns = suite.get("return_limit", 0)
        return (isinstance(limits, dict) and limits.keys() <= {"fuel", "max_depth", "memory_bytes"}
                and all(type(value) is int and value >= 0 for value in limits.values())
                and type(returns) is int and 0 <= returns <= 16)

    if args.project:
        if args.function or args.hole:
            parser.error("--function and --hole apply only to --snapshot")
        if not isinstance(cases, dict) or not 1 <= len(cases) <= 32 or any(
            not valid_suite(suite) for suite in cases.values()
        ):
            parser.error("supply named suites with a function and one to 16 visible cases each")
        command = [args.segel, "session", args.project]
    else:
        if not args.function or not args.hole or not valid_cases(cases):
            parser.error("supply a function, hole, and one to 16 visible cases")
        command = [args.segel, "construct"]
    output = args.output.absolute() if args.output else None
    if args.project and output and output.suffix in (".sg", ".sgproject"):
        parser.error("choose a native artifact path outside the project sources")
    with Session(command, revision_key="version" if args.project else "revision", record=False) as session:
        server = (Project(session, args.segel, cases, output) if args.project else
                  Obligation(session, json.loads(args.snapshot.read_text()),
                             args.function, args.hole, cases, output))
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
                reply = {"result": handle(server, request)}
            except KeyError:
                reply = {"error": {"code": -32601, "message": "Unknown method"}}
            except (ValueError, TypeError):
                reply = {"error": {"code": -32600, "message": "Invalid request"}}
            print(wired({"jsonrpc": "2.0", "id": request_id, **reply}), flush=True)


if __name__ == "__main__":
    main()
