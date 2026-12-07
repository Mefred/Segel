"""Matched expression completion against identical, trusted partial implementations."""

import json
import re
import time

from representation import node, parse, returns
from run import (
    DECODE, FRAME, SATURATE, Session, TASKS, build_graph, cases, extracted, feedback,
    options, pilot, sandboxed_compiler, source_attempt, source_control, test_functions, wired,
)

EXPRESSION_FORMAT = {
    "type": "object", "properties": {"expression": {"type": "string"}},
    "required": ["expression"], "additionalProperties": False,
}


def target_source(task):
    source = source_control("segel", task)
    if task == "frame":
        return source.replace("low | (high << 8)", "HOLE").replace(
            "((word >> 24) != ", "(((word >> 24) & 255) != ")
    return source.replace("word > 1000 - length", "word > HOLE")


def target_body(task):
    body = parse(FRAME if task == "frame" else SATURATE)
    hole = node("hole", id="target", ty="u32")
    if task == "frame":
        parent = body["no"]["next"]["no"]["next"]["next"]
        assert parent["no"]["value"]["op"] == "extract_bits"
        parent["no"] = returns(hole)
    else:
        assert body["no"]["condition"]["right"]["operator"] == "sub"
        body["no"]["condition"]["right"] = hole
    return body


def assert_candidate_format(expression):
    if not expression or any(mark in expression for mark in (";", "{", "}", "\n", "//")):
        raise ValueError("expected one Segel expression, without statements, braces, comments, or Markdown")


def attempt(args, task, candidate, corpus, client):
    try:
        assert_candidate_format(candidate)
    except ValueError as error:
        return {"feedback": str(error)}
    if client is None:
        return source_attempt(args, "segel", target_source(task).replace("HOLE", f"({candidate})"), corpus)
    reply = client.send("apply", edits=[node("fill_source", function="decode", hole="target", source=candidate)])
    if reply["status"] != "ok":
        return {"feedback": wired(reply["error"])}
    snapshot = client.send("snapshot")["result"]
    return build_graph(args, {**snapshot, "functions": [*snapshot["functions"], *test_functions(corpus)]})


def trial(args, task, client=None):
    started = time.monotonic_ns()
    corpus = cases(task)
    scaffold = target_source(task)
    if client is None:
        local_context = "HOLE expects u32."
    else:
        setup = [
            node("declare", interface=DECODE),
            node("replace_body", function="decode", body=target_body(task)),
        ]
        initial = client.send("apply", edits=setup)
        assert initial["result"]["open_holes"] == 1
        context = client.send("context", function="decode", hole="target")["result"]["hole"]
        names = ", ".join(f"{binding['name']}: {binding['ty']}" for binding in context["values"])
        local_context = f"HOLE expects {context['expected']}. Local values: {names}."
    base = (TASKS[task] + "\nThis trusted Segel sketch has one missing expression. "
            + "Reply with only one Segel expression for HOLE. " + local_context + "\n" + scaffold)
    structured = args.fragment_format == "json"
    if structured:
        base += '\nReturn the expression in one JSON field, for example {"expression":"word ^ 15"}.'
    prompt = base
    attempts = []
    for number in (1, 2):
        request = dict(model=args.model, stream=False, keep_alive="10m", prompt=prompt, options=options(args))
        if structured:
            request["format"] = EXPRESSION_FORMAT
        start = time.monotonic_ns()
        response = pilot.api(args.url, "/api/generate", request)
        elapsed = time.monotonic_ns() - start
        candidate = extracted(response["response"])
        if structured:
            try:
                expression = json.loads(candidate)["expression"]
                if not isinstance(expression, str):
                    raise ValueError("expression field must be a string")
                candidate = re.sub(r"^\s*HOLE\s*=\s*(?!=)", "", expression, count=1).strip()
            except (TypeError, ValueError, KeyError):
                result = {"feedback": "Return an expression in the requested JSON object."}
            else:
                result = attempt(args, task, candidate, corpus, client)
        else:
            result = attempt(args, task, candidate, corpus, client)
        success = pilot.passed(result)
        attempts.append(dict(attempt=number, request=request, request_wall_ns=elapsed, candidate=candidate,
                             response={k: v for k, v in response.items() if k != "context"},
                             success=success, **result))
        if success:
            break
        prompt = base + "\nPrevious expression: " + candidate + "\n" + feedback(result, corpus)
        if client is not None and "build" in result and number == 1:
            # A well-typed expression may still be wrong. Reopen its semantic slot for the next fill.
            reset = client.send("apply", edits=[node("replace_body", function="decode", body=target_body(task))])
            assert reset["result"]["open_holes"] == 1
    return dict(attempts=attempts, success=attempts[-1]["success"],
                elapsed_ns=time.monotonic_ns() - started, compiler_exchange=client.log if client else [])


def run(args, report, order):
    report["fragment_format"] = args.fragment_format
    for task in args.tasks:
        expression = "(word >> 8) & 65535" if task == "frame" else "1000 - length"
        actual = attempt(args, task, expression, cases(task), None)
        report["controls"][f"{task}/source-fragment"] = actual
        assert pilot.passed(actual), actual
        with Session(sandboxed_compiler(args)) as client:
            reply = client.send("apply", edits=[
                node("declare", interface=DECODE), node("replace_body", function="decode", body=target_body(task)),
            ])
            assert reply["status"] == "ok"
            actual = attempt(args, task, expression, cases(task), client)
        report["controls"][f"{task}/graph-fragment"] = actual
        assert pilot.passed(actual), actual
    if args.controls_only:
        pilot.write_json(args.output, report)
        return
    report["model"] = next(item for item in pilot.api(args.url, "/api/tags")["models"] if item["name"] == args.model)
    report["server"] = pilot.api(args.url, "/api/version")
    pilot.api(args.url, "/api/generate", {"model": args.model, "prompt": "Example.",
              "options": {**options(args), "num_predict": 1}, "stream": False, "keep_alive": "10m"})
    for task, lane in order:
        print("fragment", task, lane, flush=True)
        if lane == "graph-fragment":
            with Session(sandboxed_compiler(args)) as client:
                result = trial(args, task, client)
        else:
            result = trial(args, task)
        report["results"][f"{task}/{lane}"] = result
        pilot.write_json(args.output, report)
