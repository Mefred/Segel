# ADR 005 · Immutable snapshots and honest invalidation

Status: accepted for v0.

Use immutable compilation snapshots and dependency fingerprints for relevant typed declarations, ABI layouts, and selected body facts. Use package objects for persistent reuse first and build deterministic artifacts under bounded parallelism. Record toolchain, linker, target, debug/source-map and provider provenance. A leaf edit may reuse an unaffected query but cannot reuse stale source maps or checked diagnostics.

Whole-program optimization simplifies context but increases invalidation. Node-level persistence and a daemon can lower warm latency but raise cold work, RSS, corruption and eviction complexity. Link latency can dominate the remaining edit path.

Reopen fine-grained storage or a resident daemon only when measured read/write/retention overhead is repaid and clean builds agree. Include adversarial cache keys and trust domains in validation. [Compilation performance](../compilation-performance.md), [roadmap](../roadmap.md).


## Implemented scalar session checks

The source session first decides whether each edit fits within a known
function body and preserves existing source offsets. The frontend parses
and checks each candidate function against the checked revision's signatures
and imported call bindings. It publishes all replacements together after
every candidate checks. Existing interpreters verify and replace just those
IR bodies. Unchanged call sites resolve by the existing function indices.
A change to the function's bounds or interface uses the full project checker.

This first path covers scalar projects without nominal types or host
capabilities. Restricting it to span-preserving edits avoids scanning all
checked bodies to rebase locations. Once reference spans are independent of
absolute file offsets, repeat the dependency-graph pilot for length-changing
edits and broaden the incremental eligibility.
