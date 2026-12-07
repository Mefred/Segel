# ADR 013 · Finite inline copyable structs

Status **Implemented for the initial struct profile.**

Represent a struct as a finite nominal product of primitive values and other copyable structs. Check and freeze natural field offsets and array stride once per declaration set. Preserve written initializer order and copy semantics through nested projection, mutation, array or view access, and calls. Reuse the existing array-root borrow rules for projected writes and immutable view reads. The source and semantic construction frontends share struct checks.

Use inline stack and caller-provided storage in the initial native lowering. Pass an immutable struct argument by address across the compiler's internal call boundary and use a hidden destination for struct results. As soon as an array-derived struct becomes a value, take a snapshot before any later operand can mutate its source. A direct scalar field read loads the field after its bounds check. Copy initialized fields only. Generated executables require no dynamic allocation for these operations.

Consider a flattened register ABI for small products and caller result forwarding after profiling. Flattening can avoid copies but increases the operand and return interface and joins of aggregate values. Unrestricted register flattening increases compile work and register pressure on larger products. An external ABI, packed layouts, variant storage and move-only fields need separate observable guarantees. Revisit the private calling convention when matched workloads show repeated copy or call overhead. [Struct rules](../surface-specification.md#copyable-structs), [packet-table example](../../examples/packet-table.sg).
