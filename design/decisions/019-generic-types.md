# ADR 019 · Nominal specializations and fallible vectors

Share the specialization queue with functions. Keys include the defining
module, declaration kind, name and ordered argument identities. Intern a
type before expanding its fields. This lets the existing layout resolver
reject an inline cycle and keeps accesses, destruction, and the native ABI
identical to equivalent hand-written types. The enum allocator is shared
with the prelude so nested applications cannot reuse an occupied slot.

Rigid checking starts after concrete closure. Opaque parameters occupy a
separate range of struct IDs. A rigid function referring to a concrete
type such as `Pair<i32, bool>` still uses the same ID as an ordinary
callee. Source names are for diagnostics. Session context skips ambiguous
spellings when different clients instantiate a library with identically
named private types. A body that mentions a generic type gets a full
check on replacement, even when the edit removes its last use.

Use an explicit literal such as `Cell::<i32> { item: 1 }` and construct
enum variants from the expected type. This keeps comparisons distinct
from type applications. The existing copy bound lets a vector use one
contiguous owner, scoped views and checked indexing. Elements requiring
destruction would need a verified initialized-prefix invariant and a
partial destruction protocol. Revisit when that protocol is available.

The [vector](../../stdlib/vector.sg) accepts an initial owner from a
fallible allocation. Growth doubles capacity or takes the requested
length, whichever is larger. It consumes and returns the same logical
collection. A failed operation sets a flag and preserves the previous
length, capacity and contents. The next successful operation clears it.
All fields remain public and operations assert the length invariant.
A status-bearing record avoids moving a nested owning struct through
an enum while that layout remains unsupported.

The [event example](../../stdlib/vector.sgproject) pushes two tagged
records, rejects a third under a 64-byte budget, and verifies both
surviving values. Differential tests also repeatedly move an owning
record and discard an owning variant under a four-byte budget. The
[paired normalizer comparison](../../benchmarks/application/README.md#generic-vector-comparison)
measures the cost of replacing a byte-specific implementation.
