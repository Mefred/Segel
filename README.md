# Segel

Segel is a native systems programming language designed to reduce the total time and compute an LLM needs to deliver a correct, optimized executable. It pairs a concise authoring surface with an explicit semantic core for checking, optimization, and independent validation. Segel source files use the `.sg` extension.

## Project status

The research baseline includes four complete workloads across Rust, Goose, C, C++, and Zig, with measured token counts from three tokenizers. Compiler development is in its early stages. See the [implementation log](PROGRESS.md) for supported features and validation evidence.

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
