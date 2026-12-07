# Segel

Segel is a native systems programming language designed to reduce the total time and compute an LLM needs to deliver a correct, optimized executable. It pairs a concise authoring surface with an explicit semantic core for checking, optimization, and independent validation. Segel source files use the `.sg` extension.

## Project status

The research baseline includes four complete workloads across Rust, Goose, C, C++, and Zig, with measured token counts from three tokenizers. The initial compiler checks and evaluates the single-module profile for scalars, fixed local arrays, and borrowed slice parameters and emits x86-64 Linux executables. See the [implementation log](PROGRESS.md) for supported features and validation evidence.

## Try the scalar profile

```sh
cargo run --locked -p segel -- check examples/sum.sg
cargo run --locked -p segel -- eval examples/sum.sg
cargo run --locked -p segel -- build examples/sum.sg -o /tmp/segel-sum
```

The example evaluates to 115. On x86-64 Linux with a system C toolchain, the native build creates a static executable that returns status 115. The reference evaluator runs checked scalar code in a bounded interpreter. Use `check --json file.sg` for byte-ranged diagnostics.

## Development

Install the Rust version specified in the workspace manifest or a newer stable release. From the repository root:

```sh
cargo test --workspace --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

## Design

- [Integrated architecture](design/architecture.md)
- [Authoring surface](design/surface-specification.md) and [semantic core](design/language-specification.md)
- [Benchmark protocol](design/benchmarking.md) and [whole-program tokenizer study](design/experiments/surface-study.md)
- [Implementation roadmap](design/roadmap.md) and [decision records](design/decisions/README.md)
