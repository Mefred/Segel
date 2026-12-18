# ADR 020 · Updating methods

A consuming operation that returns the updated value is easy to misuse
as a statement. All four Segel attempts in a [small matched trial](../../benchmarks/llm-devcost/README.md#matched-vector-maintenance-at-d926fad)
discarded the returned vector. A more specific diagnostic would still
require a repair. Implicitly updating every same-type return would
change existing programs and could turn pure queries into assignments.

Opt in at the declaration with `mut self` and require an identical
non-unit value result. In statement position a dotted call on a mutable
local elaborates to ordinary assignment. The checker keeps receiver
syntax until lookup and records the update marker in incremental
signatures. It evaluates the receiver once, then the arguments in order,
and commits the replacement only after a successful call. The ordinary
ownership and cleanup rules already cover an interrupted transfer. A
value expression, including a tail expression, has ordinary call semantics.
No borrowed receiver, extra alias, new ABI or runtime primitive is needed.

Mutable self can replace an intermediate local used solely to update an
immutable parameter. A postcondition still observes the entry value of a
copyable receiver. Only functions with a postcondition need a separate
body slot. Affine receivers cannot have postconditions in this profile.

The event project and its vector module together shrank from 2,669 to
2,594 source bytes relative to d926fad. GNU size text fell from 3,465
to 3,241 bytes with shared Cranelift and stayed at 1,558 bytes with LLVM.
The comparison includes the library rewrite that removed the intermediate
owner. It does not attribute the size change to syntax alone. Build the
compiler in release mode with LLVM enabled at each revision, then run
the following commands against that revision's sources. Each executable
must return 42 under the manifest's 64-byte budget.

```sh
wc -c stdlib/vector.sg stdlib/examples/vector.sg
for flag in --shared-ir --backend=llvm
do
    target/release/segel build "$flag" stdlib/vector.sgproject -o /tmp/events
    size /tmp/events
    status=0
    /tmp/events || status=$?
    test "$status" = 42 || exit 1
done
```
