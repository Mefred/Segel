"""Link and time both authoring frontends on the same 12-million-step native kernel."""

import argparse
import hashlib
import importlib.util
import os
from pathlib import Path
import platform
import random
import subprocess
import tempfile

from representation import binary, branch, integer, name, node, returns
from run import Session, cpu_name, interface, pilot, wired

SCALAR = Path(__file__).resolve().parents[1] / "scalar"
SPEC = importlib.util.spec_from_file_location("segel_scalar_benchmark", SCALAR / "run.py")
scalar = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(scalar)


def graph_kernel(segel, expected):
    step = [binary("bit_xor", name("hash"), binary(op, name("hash"), integer(shift)))
            for op, shift in (("shl", 13), ("shr", 17), ("shl", 5))]
    body = node("fold_range", accumulator={"name": "hash", "ty": "u32"}, initial=integer(1),
                index={"name": "i", "ty": "u32"}, end=integer(12_000_000),
                updates=[*step, node("hole", id="combine", ty="u32")],
                next=branch(binary("eq", name("hash"), integer(expected)), returns(integer(0)), returns(integer(1))))
    with Session([segel, "construct"]) as client:
        state = client.send("apply", edits=[node("declare", interface=interface("main")),
                                           node("replace_body", function="main", body=body)])
        assert state["result"]["open_holes"] == 1, state
        scope = client.send("context", function="main", hole="combine")
        assert scope["result"]["hole"]["values"] == [{"name": "hash", "ty": "u32"}, {"name": "i", "ty": "u32"}]
        result = client.send("apply", edits=[
            node("fill", function="main", hole="combine", value=binary("wrapping_add", name("hash"), name("i")))
        ])
        assert result["result"]["ready_to_build"], result
        return client.send("snapshot")["result"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--segel", type=lambda p: Path(p).resolve(), required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--samples", type=int, default=16)
    parser.add_argument("--peak-rss", type=lambda p: Path(p).resolve())
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    args = parser.parse_args()
    os.sched_setaffinity(0, {args.cpu})
    expected = scalar.validate_digest()
    report = dict(system=platform.platform(), cpu=cpu_name(), logical_cpu=args.cpu,
                  compiler_sha256=hashlib.sha256(args.segel.read_bytes()).hexdigest(),
                  expected=expected, samples=args.samples, cpu_before=scalar.cpu_state(args.cpu),
                  order=[], artifacts={}, records={})
    rng = random.Random(74621)
    env = os.environ.copy()
    with tempfile.TemporaryDirectory(prefix="segel-construction-native-") as loc, tempfile.TemporaryFile() as log:
        work = Path(loc)
        snapshot = work / "native.json"
        snapshot.write_text(wired(graph_kernel(args.segel, expected)))
        lanes = {f"{frontend}/{mode}": (command, source, flags) for frontend, command, source in [
            ("graph", "build-graph", snapshot), ("source", "build", SCALAR / "main.sg")
        ] for mode, flags in [("speed", []), ("no-opt", ["--no-opt"])]}
        report["records"] = {key: [] for key in lanes}
        for block in range(args.samples + 1):
            order = list(lanes)
            rng.shuffle(order)
            report["order"].append(order)
            for lane in order:
                command, source, flags = lanes[lane]
                output = work / "program"
                argv = [args.segel, command, *flags, source, "-o", output]
                build = scalar.invoke(argv, env, log)
                run = scalar.invoke([output], env, log)
                digest = hashlib.sha256(output.read_bytes()).hexdigest()
                artifact = dict(sha256=digest, size=output.stat().st_size)
                assert report["artifacts"].setdefault(lane, artifact) == artifact
                if block:
                    report["records"][lane].append(dict(build=build, run=run))
        if args.peak_rss:
            report["proc_peak_rss_kib"] = {}
            for lane, (command, source, flags) in lanes.items():
                values = {"compiler_process": [], "executable": []}
                for _ in range(3):
                    compiler = [args.segel, command, *flags, source, "-o", output]
                    values["compiler_process"].append(peak_rss(args.peak_rss, compiler))
                    values["executable"].append(peak_rss(args.peak_rss, [output]))
                report["proc_peak_rss_kib"][lane] = values
    report["cpu_after"] = scalar.cpu_state(args.cpu)
    pilot.write_json(args.output, report)


def peak_rss(helper, command):
    return int(subprocess.check_output([helper, *command], timeout=30, text=True).strip())


if __name__ == "__main__":
    main()
