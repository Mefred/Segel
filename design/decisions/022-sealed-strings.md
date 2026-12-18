# ADR 022 · Sealed records and owned UTF-8

Protect a representation invariant by limiting construction and field
mutation to the declaring module. A `sealed` record is affine, so generic
copies and zero-filled storage cannot synthesize values. Shared reads,
loans, whole moves and replacement by another valid value stay available.
The checker applies this rule at each projection on writable paths and at
struct literals. Generic bodies use the defining scope. Incremental body
checks retain the original module identities. The rule adds no runtime
tag and gives no confidentiality guarantee. The defining module remains
responsible for its invariant.

An ordinary public record would allow changing the byte length or
introducing invalid bytes through a mutable loan. Making every field
private would require another mechanism for short-lived buffer reads.
Shared reads let the [string library](../../stdlib/string.sg) provide
validated text without introducing a second heap layout or allocator.

Only the prefix ending at `buffer.used` is text. Validation consumes a
vector without copying its backing bytes and returns it intact on error.
Copying from a borrowed slice validates before requesting storage.
Append validates only the new suffix. Scalar insertion encodes into four
stack bytes. Growth reserves the larger of twice the capacity and the
required byte count. An unsuccessful update changes only the error field.
A subsequent successful update clears that field. The module counts
Unicode scalar values. It performs no normalization or grapheme analysis.

A loan of the prefix remains valid because the owning value cannot be
replaced during the loan. The loan has ordinary shared byte-slice type.
A subslice at arbitrary byte offsets can split a scalar. A future
dedicated borrowed text type needs checked boundary operations and
validation at external entry points.

The [string exercise](../../stdlib/string.sgproject) uses a 31-byte budget
to test growth, failure, retry, NUL, non-BMP encoding, a surrogate and an
incomplete suffix. Another differential case returns a rejected vector,
completes its last scalar and adopts it without room for a second live
buffer. The [normalizer comparison](../../benchmarks/application/README.md#owned-string-comparison)
measures adoption and output windowing together.
