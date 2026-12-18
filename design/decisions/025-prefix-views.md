# ADR 025 · Checked prefix views

A sealed record can publish a logical slice with `view(mut data[..used])`.
The storage and length are direct fields of type `Box<[T]>` and `usize`.
Omit `mut` to expose only shared loans. The defining module retains direct
storage access. External code can inspect metadata, borrow the prefix
and replace an entire owner. It cannot forge a length or borrow spare
capacity. An enclosing seal still controls exclusive access through its
fields, so a string can safely contain a mutable vector.

The checker expands a binding into a hidden box loan followed by a
checked reborrow. Length is sampled once. A bad internal length traps
before any body operation. The two scopes reuse the existing model,
cleanup, verifier and pointer-plus-length ABI. Access through two paths
to the same box follows the ordinary alias checks. Specialization and
body rechecking preserve projection indices and defining scope.

[Earlier one-shot tasks](../../benchmarks/llm-devcost/README.md#fresh-borrowed-slice-tasks-at-ebe166d)
exposed a need for last-element queries and indexing. Use slice operations
that work on ordinary buffers and vector subranges. A named loan makes
its lifetime visible and lets a loop reuse one range check. Direct
owner indexing and implicit method borrowing would require a rule for
temporary loans and evaluation order. Revisit after collecting new
application workloads.

The vector caches capacity for constant-time queries. Reserve takes an
additional count and grows geometrically. Growth holds old and new
storage simultaneously. Failed updates preserve all elements and set
`failed`. Truncation keeps storage and does no clearing. Only initialized
copyable types are accepted. [Application measurements](../../benchmarks/application/README.md#sealed-vector-comparison)
record the cost of the library change.
