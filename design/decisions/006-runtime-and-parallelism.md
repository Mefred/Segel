# ADR 006 · Freestanding core, explicit host adapters and staged parallelism

Status: accepted for v0.

Core operations require no ambient authority, general allocator or scheduler. Host startup explicitly supplies affine grants and adapters handle I/O and later fallible storage. Trap without language unwinding. Keep allocations and observable close or flush behavior visible. Keep the first language sequential, then test scoped jobs with owned inputs and results before shared mutable memory or automatic bulk parallelism.

Ambient standard library services shorten examples but increase authority and hidden dependencies. Universal worker copying, shared-memory tasks, and region moves each have distinct bandwidth, scheduling and lifetime costs. Small, sectioned runtime linkage is supported by an isolated ELF probe, not yet a Segel binary measurement.

Reopen new host APIs when they have an explicit grant and failure model. Admit concurrent operations after defining joins, failure order, transport, memory and numerical semantics. [Runtime](../runtime-and-standard-library.md), [execution](../execution-performance.md).
