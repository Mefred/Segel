# ADR 029 · Normalize NaN where bits can be observed

IEEE arithmetic in Segel produces a canonical NaN. Internal native
temporaries can carry a different NaN encoding when every use either
compares numerically or performs another NaN-propagating arithmetic
operation. A comparison produces the same boolean for every NaN encoding.
Arithmetic propagates NaN until an operation materializes the required
bits. This relies on the current nontrapping IEEE profile with no
observable floating environment.

Scan verified operands once for functions with floating values. Mark
registers used by returns, calls, stores, local assignments, aggregates,
unary operations, conversions and selects. Marking any use is sufficient
even across blocks. Keep the native normalization at marked results.
Leave the evaluator, interpreter, constant folder and IR semantics unchanged.
Use distinct operations with their original precision and rounding. Reject
any change to the permitted binary operators without revisiting this
analysis. In particular, a future operation selecting one of two inputs
needs its own rule.

The [coordinate comparison](../../benchmarks/application/README.md#removing-redundant-nan-checks)
measures latency, throughput, size and memory. Differential tests exercise
noncanonical inputs and bit-sensitive uses. A generated LLVM check verifies
one normalization remains for a polynomial with three arithmetic operations.
