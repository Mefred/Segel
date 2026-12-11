"""Matched expression completion against identical, trusted partial implementations."""

import json
import random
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
SCOPED_TASKS = {
    "frame": (
        "Return the unsigned little-endian 16-bit integer formed from the two bytes "
        "low (bits 0 through 7) and high (bits 8 through 15).",
        ("high", "length", "low", "tag", "word"),
    ),
    "saturate": (
        "Fill the right hand side of the comparison word > HOLE. It must be true "
        "exactly when the mathematical sum word + length is greater than 1000. "
        "The earlier guard has established length <= 1000. All arithmetic uses checked u32.",
        ("length", "word"),
    ),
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


def split_cases(corpus):
    unique = list(dict.fromkeys(corpus))
    selected = set(random.Random(2212).sample(range(len(unique)), 16))
    return ([case for i, case in enumerate(unique) if i in selected],
            [case for i, case in enumerate(unique) if i not in selected])


def batch_for(development):
    return {"function": "decode", "cases": [
        {"args": [word, length], "expect": {"status": "return", "value": {
            "type": "u32", "value": expected}}}
        for word, length, expected in development
    ]}


def integer_format(bindings):
    # Anchored regex in the schema is compiled into the decoder grammar.
    atom = "(" + "|".join((*bindings, "[0-9]{1,10}")) + ")"
    operator = r"(\+|-|\*|/|%|&|\^|\||<<|>>)"
    pattern = f"^{atom}( {operator} {atom}){{0,3}}$"
    return {**EXPRESSION_FORMAT, "properties": {"expression": {"type": "string", "pattern": pattern}}}


def source_ir(args, source, batch):
    argv = pilot.sandbox() + ["--ro-bind", str(args.segel), "/segel", "--", "/segel", "session"]
    with Session(argv, revision_key="version") as session:
        opened = session.send("open", source=source)
        if opened.get("valid"):
            session.send("test_ir", **batch)
        return session.log


def ir_feedback(reply, development):
    if reply.get("passed"):
        return None
    for (word, length, expected), case in zip(development, reply.get("cases", [])):
        if not case.get("matched"):
            return f"decode({word}, {length}) should return {expected}. Got {wired(case['result'])}."
    return wired(reply.get("error", reply))


def attempt(args, task, candidate, corpus, client):
    try:
        assert_candidate_format(candidate)
    except ValueError as error:
        return {"feedback": str(error)}
    execution = {}
    if args.fragment_ir:
        development, corpus = split_cases(corpus)
        batch = batch_for(development)
    if client is None:
        source = target_source(task).replace("HOLE", f"({candidate})")
        if args.fragment_ir:
            trace = source_ir(args, source, batch)
            execution["interpreter_exchange"] = trace
            failure = ir_feedback(trace[-1]["reply"], development)
            if failure is not None:
                return {**execution, "feedback": failure}
        return {**execution, **source_attempt(args, "segel", source, corpus)}
    reply = client.send("apply", edits=[node("fill_source", function="decode", hole="target", source=candidate)])
    if reply["status"] != "ok":
        return {"feedback": wired(reply["error"])}
    if args.fragment_ir:
        reply = client.send("test_ir", **batch)
        execution["interpreted"] = reply
        failure = ir_feedback(reply.get("result", reply), development)
        if failure is not None:
            return {**execution, "feedback": failure}
    snapshot = client.send("snapshot")["result"]
    return {**execution, **build_graph(args, {
        **snapshot, "functions": [*snapshot["functions"], *test_functions(corpus)],
    })}


def trial(args, task, client=None):
    started = time.monotonic_ns()
    corpus = cases(task)
    scaffold = target_source(task)
    if client is None:
        local_context = "HOLE expects u32."
        if args.fragment_context == "scoped":
            bindings = ", ".join(f"{name}: u32" for name in SCOPED_TASKS[task][1])
            local_context += f" Local values: {bindings}."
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
        if args.fragment_context == "scoped":
            assert tuple(binding["name"] for binding in context["values"]) == SCOPED_TASKS[task][1]
    if args.fragment_context == "scoped":
        base = (SCOPED_TASKS[task][0] + "\nReply with one Segel expression. "
                + "Arithmetic and bitwise operators use C syntax. " + local_context)
    else:
        base = (TASKS[task] + "\nThis trusted Segel sketch has one missing expression. "
                + "Reply with only one Segel expression for HOLE. " + local_context + "\n" + scaffold)
    structured = args.fragment_format != "plain"
    if structured:
        base += '\nReturn the expression in one JSON field, for example {"expression":"word ^ 15"}.'
    prompt = base
    attempts = []
    for number in (1, 2):
        request = dict(model=args.model, stream=False, keep_alive="10m", prompt=prompt, options=options(args))
        if structured:
            request["format"] = (integer_format(SCOPED_TASKS[task][1]) if args.fragment_format == "json-uint"
                                 else EXPRESSION_FORMAT)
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
                pattern = request["format"]["properties"]["expression"].get("pattern")
                if pattern and not re.fullmatch(pattern, expression):
                    raise ValueError("expression outside the constrained integer grammar")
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
        if success or (args.fragment_ir and "build" in result):
            break
        prompt = base + "\nPrevious expression: " + candidate + "\n" + feedback(result, corpus)
        if client is not None and ("build" in result or "interpreted" in result) and number == 1:
            # A well-typed expression may still be wrong. Reopen its semantic slot for the next fill.
            reset = client.send("apply", edits=[node("replace_body", function="decode", body=target_body(task))])
            assert reset["result"]["open_holes"] == 1
    return dict(attempts=attempts, success=attempts[-1]["success"],
                elapsed_ns=time.monotonic_ns() - started, compiler_exchange=client.log if client else [])


def run(args, report, order):
    report["fragment_format"] = args.fragment_format
    report["fragment_ir"] = args.fragment_ir
    report["fragment_context"] = args.fragment_context
    if args.fragment_ir:
        report["case_splits"] = {
            task: dict(zip(("development", "held_out"), split_cases(cases(task))))
            for task in args.tasks
        }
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
