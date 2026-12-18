"""Compare explicit specializations with two hand-written copies of reserve."""
import argparse
import json
import os
from pathlib import Path
import platform
import random
import re
import statistics
import subprocess
import tempfile

from measure_headless import ROOT, measure, sha


def variants():
    # Keep the record visible in storage in both versions, including the
    # hand-expanded version that must name Point in the function signature.
    record = "struct Point { x: i32, y: i32 }"
    app = (ROOT / "stdlib/examples/generic-storage.sg").read_text().replace(record, "")
    app = "use storage::Point;\n" + app
    storage = (ROOT / "stdlib/storage.sg").read_text()
    manual = app.replace("use storage::reserve;", "use storage::points_reserve;\nuse storage::words_reserve;")
    copies = []
    for ty, name in [("Point", "points_reserve"), ("u16", "words_reserve")]:
        manual = manual.replace(f"reserve::<{ty}>", name)
        copies.append(re.sub(r"\bT\b", ty, storage.replace("reserve<T: copy>", name)))
    prefix = "pub " + record + "\n"
    return (manual, prefix + "\n".join(copies)), (app, prefix + storage)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path)
    parser.add_argument("current", type=Path)
    args = parser.parse_args()
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {cpu})
    manual, generic = variants()
    compilers = [args.previous.resolve(), args.current.resolve(), args.current.resolve()]
    manifest = json.loads((ROOT / "stdlib/generic-storage.sgproject").read_text())
    manifest["modules"][0]["path"] = "app.sg"
    lanes = [dict(compiler=sha(c), source=s, build=[], run=[], source_bytes=sum(len(t.encode()) for t in s))
             for c, s in zip(compilers, (manual, manual, generic))]
    rng = random.Random(1801)
    with (tempfile.TemporaryDirectory() as t, tempfile.TemporaryFile() as stdin,
          tempfile.TemporaryFile() as stdout):
        paths = [Path(t) / str(i) for i in range(3)]
        for path, lane in zip(paths, lanes):
            path.mkdir()
            (path / "app.sg").write_text(lane["source"][0])
            (path / "storage.sg").write_text(lane["source"][1])
            (path / "app.sgproject").write_text(json.dumps(manifest))
        for i in range(21):
            order = [0, 1, 2]
            rng.shuffle(order)
            for n in order:
                lane, path = lanes[n], paths[n]
                exe = path / "exe"
                build = measure([compilers[n], "build", "--shared-ir", path / "app.sgproject", "-o", exe], stdin, stdout, 0)
                run = measure([exe], stdin, stdout, 42)
                if i:
                    lane["build"].append(build)
                    lane["run"].append(run)
                lane.update(text=int(subprocess.check_output(["size", exe]).splitlines()[1].split()[0]),
                            binary=sha(exe))
        for lane in lanes:
            for group in ["build", "run"]:
                lane[group + "_median_us"] = statistics.median(a["wall_ns"] for a in lane[group]) / 1000
        model = next(line.split(": ", 1)[1] for line in Path("/proc/cpuinfo").read_text().splitlines()
                     if line.startswith("model name"))
        print(json.dumps(dict(cpu=cpu, model=model, os=platform.platform(), manifest=manifest,
                              rustc=subprocess.check_output(["rustc", "-V"], text=True).strip(),
                              seed=1801, flags=["--shared-ir"], lanes=lanes)))


if __name__ == "__main__":
    main()
