# Checked-core conformance fixtures

These hand-authored JSON fixtures exercise the independent reference
evaluator without going through the source parser. They use core format 1,
which the evaluator accepts alongside the current checked-core format.
Each fixture has a function table and source-spanned expressions and
statements. Function index 0 is the entry.

| Fixture | What it checks |
| --- | --- |
| [`sum.json`](sum.json) | Function and loop execution |
| [`short-circuit.json`](short-circuit.json) | Conditional evaluation of operands |
| [`ordered-trap.json`](ordered-trap.json) | The first evaluated trap and its source span |
| [`diverges.json`](diverges.json) | Fuel exhaustion |
| [`recursive.json`](recursive.json) | Call-depth limits |

```sh
cargo test --locked -p segel-model
```

[Core format and execution semantics](../../design/language-specification.md) ·
[Reference evaluator](../../crates/segel-model/)
