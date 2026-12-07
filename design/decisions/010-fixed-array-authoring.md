# ADR 010 · Fixed array authoring

Status: implemented for local scalar arrays.

Use suffixes for integer literal types, an inferred local array length, one-time repeat operands, direct bounded iteration and structural equality. A copy loop holds a shared permission to the source. A mutable-element loop holds exclusive permission and supplies an iteration-scoped item. Repeated allocation, array duplication before iteration, implicit cross-width narrowing and equality on padding would defeat the expected data and safety guarantees. The core uses a bounded fill and compares logical elements.

In a matched histogram, the concise forms save 21.1–22.2% of source tokens across three vocabularies. Repetition and indexing reduce typing obligations on this task. Validation uses the reference evaluator and both native optimization modes. Runtime speed, generation success and author preferences require larger paired trials. [Authoring measurements](../../benchmarks/authoring/README.md). [Rust array forms](https://doc.rust-lang.org/reference/expressions/array-expr.html), [Goose loops](https://aardappel.github.io/goose/docs/reference.html#loops).
