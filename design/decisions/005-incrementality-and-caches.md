# ADR 005 · Immutable snapshots and honest invalidation

Status: accepted for v0.

Use immutable compilation snapshots and dependency fingerprints for relevant typed declarations, ABI layouts, and selected body facts. Use package objects for persistent reuse first and build deterministic artifacts under bounded parallelism. Record toolchain, linker, target, debug/source-map and provider provenance. A leaf edit may reuse an unaffected query but cannot reuse stale source maps or checked diagnostics.

Whole-program optimization simplifies context but increases invalidation. Node-level persistence and a daemon can lower warm latency but raise cold work, RSS, corruption and eviction complexity. Link latency can dominate the remaining edit path.

Reopen fine-grained storage or a resident daemon only when measured read/write/retention overhead is repaid and clean builds agree. Include adversarial cache keys and trust domains in validation. [Compilation performance](../compilation-performance.md), [roadmap](../roadmap.md).
