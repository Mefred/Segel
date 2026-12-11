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

## Length-changing body edits

The same call graph alternated one literal between `1` and `12`. Each
change shifts the source locations of later declarations. The session
checks one body and updates those locations in both the checked program
and the cached interpreter.

| Functions | Earlier median (ms) | Length-changing median (ms) | Same-width median (ms) |
| ---: | ---: | ---: | ---: |
| 1,000 | 1.337 | 0.015 | 0.011 |
| 10,000 | 17.439 | 0.140 | 0.017 |
| 100,000 | 229.154 | 2.269 | 0.017 |

Each row includes the first edit and ten subsequent edits. Timers use
the same CPU 0 and checked inputs in `cefe407` and `f1869d0`. At
100,000 functions, process CPU for eleven length-changing edits fell
from 2.49 s to 0.03 s and peak RSS fell from 532 MiB to 284 MiB. The
first edit in the new session took 17.27 ms, including lazy index setup.
The first interpreter test after the final edit fell from 156.4 ms to
0.164 ms. Initial interpreter construction still took about 100 ms.
Length-changing edits update shifted position records linearly, which
accounts for the gap to same-width edits.
[Earlier compiler](results/dependency-width-before-cefe407.json),
[length-changing edits](results/dependency-width-f1869d0.json),
[same-width control](results/dependency-same-f1869d0.json).

## Nominal project body edits

The nominal fixture uses the same cross-module call chain and local call
trees. Each library module declares a distinct `Sample` struct, and its
local calls pass that type. The leaf edit alternates `1` and `12`.
Every project starts with a root probe through the interpreter and
checks the changed answer at the final revision.

| Functions | Earlier median edit (ms) | Incremental median edit (ms) | Bodies checked per edit, before / after |
| ---: | ---: | ---: | ---: |
| 1,000 | 3.744 | 0.028 | 1,000 / 1 |
| 10,000 | 40.039 | 0.239 | 10,000 / 1 |
| 100,000 | 483.524 | 2.846 | 100,000 / 1 |

At 100,000 functions, process CPU across the 11 edits fell from 5.50 s
to 0.08 s. Peak session RSS fell from 537 MiB to 284 MiB, and the first
probe after editing took 0.314 ms compared with 234.92 ms. The baseline
cold open was 404 ms and the new cold open was 590 ms. Each cold figure
comes from one process while a local Ollama experiment was active.
Both release builds used Rust 1.99.0 and the LLVM feature. Measurements
ran on CPU 0 of an Intel Core Ultra 5 125H.
[Baseline at `f10b118`](results/nominal-before-f10b118.json),
[incremental run at `05e4766`](results/nominal-after-05e4766.json).

```sh
python3 benchmarks/session/dependency_graph.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse HEAD)" --nominal --variable-width \
  --samples 11 --cpu 0 --output /tmp/segel-nominal.json
```

## Direct interpreter batches

`interpreter.py` compares fresh evaluator and interpreter processes, a
warm session, a cold shared Cranelift build with execution, and rerunning
an existing executable. All completed lanes check the same independently
computed rolling checksums. The evaluator and native routes use an
assertion driver, while the interpreter submits named function calls.

