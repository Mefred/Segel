# Segel implementation log

## Design baseline

The initial research and the surface revision are recorded in [the design review](design/review.md). The checked-in historical corpus retains its original contents and tokenizer counts. Its Segel sources now use `.sg` consistently.

## Executable reference model

The Rust workspace separates shared core data types from their independent evaluator. Initial coverage includes scalar arithmetic, calls, short-circuiting, and loop control. The exhaustive byte tests compare 655,360 operations against Rust’s integer primitives, and five core fixture tests pass. The model consumes versioned core fixtures directly, without the eventual parser, type checker, optimizer or native code generator. See [core fixtures](fixtures/core/README.md) for the format and current scope.

## Scalar source frontend

The compiler accepts one `.sg` module in the scalar profile. It checks fixed-width integers, booleans and unit, explicit signatures, recursive calls, typed local inference, casts, checked and wrapping arithmetic, lexical visibility, mutability and return paths. It elaborates expression bodies, grouped locals, compound assignments and range loops to the reference core. The CLI exposes checking and reference execution, including source-ranged JSON check diagnostics.

Six frontend tests cover positive programs, 13 rejection cases, trap attribution and a bounded-depth regression. The full M1 and M2 gates remain open for aggregates, ownership, effects, contracts, package resolution and broader conformance.
