# Verified Segel corpus

This dataset contains 24 training records and three separate evaluation
records. Training includes source programs, rejected programs paired with
repairs, and a typed construction trace. The evaluation files originate in
the public repository. Their exposure during model pretraining is unknown.

| File | Records | Contents |
| --- | ---: | --- |
| [`train.jsonl`](train.jsonl) | 10 | Verified programs, diagnostics, corrections, and a typed hole transaction |
| [`train-glm-systems.jsonl`](train-glm-systems.jsonl) | 3 | Independently checked model examples for allocation, disjoint views, and contextual enums |
| [`train-systems-repairs.jsonl`](train-systems-repairs.jsonl) | 11 | Diagnostic and repair pairs for integer conversions, shadowing, conditional values, borrowing, moves, contracts, enum construction and matching, release, and endian access |
| [`evaluation.jsonl`](evaluation.jsonl) | 3 | Separate reference programs and an array-length repair |

The trusted exporter checks stable diagnostic codes and verifies repaired
programs against the independent evaluator, both IR interpreter modes,
established Cranelift, shared Cranelift, and LLVM. The systems repair split
also supplies independently specified expected results. Generated training
records retain rejected candidates and their diagnostics. Native model
holdouts from the benchmark remain in their own experimental reports.

## Reproduce the trusted splits

```sh
cargo build --release --locked -p segel --features llvm
python3 benchmarks/llm-devcost/corpus.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse --short HEAD)" --systems-repairs \
  --out /tmp/segel-corpus
```

The manifests pin the compiler hash and split digests. The
[model generator](../generate_corpus.py) and [recorded validation](../results/glm-53-flash-corpus.json)
describe the hosted training extension.
[Seed manifest](manifest.json) · [Systems repair manifest](systems-repair-verification.json)
