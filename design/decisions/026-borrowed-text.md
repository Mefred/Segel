# ADR 026 · Borrowed UTF-8

Use a shared loan of a sealed owner as the nominal text type. The
[standard string module](../../stdlib/string.sg) validates at construction
and maintains the invariant on every edit. A module declaring its own
`view(utf8 field)` makes the same promise for its own distinct type.
The compiler checks storage shape, identity, permissions and boundaries.
It cannot prove the declaring module implements a correct validator.

A full loan costs one checked prefix projection. A typed subrange inspects
at most two bytes in addition to ordinary bounds checks. A continuation
byte cannot begin or end a scalar-aligned slice of well-formed UTF-8.
Check even empty interior ranges. Explicit typing preserves existing
byte subslicing, including the ability to split a scalar for byte I/O.
A caller wanting recovery can test `valid_range` first.

The parameter records the declaring type in checked core 32. Execution
uses the shared byte slice ABI. The verifier checks the parameter shape
and ordinary memory permissions. Nominal provenance is a frontend
guarantee, erased for storage and internal calls. Raw interpreter probes
must enter through a checked wrapper. There is no new runtime text object,
hidden copy, implicit scan on a call or returned reference.

A separate fat descriptor carrying a scalar count would increase call
width and require scanning every subrange. Keep the count on owners and
let borrowed clients request a linear count. Simple search needs constant
auxiliary storage and has quadratic worst-case time on repeated prefixes.
Reconsider indexing or a different search algorithm with application data.
Grapheme segmentation and normalization require separate Unicode policies.
