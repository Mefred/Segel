# Snapshot session pilot

The release CLI checked a generated 33,811-byte module with 1,001 functions. The same process and module revision served repeated hot checks. An edit alternated one two-byte integer literal and kept the whole-module validator on the critical path. A fresh check opened the equivalent file for each trial. Fifty blocks interleaved all modes on one CPU.

| Operation | Wall median |
| --- | ---: |
| Fresh process check | 2.93 ms |
| Checked edit in session | 1.45 ms |
| Cached check in session | 0.054 ms |
| Initial open | 3.18 ms |

The table is one representative run recorded at compiler SHA-256 `60bf7d3a…7331e3ed` ([raw samples](results.json)). Three separate runs on the same machine produced: fresh check 2.88–2.93 ms, checked edit 1.45–1.48 ms, cached check 0.053–0.054 ms, and initial open 2.26–3.65 ms. The process ran on Linux CPU 0 under the `powersave` governor at about 2.6 GHz for these samples. Absolute latency therefore depends on power management and is not directly comparable with measurements taken under another governor or compiler revision.

The hot path reads a cached check and includes the Python client and pipe. Edits still recheck the whole module; they do not establish declaration-granular reuse, project build latency, LLM success or compilation throughput. The earlier pilot of this benchmark used a smaller checker and reported lower medians. The present numbers supersede it for the current compiler.

```sh
cargo build --release --locked -p segel
python3 benchmarks/session/run.py target/release/segel
```

## Project context and transactions

This companion generates closed projects with 2, 21, and 201 modules. The first request includes process startup, project loading, and the initial check. A focused request returns exactly two function bodies. The hot query uses an existing revision index. Each edit changes one integer literal in one module, checks the complete project, then measures the first lookup at the new revision. There are 21 edits per shape.

| Modules | Functions | Cold open (ms) | Hot context median (µs) | Edit median (ms) | Edit p95 (ms) | Focused response bytes | Whole symbol response bytes |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 2 | 51 | 2.556 | 42.0 | 0.184 | 0.394 | 284 | 7,151 |
| 21 | 1,001 | 3.897 | 18.5 | 1.009 | 1.314 | 284 | 144,954 |
| 201 | 10,001 | 22.911 | 61.2 | 11.925 | 12.816 | 284 | 1,487,547 |

The response sizes describe wire data. An agent can also retrieve a focused source slice without using this protocol. The 10,001-function shape took 1.174 ms for the first context query and a median 1.606 ms to query after an edit reset its index. These synthetic functions are small and have little cross-module fan-out. The measurements include Python and pipe round trips. [Project samples](project-results.json).

```sh
python3 benchmarks/session/project.py --segel target/release/segel \
  --output /tmp/segel-project-session.json
```
