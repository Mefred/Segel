# ADR 027 · Exchanging initialized fields

A two-version undo history must keep its current owner alive while
taking an optional saved version. Consuming the record under
[ADR 024](024-consuming-field.md) would lose an owning sibling.
A general move out of a field would require tracking uninitialized
subobjects through branches and cleanup.

Use `core::replace_field(local.field, expression)`. Evaluate the
replacement before accessing the old value. On success exchange one
direct field without a call, trap or allocation between the read and
write. A `?` exit while evaluating the operand follows ordinary expression
cleanup. Earlier effects remain visible. Reject a moved record, a live
loan of the root, an immutable binding or an unauthorized sealed access.

Shared IR verifies both transfers in one instruction. It consumes the
incoming value, retains the live local and makes the old field a new
result of the exact field type. Lower packed copyable records through
ordinary value replacement. Snapshot wide results before overwriting
the slot. Use the same backend selection flag during body rechecking
as during clean compilation.

The [bounded history](../../stdlib/history.sg) has one always-live slot
and one tagged slot. Its storage cost is the layout of `T` and
`Option<T>` plus padding. Exchange does no heap allocation and never
copies the backing buffers. Moving aggregate descriptors can still cost
time proportional to their layout. The [example](../../stdlib/examples/history.sg)
checks recovery under a 30-byte heap budget. Tests also force propagation
before either of two transfers and between them with four i32 boxes.

Dynamic storage remains a separate gate. Keep the initialized count
inside a verified allocation descriptor, advance only after a successful
move into the next slot, and shorten before exposing a removed element.
Allocate replacement storage before draining the original. Prove cleanup
of both prefixes on every exit before admitting affine elements in vectors.
