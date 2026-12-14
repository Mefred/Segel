# ADR 016 · Typed storage and owner transfers

**Implemented** — Recoverable scoped typed storage, wide enum values, and
whole-value affine transfers, including boxes with initialized copyable contents.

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

Use one pointer for `Box<T>` and resolve its release size from the
verified pointee layout. A boxed slice keeps the one-word owner ABI by
storing its length in an eight-byte allocation header. The prefix stays
outside the checked slice, remains inaccessible to source, and is
charged by both the allocation limit and the project budget. This
avoids carrying a second word across all calls. Empty boxed slices
still allocate the header. Ordinary scoped buffers and single-value
boxes continue to use the payload directly. The verifier tracks live allocations, owned SSA
temporaries, and definite initialization of owner slots through control
flow. Each normal exit transfers or destroys each live owner exactly once.
The initializer runs before allocation, which avoids exposing a partly
initialized owner upon early exit. Existing allocator entry points also
handle boxes. The native adapter adds no separate allocation service.

A lexical box loan projects the same pointer and length slice
representation already used by slice parameters. Its lifetime marker is
checked by the verifier and emits no native release. Each derived view
or address retains its checked origin. Ownership changes require the
absence of any live loan at the operation, including at branch merges.

Segel uses the familiar single-value box and reverse lexical cleanup
conventions. Moving the owner across a call passes its pointer. Aggregate
contents use the same copy, alignment, and tag rules as scoped typed storage.
[Rust Box](https://doc.rust-lang.org/std/boxed/struct.Box.html)
· [Rust destructor scopes](https://doc.rust-lang.org/reference/destructors.html#drop-scopes).

Inline enums can carry a box in either tag. Checking makes the enum
affine, and shared IR explicitly consumes it on projection or emits
a cleanup for an ignored arm. The adapters use the existing tag and
one-word payload ABI. Destruction dispatches on the active tag. Struct
destruction will also need to follow initialized fields in reverse order.
Equality and implicit copies remain restricted to copyable values.

Persistent borrow lifetimes, partially initialized allocation, in-place resizing,
and user-defined destruction each introduce new obligations. Consider them
separately after tests cover moves, branch joins, projection, allocation
failure, propagation, and mixed-backend transfer. Compare reference and
native results and validate the allocation ledger with forced failures.
