# ADR 024 · Consuming a single-owner record

A sealed wrapper around a growable buffer needs to hand that buffer back
to its own library for resizing. Copying the bytes to another allocation
would defeat adoption and could exhaust an otherwise sufficient budget.
Unrestricted field moves would need a partial initialization map for every
join, loop and cleanup path.

Use `core::take_field(record.owner)` when one direct field requires
destruction and all siblings are copyable. Consume the entire local.
Observe any sibling values before the transfer. Require the same module
permission as a field write and reject every live loan of the local.
Ordinary field projections keep their original behavior.

Lower to a move followed by an extraction. The IR verifier checks sibling
types and consumes the source register on an owning extraction. A second
extraction cannot create a duplicate owner. No runtime bitmap or new ABI
is needed. The differential test repeats transfers with only 12 bytes
for a four-byte payload and its header. It includes propagation during
argument evaluation, explicit return and a mixed native call.

Revisit general destructuring when more than one field needs destruction.
This operation alone cannot justify reading a partially initialized slot
or storing an owner in zero-filled array storage.
