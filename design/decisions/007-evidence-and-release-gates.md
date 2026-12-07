# ADR 007 · Safety-constrained end-to-end evaluation

Status: accepted for v0.

Measure task receipt to a validated optimized executable, including errors and retries. Report success by budget, wall time, resource totals, token counts, runtime, compile latency and memory separately. Compare matched algorithms and separately publish idiomatic lanes for Goose, Rust, C++, C, Zig and Segel. Tag guarantee differences and refuse to infer a universal advantage from weaker checks or failed-task censoring.

Runtime-only and generated-token-only scores help diagnose mechanisms but omit validation, compilation, and retry interactions. A scalar score can hide safety or tail failure regressions. Keep Pareto trade-offs visible and gate release goals independently.

Reopen thresholds after the preregistered variance pilot, before confirmatory data collection. Publish changes, versions, raw outcomes and uncertainty. [Benchmark methodology](../benchmarking.md), [roadmap](../roadmap.md).
