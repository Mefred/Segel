# ADR 016 · Typed storage and owner transfers

**Implemented** — Recoverable scoped typed storage, wide enum values, and
whole-value affine transfers.
Transferable owners remain a separate implementation gate.

Reuse the checked slice layout for an allocation of integers, booleans, or
zero-initializable copyable structs and enums. Its stride includes padding. The
lowering checks the element count against the byte limit divided by stride,
then uses the exact byte count for allocation and release. The view retains
the element count. A scope owns the allocation and loans borrow from that
owner. The checked IR tracks the allocation through loans and projections
and requires release at every normal exit. Zero initialization avoids a
partially initialized state in this profile. The optional failure block
receives no owner. The verifier distinguishes that edge from success. An
explicit initializer runs once inside the successful scope and uses a
checked fill loop. This adds no new IR operation or runtime entry point.

Use fixed-size tagged storage for wide copyable variants. Shared native
adapters use immutable argument snapshots and caller-owned return slots.
These choices retain the established small-enum representation and avoid
heap allocation for value construction. Giving each variant a heap-allocated
payload would make copying, allocation failure, and resource accounting
observable on operations that currently produce plain values.

The next ownership increment should give an owning value a unique checked
identity and keep borrowed views as scoped projections. Initially, restrict
transfer to whole values with definite initialization at control-flow joins.
Each normal exit must transfer or destroy each live owner exactly once.
Treat allocation failure as an explicit outcome before introducing an
owner into the live set. When owners enter structs and enums, destruction
must follow initialized fields and the active tag. Equality and implicit
copies remain restricted to copyable values. Keep ownership and cleanup in
shared IR, then use the same native ABI across backend partitions.

Persistent borrow lifetimes, partially initialized allocation, resizing,
and user-defined destruction each introduce new obligations. Consider them
separately after tests cover moves, branch joins, projection, allocation
failure, propagation, and mixed-backend transfer. Compare reference and
native results and validate the allocation ledger with forced failures.
