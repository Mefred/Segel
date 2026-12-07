# Segel implementation log

## Design baseline

The initial research and the surface revision are recorded in [the design review](design/review.md). The checked-in historical corpus retains its original contents and tokenizer counts. Its Segel sources now use `.sg` consistently.

## Executable reference model

The Rust workspace separates shared core data types from their independent evaluator. Initial coverage includes scalar arithmetic, calls, short-circuiting, and loop control. The exhaustive byte tests compare 655,360 operations against Rust’s integer primitives, and five core fixture tests pass. The model consumes versioned core fixtures directly, without the eventual parser, type checker, optimizer or native code generator. See [core fixtures](fixtures/core/README.md) for the format and current scope.

## Scalar source frontend

The compiler accepts one `.sg` module in the scalar profile. It checks fixed-width integers, booleans and unit, explicit signatures, recursive calls, typed local inference, casts, checked and wrapping arithmetic, lexical visibility, mutability and return paths. It elaborates expression bodies, grouped locals, compound assignments and range loops to the reference core. The CLI exposes checking and reference execution, including source-ranged JSON check diagnostics.

Six frontend tests cover positive programs, 13 rejection cases, trap attribution and a bounded-depth regression. The full M1 and M2 gates remain open for aggregates, ownership, effects, contracts, package resolution and broader conformance.

## Native scalar path

`segel build file.sg -o program` produces a static x86-64 Linux ELF through Cranelift 0.138.1 and the system C compiler driver as assembler/linker. `--no-opt` selects the control backend profile. Both profiles are checked before code generation and preserve trap kind and source byte span. The native adapter is private to this profile and a failed build leaves an existing destination in place.

Validated both profiles against the reference model for scalar control flow, calls, first-trap behavior and 1,200 deterministic arithmetic cases. The example ELF has no dynamic section, an NX stack, and exits with status 115. This is a vertical slice of M3a. The 10,000-program gate and aggregate, ownership and package work are still open.

## Scalar contracts and resource limits

The checker accepts total scalar `requires` and `ensures` clauses. It evaluates preconditions on entry and postconditions on explicit and implicit normal returns. The model and optimized and unoptimized binaries agree on clause trap sites. Combined expression and function recursion in the bounded model now yields a resource diagnostic instead of consuming unbounded Rust stack.

## Fixed local arrays

The source frontend, reference evaluator and native backend support fixed local arrays of scalar elements, including empty arrays, checked indexing, statically known lengths and compound element assignment. The native backend bounds-checks before address calculation and before evaluating the right-hand side of a write. Array slots are stack-resident in native code, with a checked 64 KiB per-function array storage limit. Differential tests exercise empty bounds, overflowing updates and trap precedence. [Histogram example](examples/histogram.sg).

## Single-transfer guards

The parser accepts one unbraced `return`, `continue`, or `break` after a parenthesized `if` condition and uses the existing checked branch representation. Braces are required for conditional `else` branches and other bodies. Reference and native differential tests cover early returns, skipped traps, loop latches and the invalid structural forms. Two complete authored examples saved two source tokens per guard across each measured tokenizer.

## Scalar benchmark pilot

An independent checksum oracle verified Segel, Rust, Goose, C, C++ and Zig executables plus handwritten LLVM and QBE controls. The initial Segel build median was 8.46 ms and executable median was 19.72 ms for this single workload. The linked binary exposed a redundant overflow guard on the range induction latch. The [pilot measurements](benchmarks/scalar/README.md) retain raw samples, commands, toolchains and comparison limits.

## Range latch proof

A counted-loop latch increments only when its immutable index is below the cached, representable bound. The frontend now emits the equivalent nontrapping increment for that internal operation. Signed and unsigned endpoint fixtures match the model in both native modes. The checksum benchmark's entry function shrank from 132 to 88 bytes. Paired execution medians were effectively unchanged. [Range proof measurements](benchmarks/scalar/README.md#range-latch-follow-up).

## Checked slice parameters

Shared and mutable slice parameters now borrow fixed local arrays, with typed forwarding and explicit reborrows. The checker rejects incompatible temporary loans throughout the enclosing expression and checks both operand order and indexed destination reservations. Native calls pass a base and a length and check dynamic indices before constructing addresses. The original core-form mask-and-sum corpus program now passes the independent model and both native profiles. Stored or returned references, named local loans and host capabilities remain outside this implementation slice.

## Bounded view iteration

The frontend lowers copy iteration and exclusive per-element iteration over slice parameters to cached-length counted loops. An exclusive loop suspends the original view, and a shared loop disallows extending mutation authority through the source. An iteration reference cannot escape its body. Both the original core and surface mask-and-sum corpus programs now pass the reference and both native profiles.

## Versioned compiler session

`segel session` provides validated in-memory edit transactions, structured diagnostics and function symbols with UTF-8 byte ranges. It rejects stale revisions and malformed or mismatched ranges without changing the document. Hot checks reuse the validated snapshot. On the generated 1,001-function pilot, fresh checks took 1.515 ms median and cached checks took 0.027 ms median. Checked edits still rechecked the whole document and took 0.742 ms median. [Session protocol](design/llm-integration.md#implemented-local-session-protocol), [raw measurements](benchmarks/session/README.md).

## Fixed array authoring

Local fixed arrays accept inferred lengths, repeat initializers and typed integer literals. Direct fixed-array iteration holds shared or exclusive permissions according to the loop form, and same-shape arrays of scalar elements support structural equality. Native repeat initialization evaluates its operand once and fills using a bounded loop. The paired histogram saves 21.1–22.2% of authored tokens on three vocabularies. [Authoring measurements](benchmarks/authoring/README.md).

## Contextual range inference

Free integer bounds infer an induction type from compatible uses, including typed calls, arithmetic contexts and array indices. Typed bounds retain priority. Conflicts diagnose the competing types, and the checker preserves explicit checked conversions between concrete integers. The sum example now passes its range index to `square` directly. [Authoring measurements](benchmarks/authoring/README.md).

## Contextual enums

Nominal enums and concrete prelude Option and Result applications can carry one scalar or payloadless enum. Context drives nested dotted constructors such as `.Err(.BadTag)`. Nullary constructors may omit parentheses. The interpreter and native profiles check the same frame program with both qualified and contextual spellings. The contextual form saves 17 tokens in each measured vocabulary. [Layout decision](design/decisions/011-nominal-enum-slice.md).

## Nominal pattern matching

Statement and value matches select one exhaustive enum arm and bind its scalar or payloadless-enum payload. The checker rejects duplicates, missing cases, incorrect payload shapes and qualifications for another enum. The native and reference tests cover nested error matches and confirm that only the selected arm runs.

## Result propagation

Postfix `?` unwraps a prelude `Result` on success and returns its error when the enclosing function has the same error type. Errors skip subsequent operands and go through the ordinary postcondition path. The [frame decoder](examples/frame.sg) passes the reference evaluator and both native profiles and uses 27.0–28.1% fewer source tokens than its explicit-match counterpart. The checked interchange advances to version 2 and the evaluator continues to read the original version 1 fixtures. [Implementation decision](design/decisions/011-nominal-enum-slice.md).
