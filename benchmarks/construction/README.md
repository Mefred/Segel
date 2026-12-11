# Semantic construction

`segel construct` accepts revisioned semantic edits over JSON Lines.
Clients can declare a function, inspect a typed hole and its visible
bindings, and fill it with a graph fragment or a Segel expression.
The checker validates each transaction. Closed snapshots can be
interpreted or compiled with `segel build-graph`.
[Protocol and data model](../../design/construction-specification.md)

## Refreshing an interpreter after a body edit

An initialized shared IR engine can refresh changed bodies when a graph
stays closed and its interfaces stay fixed. The replay alternates a
constant body edit and checks every result against the reference evaluator.

| Functions in graph | Whole-engine rebuild, median edit and test | Incremental refresh, median edit and test |
| ---: | ---: | ---: |
| 100 | 195 µs | 47 µs |
| 1,000 | 1,383 µs | 65 µs |
| 8,000 | 8,095 µs | 195 µs |

These are 31-edit measurements pinned to CPU 0. At 8,000 functions, the
refresh process used approximately 9 MiB more resident memory. The first
test in each process initializes the engine. Reopening a hole or changing
an interface can require rebuilding it.
[Rebuild control](results/interpreter-control-7a46dfd.json) · [Refresh samples](results/interpreter-f951eb3.json)

## Generation and validation

The model harness compares typed-hole, prefix-graph, and source
authoring of matched frame and saturation tasks. Scoped prompts give
each lane the same bindings. Depending on the lane, development uses
the checker or shared IR, followed by an independent native holdout.
Constrained output can exclude some invalid spellings while still
admitting wrong algorithms. See the [local fragment reports](results/) and
the [hosted graph and MCP measurements](../llm-devcost/opencode.md).

## Run the benchmark

```sh
cargo build --release --locked -p segel
python3 benchmarks/construction/interpreter.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse --short HEAD)" --samples 31 \
  --output /tmp/segel-construction-ir.json
```

The [mechanism harness](mechanisms.py) measures context queries and checked
edits. Its tokenizer inputs are documented in the
[tokenizer study](../../design/experiments/tokenizer-study.md).
The [native harness](native.py) compares verified source and snapshot builds,
and the [generation harness](run.py) can run scoped fragment trials or trusted
controls. [OpenCode project setup](../../docs/opencode-project.md)
