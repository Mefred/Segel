# Segel implementation log

## Design baseline

The initial research and the surface revision are recorded in [the design review](design/review.md). The checked-in historical corpus retains its original contents and tokenizer counts. Its Segel sources now use `.sg` consistently.

## Executable reference model

The Rust workspace separates shared core data types from their independent evaluator. Initial coverage includes scalar arithmetic, calls, short-circuiting, and loop control. The exhaustive byte tests compare 655,360 operations against Rust’s integer primitives, and five core fixture tests pass. The model consumes versioned core fixtures directly, without the eventual parser, type checker, optimizer or native code generator. See [core fixtures](fixtures/core/README.md) for the format and current scope.
