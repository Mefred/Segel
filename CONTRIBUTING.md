# Contributing to Segel

Segel's development target is x86-64 Linux. Install Rust 1.97 or later with
`rustfmt` and `clippy`, a C toolchain with `cc`, and Clang for the LLVM feature.
The editor checks use Node.js and the Tree-sitter CLI pinned by the grammar's
npm lockfile.

## Build and validate

Run commands from the repository root unless noted.

```sh
cargo build --release --locked -p segel --features llvm
cargo fmt --all --check
cargo test --workspace --all-features --all-targets --locked
cargo clippy --workspace --all-features --all-targets --locked -- -D warnings

python3 -m unittest discover -s benchmarks/llm-devcost -p 'test_*.py'
python3 -m unittest discover -s benchmarks/construction -p 'test_*.py'
```

Keep a minimal example for a bug report, with the compiler revision, command,
expected behavior, and actual result or diagnostic. For semantic changes,
check the source compiler and independent evaluator alongside the affected IR
or native routes. For editor changes, run the [grammar checks](tree-sitter-segel/README.md).

## Document behavior and evidence

Use the [surface specification](design/surface-specification.md) and
[execution specification](design/language-specification.md) when changing the
language. Keep executable examples and command documentation synchronized.
For performance or model studies, record the workload, correctness oracle,
compiler and tool versions, configuration, and failed trials. Keep raw samples
with the experiment and state which comparisons share a setup.

[Engineering instructions](AGENTS.md) · [Benchmark protocol](design/benchmarking.md) ·
[Compiler architecture](design/compiler-architecture.md)