| Workload | Reference CLI (ms) | Interpreter CLI (ms) | Warm optimized session (ms) | Session with trace and coverage (ms) | Build and run (ms) | Native run (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| One call, 8 iterations | 2.148 | 2.267 | 0.061 | 0.101 | 16.966 | 1.376 |
| 32 calls, 16–47 iterations each | 2.526 | 2.810 | 0.397 | 1.265 | 18.882 | 1.359 |
| 32 calls, 128–159 iterations each | 3.881 | 3.600 | 1.131 | 2.203 | 19.207 | 1.381 |
| 32 calls, 1,024–1,055 iterations each | Fuel exhausted | 8.516 | 5.503 | 7.446 | 15.514 | 1.400 |

These are medians of 24 shuffled blocks pinned to CPU 0 at compiler
`7280ef5`. The session timer includes JSON and pipe overhead. Open and
first-call times are recorded separately. The model applies one fuel
budget to the entire driver, while the session applies a fresh budget to
each case. The heavy batch runs about four times faster through an
existing binary than through the warm interpreter. At these medians,
building first pays off by the fourth repetition of that same heavy
batch. This comparison models repeated checks on an unchanged revision.
Each fresh native process includes startup, and the traced session
includes serializing up to 16 events per case.
[Raw timings, CPU measurements, memory and inputs](results/interpreter-7280ef5.json).

```sh
cargo build --release --locked -p segel
python3 benchmarks/session/interpreter.py --segel target/release/segel \
  --compiler-revision 7280ef5 --samples 24 --cpu 0 --output /tmp/segel-interpreter.json
```
## Named body edits

`replace_body` names one function in the checked revision and carries its
full replacement body. The ranged control supplies a one-character
replacement and its expected text. The nominal dependency graph changed
one leaf between `1` and `12` in 15 edits per size. Both routes rechecked a
single function and verified the new result in the existing interpreter.

| Functions | Range median / first (ms) | Named median / first (ms) |
| ---: | ---: | ---: |
| 1,000 | 0.038 / 0.480 | 0.044 / 0.600 |
| 10,000 | 0.390 / 6.479 | 0.364 / 7.478 |
| 100,000 | 5.043 / 63.166 | 4.673 / 108.173 |

The named requests occupied 97–99 bytes versus 131–132 for the range
control. The first named request builds the same function index used by
`context`. First-edit timing is one observation per size. The runs used
separate processes on a shared host. The results quantify the transport
and cold lookup trade-off for this narrow edit, with no inference timing.
Reproduce with `dependency_graph.py --nominal --variable-width --samples 15`
with and without `--named-body`.
[Named samples](results/named-body-a77f75c.json).
[Range control](results/named-body-control-a77f75c.json).

## Compact failure feedback

The interpreter pilot deliberately changed the first expected checksum in
each batch. Both reply modes identified the same mismatch. The default
replied with all cases. `first_failure` returned the first case and its
index, skipping later invocations. Each row has 16 interleaved blocks at
`2810909`, including local JSON encoding and decoding.

| Workload | Full reply bytes / median (ms) | First failure bytes / median (ms) |
| --- | ---: | ---: |
| Single short | 155 / 0.031 | 185 / 0.041 |
| 32 short | 2,879 / 0.436 | 185 / 0.138 |
| 32 long | 2,874 / 1.333 | 185 / 0.185 |
| 32 heavy | 2,875 / 6.806 | 184 / 0.329 |

The compact option pays only when there are enough cases or observations
to suppress. These are first-case failures. A last-case failure saves
reply volume but still executes every case. The valid 32-case heavy
batch took 6.45 ms in the optimized interpreter, versus 16.96 ms to build
and run fresh or 1.51 ms to execute the prebuilt artifact. The independent
reference run exhausted fuel at the heavy size.
Reproduce with `interpreter.py --repair-feedback`.
[Raw samples](results/repair-feedback-2810909.json).

At these medians a native executable would repay its build cost on the
fourth execution of the unchanged heavy batch. The shorter batches
favor the persistent interpreter even compared with running a fresh
process for an already-built native executable. This estimates a
strategy for local tests on this fixture, including native process startup.

## Bounded function discovery

The session's `find` request searches qualified names by prefix and
returns at most 32 matches plus the total match count. The same name
index supports named edits and focused context and survives body-only
transactions.

| Functions | Check at startup | First search | Search after 17 edits | Response bytes after edits |
| ---: | ---: | ---: | ---: | ---: |
| 1,000 | 4.53 ms | 0.14 ms | 17.2 µs | 584 |
| 10,000 | 31.86 ms | 1.29 ms | 18.4 µs | 584 |
| 100,000 | 272.76 ms | 19.82 ms | 25.6 µs | 614 |

The first search includes indexing. Each profile supplies a single
cold and post-edit search measurement. The index remains live after
same-width edits, and the final interpreter probe validates the updated
project. [Raw samples](results/persistent-discovery.json).

```sh
python3 benchmarks/session/dependency_graph.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse --short HEAD)" --named-body \
  --functions 1000 10000 100000 --samples 17 --cpu 8 --output /tmp/discovery.json
```

## Interpreter and native crossover

The checksum sweep holds the kernel and Python oracle constant and
increases the number of loop iterations per batch. Twelve shuffled
blocks use CPU 8. Each native build compiles the same checksum and a
driver that checks every answer. Repeated builds have verified hashes.
The interpreter column uses an already-open optimized session.

| Total iterations | Persistent IR (ms) | Shared Cranelift build + run (ms) | LLVM build + run (ms) | Existing Cranelift executable (ms) |
| ---: | ---: | ---: | ---: | ---: |
| 8 | 0.061 | 13.81 | 38.18 | 1.34 |
| 4,096 | 1.00 | 15.10 | 73.15 | 1.33 |
| 16,384 | 4.02 | 16.28 | 78.25 | 1.38 |
| 65,536 | 13.65 | 15.80 | 74.38 | 1.43 |
| 262,144 | 52.98 | 16.17 | 74.55 | 1.73 |
| 524,288 | 114.57 | 17.26 | 79.90 | 2.18 |

The measured crossover for a fresh shared Cranelift build falls between
65,536 and 262,144 iterations. The comparable whole-LLVM crossover
falls between 262,144 and 524,288. Session startup added about 1 ms
on these sources. The reference CLI exhausted its fuel at the largest
batch, so its failed attempts are recorded and the Python oracle
validates the other routes. Loop shape and existing build artifacts
affect the crossover. [Raw timing samples](results/native-crossover.json).

```sh
python3 benchmarks/session/interpreter.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse --short HEAD)" --crossover \
  --cpu 8 --samples 12 --output /tmp/native-crossover.json
```
