# ADR 004 · Checked CFG, scalar SSA and provisional Cranelift

Status: accepted pipeline, provisional backend.

Implement the initial compiler in Rust. Preserve source guarantees in checked CFG before a bounded scalar SSA pipeline. Start with x86-64 Linux ELF and native Cranelift object emission plus a trusted platform linker. Use one production backend and a separate reference evaluator. Compare QBE, LLVM, C emission, and direct lowering as mechanism controls or future alternatives.

C emission delegates optimization and portability but adds another compiler stage and semantic translation. LLVM can improve hot code and targeting at a possible latency and footprint cost. QBE is smaller but has a different target, vector and integration trade-off. Bespoke lowering maximizes pipeline control but must earn its correctness and maintenance burden. External results support these hypotheses under other languages and configurations only.

Reopen at M4 using identical checked kernels, explicit behavior and measured runtime/build envelopes. Prove target-specific alias, bounds, arithmetic and alignment preconditions for each emitted promise. [Compiler architecture](../compiler-architecture.md), [roadmap](../roadmap.md).
