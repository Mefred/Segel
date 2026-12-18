# ADR 017 · Receiver calls and pending ownership

Use ordinary functions with an explicit first parameter as methods.
Lexical lookup makes imports, the call graph, type context and incremental
rechecking independent of the receiver spelling. A separate method
namespace would allow the same name on unrelated types but would require
additional lookup, invalidation and tooling rules. Revisit if real projects
frequently encounter name conflicts. Reserve the existing length intrinsic.

Evaluate arguments and struct fields in written order. A completed owner
remains pending until the call or construction consumes it. Shared IR
keeps its SSA value on the lowering cleanup stack, so only an early exit
needs a drop instruction. The evaluator releases the evaluated prefix
independently. This replaces deferred reads from named owner slots.
A differential test with a budget of eight bytes checks successful chains,
an interrupted struct initializer and interrupted calls with live owners.

The [counter](../../examples/owned-methods.sg) compares three spellings.
The [raw samples](../../benchmarks/application/receiver-calls.json) include
the sources and executable hashes. Median times include process startup.

| Source | Bytes of source | GNU size text | Build ms | Run µs |
| --- | ---: | ---: | ---: | ---: |
| Named locals at 3a83110 | 947 | 1,418 | 15.49 | 300 |
| Receiver chain | 882 | 1,118 | 15.05 | 314 |
| Nested function calls | 883 | 1,118 | 14.98 | 293 |

Most of the source saving comes from eliminating named intermediates.
Source bytes are not model token counts. The two current spellings have
the same text size. The timing data do not establish a runtime gain.
Both compilers were built in release mode with LLVM enabled. The script
uses shared Cranelift, an initial warmup, 20 shuffled trials on one CPU
and an exit status oracle of 42.

```sh
python3 benchmarks/application/measure_receivers.py /tmp/segel-3a83110 target/release/segel
```
