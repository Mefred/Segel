# ADR 028 · Numeric equality inside aggregates

Core 34 applies scalar equality recursively to fixed arrays and copyable
enums. A match requires equal tags and equal active payloads. For a record
payload compare each field, ignoring padding. Apply the same rules after
generic specialization. A future direct record equality operator should
use the field rule. Arrays of records and direct record comparisons still
have no surface operator.

Representation comparison made a value change equality when wrapped in
`Option`. For example, two signed zeros compared equal as scalars but
different as payloads. A NaN compared equal to itself inside an array.
Use `core::bit_cast::<u32>(x)` or `core::bit_cast::<u64>(y)` to compare
individual encodings deliberately. Tests and serialized values still
retain exact float bits.

The reference evaluator compares the active value tree. Shared IR emits
a loop over array indices and branches on matching discriminants before
extracting payloads. Comparisons stop at the first mismatch. A checked
projection requires no new native runtime helper. Keep compact comparisons
for arrays and enums without floats. The numeric path may cost more
than a byte comparison and introduces no relaxed arithmetic.

Memoize comparison costs by type and bound expansion to 1,024 nodes per
function. Count one node per visited type occurrence including repeated
payloads, without unrolling array lengths. The bound covers comparisons
requiring the numeric path. It prevents a small graph of reused nested
types from producing exponentially large code. Revisit shared comparator
functions if applications reach this limit.

[Conformance example](../../examples/float-equality.sg) exercises wide
and inline payloads, both precisions, self-comparison, tag differences,
signed zeros and explicit bit casts. Unoptimized LLVM exposed a collision
between a wide payload destination number and an inline temporary counter.
Give the two comparisons distinct LLVM names.
