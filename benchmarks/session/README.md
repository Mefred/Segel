# Snapshot session pilot

The release CLI checked a generated 33,811-byte module with 1,001 functions. The same process and module revision served repeated hot checks. An edit alternated one two-byte integer literal and kept the whole-module validator on the critical path. A fresh check opened the equivalent file for each trial. Fifty blocks interleaved all modes on one CPU.

| Operation | Wall median |
| --- | ---: |
| Fresh process check | 1.729 ms |
| Checked edit in session | 0.860 ms |
| Cached check in session | 0.025 ms |
| Initial open | 1.716 ms |

The table is one representative run recorded at compiler SHA-256 `02d16d5f…88f346` ([raw samples](results-02d16d5f.json)); the earlier run at `60bf7d3a` is retained as [`results.json`](results.json). The process ran on Linux CPU 0 under the `powersave` governor at about 4.5 GHz for these samples, and the session process peaked at 7,704 KiB. Absolute latency depends on power management and is not directly comparable with measurements taken under another governor or compiler revision. The previous three-run set at `60bf7d3a` produced fresh-check medians of 2.88–2.93 ms, checked-edit medians of 1.45–1.48 ms, cached medians of 0.053–0.054 ms, and initial opens of 2.26–3.65 ms.

The hot path reads a cached check and includes the Python client and pipe. Edits still recheck the whole module; they do not establish declaration-granular reuse, project build latency, LLM success or compilation throughput. The earlier pilot of this benchmark used a smaller checker and reported lower medians. The present numbers supersede it for the current compiler.

```sh
cargo build --release --locked -p segel
python3 benchmarks/session/run.py target/release/segel
```

## Project context and transactions

This companion generates closed projects with 2, 21, and 201 modules. The first request includes process startup, project loading, and the initial check. A focused request returns exactly two function bodies. The hot query uses an existing revision index. Each edit changes one integer literal in one module, checks the complete project, then measures the first lookup at the new revision. There are 21 edits per shape.

| Modules | Functions | Cold open (ms) | Hot context median (µs) | Edit median (ms) | Edit p95 (ms) | Focused response bytes | Whole symbol response bytes | Session peak (KiB) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 2 | 51 | 1.683 | 21.0 | 0.072 | 0.175 | 284 | 7,151 | 4,288 |
| 21 | 1,001 | 4.377 | 43.0 | 1.337 | 1.507 | 284 | 144,954 | 7,252 |
| 201 | 10,001 | 22.480 | 175.0 | 11.406 | 11.710 | 284 | 1,487,547 | 37,176 |

The response sizes describe wire data. An agent can also retrieve a focused source slice without using this protocol. The 10,001-function shape took 1.288 ms for the first context query and a median 1.614 ms to query after an edit reset its index. These synthetic functions are small and have little cross-module fan-out. The measurements include Python and pipe round trips. [Project samples at `02d16d5f`](project-results-02d16d5f.json); the earlier run is retained as [`project-results.json`](project-results.json).

```sh
python3 benchmarks/session/project.py --segel target/release/segel \
  --output /tmp/segel-project-session.json
```

## Dependency-graph edits

`dependency_graph.py` generates projects with a chain of imports and local
call trees. It changes one leaf body, checks the revision, then verifies the
result from the root function through the cached interpreter. The pilot
used seven same-width edits per project on logical CPU 4. Commands,
compiler hashes, process memory and per-operation timings are retained.
[Before](results/dependency-before.json), [after](results/dependency-after.json).

| Functions | Before median edit (ms) | After median edit (ms) | After first edit (ms) | First probe after final edit (ms), before / after |
| ---: | ---: | ---: | ---: | ---: |
| 1,000 | 2.738 | 0.019 | 0.231 | 1.240 / 0.034 |
| 10,000 | 28.327 | 0.027 | 2.289 | 11.824 / 0.165 |
| 100,000 | 305.025 | 0.021 | 18.303 | 157.069 / 0.156 |

Every incremental transaction checked and lowered one function. Building the
name and signature index accounts for the higher first-edit time. At
100,000 functions, process peak RSS declined from 512 MiB to 281 MiB,
and measured process CPU across the seven edits declined from 1.95 s to
0.02 s at Linux's 10 ms process accounting resolution. Initial opening and
first interpreter construction still scale with project size.
