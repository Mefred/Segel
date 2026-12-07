# ADR 010 · Fixed array authoring

Status: implemented for local scalar arrays.

Use suffixes for integer literal types, an inferred local array length, one-time repeat operands, direct bounded iteration and structural equality. A copy loop holds a shared permission to the source. A mutable-element loop holds exclusive permission and supplies an iteration-scoped item. Repeated allocation, array duplication before iteration, implicit cross-width narrowing and equality on padding would defeat the expected data and safety guarantees. The core uses a bounded fill and compares logical elements.

In a matched histogram, the concise forms save 21.1–22.2% of source tokens across three vocabularies. Repetition and indexing reduce typing obligations on this task. Validation uses the reference evaluator and both native optimization modes. Runtime speed, generation success and author preferences require larger paired trials. [Authoring measurements](../../benchmarks/authoring/README.md). [Rust array forms](https://doc.rust-lang.org/reference/expressions/array-expr.html), [Goose loops](https://aardappel.github.io/goose/docs/reference.html#loops).

## Contextual scalar ranges

For a range with no concrete bound type, directly constrained index uses within its body choose the type before lowering. The checker observes declaration order and shadowing and propagates through direct local aliases. Integer literals adopt function parameter types. Values already typed at a concrete width still need checked casts to change type. This avoids implicit wrapping, mixed-width operation rules and call-specific conversion costs. The sum fixture eliminates one cast and saves three or four source tokens across the measured vocabularies. [Authoring results](../../benchmarks/authoring/README.md).

## Byte-string literals

Use the familiar `b"…"` spelling for fixed `u8` arrays. The escape set expresses every byte and the decoded length is known before storage is reserved. A compact checked initializer avoids a scalar expression per byte in the compiler. Native lowering uses immediate stores for short literals and a bounded copy from constant data for larger ones. A Unicode string type, concatenation and borrowed temporary literals have separate semantics. [Initializer pilot](../../benchmarks/bytes/README.md).
