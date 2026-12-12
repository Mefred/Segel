# Matched binary decoder maintenance

Five tasks change an existing two-module decoder from a little-endian
unsigned word to a new protocol. Each task changes both the wire-format
function and its caller. The cases check both functions directly.
The five changes cover network byte order, a signed sensor value, base-128
groups, a tagged counter, and packed decimal. Each block uses 16 visible
input pairs and 48 separate native holdout pairs from a Python oracle.

## Replayed validation and repair

A deterministic replay supplies the same two edits to every lane. The
first candidate compiles and its visible tests identify an incorrect
decoder result. The second passes visible validation and an optimized
native holdout. Before the timer, each lane checks the original decoder.
The Rust incremental lane retains its `rustc` cache from that check.
The Segel session retains its checked project and IR interpreter, fetches
the two named bodies, and applies a single versioned transaction across
both files before each visible test.

The primary table uses direct processes for the trusted development
fixtures, with bounds on execution. The final native holdout uses a
fresh isolated build in every lane. There are 30 shuffled paired blocks
across five task types and six input seeds, pinned to logical CPU 8.
Every lane caught the failed edit and passed every corrected holdout.

| Workflow | Initial check | Two edit and feedback cycles | Native holdout | Total after setup |
| --- | ---: | ---: | ---: | ---: |
| Rust, fresh build | 67.24 ms | 134.78 ms | 81.20 ms | 216.66 ms |
| Rust, incremental build | 75.37 ms | 140.88 ms | 82.79 ms | 225.05 ms |
| Segel, fresh shared Cranelift build | 21.16 ms | 39.82 ms | 26.89 ms | 67.11 ms |
| Segel, persistent project session | 1.65 ms | 0.78 ms | 27.76 ms | 28.51 ms |

Columns are medians over blocks. The total column is the median of
per-block totals. After setup, the persistent Segel session was faster
in all 30 pairs against incremental Rust and reduced the median time
for the scripted repair and native validation by 87%. The result
includes context queries, edits, error feedback, and native validation.
It measures local development work under fixed edits. The fixture is
small, and it supplies no estimate of model inference or sustained
executable throughput. A second run keeps the native development
stages inside Bubblewrap and shows the same ordering.
[Direct development samples](results/project-validation-direct.json) ·
[Isolated development samples](results/project-validation-isolated.json)

```sh
cargo build --release --locked -p segel
python3 benchmarks/llm-devcost/maintenance_replay.py --segel target/release/segel \
  --repeats 6 --cpu 8 --direct-trusted --out /tmp/segel-maintenance-replay.json
```

## Hosted comparison

The tool-denied OpenCode run compares full module source in Rust and
Segel, structured Rust bodies, and Segel statement-only edits backed by
a checked project session. Each trial gets the same task and visible
cases for its block. Prompts expose the two modules or the two retrieved
functions, with fixed signatures. The runner performs the requested
edits and validation externally and never mounts the holdout or trusted
implementation in OpenCode. The Rust and Segel source lanes use native
feedback. The structured Rust lane also uses native feedback. The Segel
statement lane batches named calls through persistent IR and compiles
only after passing the visible tests.

The full configuration plans 20 paired task repetitions per lane. It
checkpoints each completed trial. An explicit provider rate limit pauses
the run and records the earliest resume time. The runner stops after
two consecutive timeouts or on another provider failure. Resume keeps
all recorded attempts and skips completed trials. An interrupted trial
without final provider usage is restarted and its elapsed time is
recorded separately.

Use the provider configuration from [OpenCode setup](opencode.md#reproduction).
The checkpoint path is local and can be used by a process outside Codex.

```sh
nohup python3 benchmarks/llm-devcost/project_maintenance.py \
  --segel target/release/segel --opencode "$(command -v opencode)" \
  --out /tmp/segel-maintenance.json > /tmp/segel-maintenance.log 2>&1 &

python3 benchmarks/llm-devcost/maintenance_summary.py /tmp/segel-maintenance.json
```

Use the same arguments plus `--resume` after a stop. The summary counts
failed trials, reports paired completion, and estimates uncertainty by
resampling task types when there are at least two. Reported token
reductions with incomplete usage remain descriptive. The isolated
model settings and prompts are part of the measurement. The hosted
comparison and the scripted validation comparison measure different
costs. A native runtime comparison needs a separate sustained workload.
