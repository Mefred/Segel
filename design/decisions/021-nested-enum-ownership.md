# ADR 021 · Nested owning variants

Allow a tagged value to own a struct, another tagged value or a direct
box. This lets `try_vector` return `Option<Vector<T>>` and lets a function
propagate an error that retains recoverable state. The existing wide
variant ABI already supports the layout. Moving a value transfers the
entire active payload without allocating another owner.

The aggregate resolver derives destruction and copyability independently.
A noncopyable token need not own any storage. Check both properties again
in shared IR, alongside layout offsets and sizes. A projection that moves
an owner must carry an active-tag check. Skip all inactive payloads. The
model recursively visits the selected payload. The IR interpreter follows
storage offsets. Cranelift and LLVM dispatch on the tag and recurse at the
payload address. A cleared native wide enum slot holds an out-of-range
tag, so cleanup skips the uninitialized payload. This marker cannot be
read by source code. Struct cleanup retains reverse field order.

Naive expansion can double native cleanup code at each layer of an enum
whose variants share a nested type. The layout walk counts potential
box releases by adding child counts across fields and alternatives,
rejecting more than 1,024 per aggregate. This conservative compile-time
limit bounds emitted cleanup without runtime type tables. Revisit shared
destruction routines if realistic schemas encounter this limit.

## Controls

The [packet example](../../examples/nested-ownership.sg) and a replacement
loop run under an eight-byte live budget in differential tests. One error
retains a box nested inside an option. The success owns two boxes. Tests
also exercise inactive nonzero data, mixed native returns, forged cleanup
metadata, a missing projection guard and model compatibility with format 28.

Release builds with LLVM enabled on x86-64 Linux produced the following
GNU size text measurements. The previous event source from a0ac2d5
compiled to byte-identical executables before and after this change
within each backend. The new packet example returns 42 in both lanes.

| Input | Shared Cranelift bytes | LLVM bytes |
| --- | ---: | ---: |
| a0ac2d5 event project | 3,241 | 1,558 |
| Nested packet | 2,145 | 1,264 |

```sh
mkdir -p /tmp/segel-old-input
git archive a0ac2d5 stdlib | tar -xf - -C /tmp/segel-old-input
for flag in --shared-ir --backend=llvm
do
    /tmp/segel-a0ac2d5 build "$flag" /tmp/segel-old-input/stdlib/vector.sgproject -o /tmp/old
    target/release/segel build "$flag" /tmp/segel-old-input/stdlib/vector.sgproject -o /tmp/new
    cmp /tmp/old /tmp/new || exit 1
    target/release/segel build "$flag" examples/nested-ownership.sg -o /tmp/packet
    size /tmp/old /tmp/new /tmp/packet
done
```
