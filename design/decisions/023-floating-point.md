# ADR 023 · Deterministic floating point

Core 30 adds copyable binary32 and binary64 values. Graphics workloads
need both compact coordinates and wider intermediate calculations.
[The geometry example](../../examples/float-geometry.sg) stores a pair of
`f32` coordinates in 8 bytes and computes a distance at that precision
before widening. A pair of `f64` coordinates would occupy 16 bytes.
Conversions between precisions are explicit so the point of rounding
is visible in source.

The checked model, IR interpreter, and JSON probes carry unsigned bit
patterns. They can distinguish signed zeros and preserve arbitrary NaN
payloads across storage and calls. Each native adapter uses floating-point
registers for scalar parameters and results. Within functions the adapters
reuse integer storage and bitcast operands for computation. All modules
using float operations go through verified shared IR, including default
builds. This keeps one implementation of conversion bounds across the
interpreter, optimizer, Cranelift and LLVM. The reference evaluator checks
the truncated mathematical integer independently.

Arithmetic and precision changes normalize NaNs to a single positive quiet
NaN per width. The native adapters emit an unordered comparison and select
after potentially NaN-producing operations. This costs extra instructions
when the backend cannot eliminate them. Leaving the payload to hardware
would let constant folding change observable results. Sign operations use
bit masks and preserve payloads. Existing array and enum equality compares
stored value representations, so its treatment of float fields differs
from scalar IEEE comparisons. Revisit aggregate equality before introducing
general record equality.

The [differential tests](../../crates/segel-native/tests/differential.rs)
exercise rounding, subnormals, signed zeros, exceptional arithmetic,
mixed calls and the first failing conversion. The geometry workload checks
correctness. It cannot establish throughput or end-to-end generation cost.
Before adopting relaxed arithmetic or a second lowering path, measure a
larger transform workload, including compiler latency, code size, execution
time and observed bit differences across all routes.
