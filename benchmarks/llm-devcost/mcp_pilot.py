"""Exercise a focused semantic edit through OpenCode's local MCP tools."""

import argparse
import hashlib
import json
from pathlib import Path
import random
import subprocess
import tempfile

import matched
import opencode_provider as provider
from semantic_pilot import CONSTRUCTION, graph, ir_cases

PROMPT = (
    "Complete one typed obligation through the obligation MCP tools. "
    "The parameters low and high hold unsigned bytes in the range 0 to 255. "
    "Return the unsigned 16-bit integer with low as bits 0 through 7 and high as bits 8 through 15. "
    "Inspect the current revision and bindings, fill the hole using one Segel expression, "
    "and run its visible tests. If a test fails, use the failing input to repair the same obligation. "
    "Segel uses ordinary bitwise operators |, &, <<, and >>."
)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("segel", "opencode"):
        parser.add_argument(f"--{name}", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--timeout", type=int, default=120)
    parser.add_argument("--controls-only", action="store_true")
    args = parser.parse_args()
    if args.timeout <= 0:
        parser.error("timeout must be positive")
    args.build_timeout, args.build_cpu = 30, 20
    rng = random.Random(18293)
    inputs = [(0, 0), (255, 0), (0, 255), (255, 255), (7, 43)]
    inputs.extend((rng.randrange(256), rng.randrange(256)) for _ in range(43))
    cases = [(a, b, int.from_bytes(bytes([a, b]), "little")) for a, b in dict.fromkeys(inputs)]
    interface = graph.interface("decode", [("low", "i32"), ("high", "i32")])
    body = graph.returns(graph.node("hole", id="word", ty="i32"))
    control = {"format": 1, "functions": [graph.function(interface, graph.parse("(return (| low (<< high 8)))")),
                                          *graph.test_functions(cases)]}
    report = {"mode": "semantic_agent", "model": provider.MODEL,
              "opencode_version": subprocess.check_output([args.opencode, "--version"], text=True).strip(),
              "compiler_sha256": hashlib.sha256(args.segel.read_bytes()).hexdigest(),
              "prompt": PROMPT, "visible": cases[:16], "holdout": cases[16:],
              "control": graph.build_graph(args, control)}
    if not graph.pilot.passed(report["control"]):
        raise SystemExit(f"trusted control failed: {report['control']}")
    with tempfile.TemporaryDirectory(prefix="segel-opencode-mcp-") as directory:
        root = Path(directory)
        session = provider.Session(args.opencode, root)
        fixture, result = root / "fixture", root / "result"
        fixture.mkdir()
        result.mkdir()
        snapshot = {"format": 1, "functions": [graph.function(interface, body)]}
        (fixture / "snapshot.json").write_text(json.dumps(snapshot))
        (fixture / "cases.json").write_text(json.dumps(ir_cases(cases[:16])))
        mounts = ["--ro-bind", str(fixture), "/fixture", "--bind", str(result), "/result",
                  "--ro-bind", str(args.segel), "/segel"]
        for name in ("mcp.py", "run.py", "representation.py"):
            mounts.extend(("--ro-bind", str(CONSTRUCTION / name), f"/tools/construction/{name}"))
        mounts.extend(("--ro-bind", str(CONSTRUCTION.parent / "generation/pilot.py"),
                       "/tools/generation/pilot.py"))
        session.attach_obligation(
            ["/usr/bin/python3", "/tools/construction/mcp.py", "--segel", "/segel",
             "--snapshot", "/fixture/snapshot.json", "--cases", "/fixture/cases.json",
             "--function", "decode", "--hole", "word", "--output", "/result/closed.json"],
            mounts,
        )
        report["config"] = session.config
        if not args.controls_only:
            report["generation"] = session.generate(PROMPT, args.timeout, retries=0)
            closed = result / "closed.json"
            if report["generation"]["ok"] and closed.exists():
                snapshot = json.loads(closed.read_text())
                report["candidate"] = snapshot
                snapshot = {**snapshot, "functions": [*snapshot["functions"], *graph.test_functions(cases[16:])]}
                report["native"] = graph.build_graph(args, snapshot)
                report["solved"] = graph.pilot.passed(report["native"])
    matched.save_report(args.out, report)


if __name__ == "__main__":
    main()
