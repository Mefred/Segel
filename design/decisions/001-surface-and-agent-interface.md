# ADR 001 · Authoring surface, semantic core and versioned tools

Status: accepted for the v0 text profile. [ADR 012](012-semantic-construction.md) reopens canonical authoring storage in the experimental profile.

Use one canonical text source with braces and semicolons, typed function boundaries and local inference. Give authors a separate surface with expression bodies, value matches, typed propagation, compound/bitwise operators, checked casts, grouped imports and locals, bounded loops, and contextual shorthand. Elaborate to the smaller semantic core with explicit evaluation, calls, traps and permissions. Expose grammar metadata, structured diagnostics and snapshot-scoped edits as derived interfaces. Validate each edit using the source semantics.

The complete four-program corpus saved 32.2–33.7% of source tokens across three encoders. The earlier offside pilot saved about 9% on six smaller snapshots and abbreviation saved zero tokens. Making core notation canonical would add repeated generation and review work. AST-first syntax or unconstrained macros could provide compression but impose tooling, evaluator and provenance costs. Named reductions and bulk operations preserve a shared scalar semantics while supporting testing of hand-written, fused and optimized variants.

Reopen surface features based on valid task completion, model retries, tokens, context hydration, checking overhead and effect on the lowerings. In particular, continue comparing mutable-element and indexed loops on larger workloads before generalizing iteration or pointer APIs. Grammar masking is optional per model interface. [Syntax](../syntax.md), [formal surface](../surface-specification.md), [whole-program study](../experiments/surface-study.md).
