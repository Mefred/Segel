# Architecture decision records

The records give the rationale, alternatives, evidence, and revisit
conditions for design decisions. For implemented behavior, see the
[compiler architecture](../compiler-architecture.md) and the
[language reference](../../docs/llm-reference.md).

| Record | Scope |
| --- | --- |
| [001](001-surface-and-agent-interface.md) | Authoring surface, semantic core, and versioned tools |
| [002](002-ownership-and-storage.md) | Ownership, local borrowing, and storage |
| [003](003-effects-authority-and-traces.md) | Effects, capabilities, and ordered observations |
| [004](004-compiler-pipeline-and-backend.md) | Compiler representations and backend selection |
| [005](005-incrementality-and-caches.md) | Snapshots, dependency tracking, and invalidation |
| [006](006-runtime-and-parallelism.md) | Runtime, host adapters, and parallelism |
| [007](007-evidence-and-release-gates.md) | Correctness and evidence for releases |
| [008](008-initial-native-profile.md) | Native target and build profiles |
| [009](009-single-transfer-guards.md) | Single-transfer conditional guards |
| [010](010-fixed-array-authoring.md) | Fixed-array authoring forms |
| [011](011-nominal-enum-slice.md) | Nominal enums and slices |
| [012](012-semantic-construction.md) | Semantic construction experiments |
| [013](013-copyable-structs.md) | Inline copyable structs |
| [014](014-local-projects.md) | Local projects and explicit imports |
| [015](015-scoped-generation-and-validation.md) | Scoped obligations and independent validation |
| [016](016-typed-storage-and-owner-transfers.md) | Typed allocation, wide copyable storage, and the transferable ownership gate |
| [017](017-receiver-calls.md) | Lexical receiver calls and cleanup of pending operands |
| [018](018-generic-functions.md) | Explicit generic functions, rigid checking and concrete specialization |
| [019](019-generic-types.md) | Nominal specializations and fallible vectors |
| [020](020-updating-methods.md) | Value-preserving updates through explicit mutable receivers |
| [021](021-nested-enum-ownership.md) | Verified destruction of nested active payloads |
| [022](022-sealed-strings.md) | Module-controlled records and owned UTF-8 |
| [023](023-floating-point.md) | Deterministic floating point and checked conversions |
| [024](024-consuming-field.md) | Consuming a single-owner record |
| [025](025-prefix-views.md) | Checked logical slice views on sealed records |
| [026](026-borrowed-text.md) | Nominal shared loans and checked UTF-8 boundaries |
| [027](027-field-exchange.md) | Field exchange and bounded storage of owners |
| [028](028-aggregate-equality.md) | Recursive numeric equality for floating aggregates |
| [029](029-nan-observations.md) | Canonical NaNs at observable boundaries |
