# ADR 018 · Explicit generic functions

Bind type parameters only in type positions. `T` permits moves and
`T: copy` permits duplication. These two cases cover forwarding affine
owners and allocating, reading and transferring copyable elements. A
general trait solver and implicit call inference would require more
dependency tracking and more complex ambiguity diagnostics. Revisit
inference if explicit arguments prove costly in matched authoring trials.

The frontend records each template's token range and defining module.
A bounded work queue deduplicates concrete calls by declaration and type
identity. A second queue validates every declaration using fresh opaque
types with exactly the promised copy permission. These types have no
source constructor. This catches invalid assumptions even if all current
callers happen to use integers. Closing the concrete queue first lets
the checker remove all validation-only functions and layouts without
remapping a single runtime ID. All bodies must pass before a program
can run. No dictionary, new ABI, or serialized core operation is needed.

This trades repeated parsing of a bounded token range for reuse of the
ordinary type checker, borrow checks, evaluator and both native backends.
An instance is checked in its defining scope with the caller's nominal
type IDs. Each distinct specialization may cost native code size. Existing
reachability pruning still applies. Revisit a shared parsed template if
checking larger generic projects becomes a measured bottleneck.

## Two storage element types

[Raw samples](../../benchmarks/application/generic-storage.json) include
sources, hashes, platform, per-process times and maximum RSS. The script
generates equivalent two-module projects by placing Point in storage for
both versions, then expanding reserve manually for Point and u16 in the
controls. A 48-byte live budget permits 16 + 32 bytes for the two Point
allocations and rejects 12 + 38 bytes for the words. The smaller retry
must preserve 42 and the new tail must be zeroed.

| Release compiler and source | Source bytes | GNU size text | Build ms | Run µs |
| --- | ---: | ---: | ---: | ---: |
| 40412fc, expanded | 2,566 | 2,305 | 9.45 | 172 |
| Current, expanded | 2,566 | 2,305 | 9.45 | 170 |
| Current, generic | 1,831 | 2,305 | 9.42 | 171 |

Medians include startup. Both release compilers had LLVM enabled.
The script pins one CPU, warms each lane once, shuffles 20 rounds of
fresh shared Cranelift builds with warm filesystem caches, and checks
every exit status. Source shrank 29% including duplicated comments.
This measures source bytes only. No runtime or build speedup follows
from these small differences. This comparison isolates specialization
within Segel. See the [normalizer](../../benchmarks/application/README.md)
for the separate Rust application comparison.

```sh
python3 benchmarks/application/measure_generics.py /tmp/segel-40412fc target/release/segel
```
