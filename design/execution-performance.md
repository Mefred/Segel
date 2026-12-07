# Execution performance

Segel should make common safe native programs expose enough information for inexpensive, local optimization. The most promising leverage is combining explicit ownership with explicit data layout and bounded, compiler-visible work. A programmer or model should express data and ordering requirements a compiler can check, leaving instruction selection to the target backend. Removing a required check demands a proof that covers every execution reaching it.

Structured `extract_bits` and `fold_range` operations lower to explicit scalar core computations. The former checks its immediate bit range at construction and evaluates its operand once. The latter inherits range-latch proofs and preserves check and update order. Neither requires runtime dispatch. A future fused or SIMD lowering needs an exact observable equivalence rule and measurements on representative data. [Native construction pilot](../benchmarks/construction/README.md).

## Architectural alternatives

| Approach | Opportunity | Limit and decision |
| --- | --- | --- |
| General alias and shape inference over unrestricted pointer programs | Accepts conventional APIs and lets expensive analyses discover additional cases | Precise facts often require interprocedural analysis, expensive alias guards, and substantial compiler work. Safe Segel ships lexical ownership/borrow facts and conservative dynamic checks. Unsafe imports remain opaque unless a checked wrapper establishes a smaller contract. |
| Explicit unique storage, disjoint subranges, and layout-controllable collections | Allows local proofs of noninterference and cache-efficient algorithms. Gives the model a portable way to express why a native operation is safe. | Ownership is not a universal `noalias` property. Subrange disjointness needs constructive formation or an explicit validated split. Keep v0 loans lexical, with no stored or returned references. Extend splits or views only after proving their invariants and measuring workload coverage. |
| Make all loops eligible for polyhedral transforms and parallelization | With regular regions, a compiler can interchange, tile, unroll, vectorize, and fuse kernels without manual syntax | Analysis of effects, bounds, aliasing, and traps quickly exhausts the latency budget. Even noninterfering iterations can change exception/trap ordering or floating-point results. Use ordinary sequential code and bounded local analysis as the default. |
| Optional typed bulk operations, with an inspectable schedule boundary | Short models can express map, zip, or transform over known-size data once, with legal freedom for the compiler to fuse, chunk, select layout, and specialize. | Lazy evaluation can skip a required trap or extend a loan. Restrict candidates to typed, demonstrably total lane operations or operations with explicit ordering and failure semantics. Begin as standard-library experiments and require coverage before creating a dedicated IR. |
| Global structure-of-arrays conversion and profile-guided layout | Can improve locality without affecting source-level structure of program logic | Crosses package ABI and invalidation boundaries, can regress dependent fields or sparse paths, and generally needs representative workload or profile data. Offer explicit containers first and keep automated choices inside private layout scopes. Evaluate PGO and post-link layout only after reproducible native baselines. |

Futhark gives carefully constrained uniqueness and bulk parallel operators enough structure for fusion and in-place use. Its GPU-focused results provide hypotheses for safe CPU kernels. Halide demonstrates that locality, redundant work, and parallelism are coupled, and that a separate scheduling boundary can preserve algorithm readability. We do not commit a general schedule language before establishing those opportunities in Segel workloads. [Futhark PLDI paper](https://pldi17.sigplan.org/details/pldi-2017-papers/27/Futhark-Purely-Functional-GPU-Programming-with-Nested-Parallelism-and-In-place-Array-Updates), [Halide algorithm/schedule research](https://dspace.mit.edu/entities/publication/66dc6469-3e82-4c92-be6c-a6394c84a126), [formal Halide semantics](https://arxiv.org/abs/2210.15740).

## Chosen execution model

### Memory and layout

Use contiguous arrays and fixed-sized elements where possible. Keep safe v0 native layouts opaque and specify the trusted host ABI separately. Keep strides and bounds available to the compiler until local simplification. A slice's length can travel in a register and avoids an allocator or bounds-table lookup. Consider packed or compressed representations through checked accessors and explicit containers. Field reordering, padding removal, niche representations or pointer compression may increase decode or alignment cost and can invalidate dependents. Measure both data layout alternatives and access patterns, including cache-line use and branch/indirection cost.

Provenance and borrow conflicts attach to the actual access, range, and loan lifetime. Shared reads may alias. Mutable access is exclusive for the corresponding construct and lifetime. Proven disjoint regions justify loop or load/store transforms only where all participating accesses remain within those regions and observable actions and traps keep their order. Treat trusted adapter operations as opaque except for contracts validated across the native boundary. Track which local facts supported a transform and which missing facts prevented it so the model can improve its input using ordinary safe APIs. [Type and semantics design](type-system-and-semantics.md), [LLVM alias metadata and exact preconditions](https://llvm.org/docs/LangRef.html).

### Checks, SIMD, and instruction generation

Start with local constant propagation, simple loops with predictable induction, and bounds-check elimination where range and object length imply safety on all reachable paths. Retain the specified checked arithmetic, division, and remainder behavior in all build modes. In v0 a trap terminates without unwinding. Guard hoisting or vectorization must preserve ordered host events and the first trap class and site. A spec-visible wrapping operation can make addition and multiplication modular where that is the algorithm's contract. Benchmark checked and modular algorithms against counterparts with matching failure behavior. Stage floating point after v0 and favor strict evaluation order and explicitly defined fused and nonfused operations. Float reassociation, implicit FMA, speculative trapping instructions, out-of-lane reads, and fault suppression require separate semantic justification. [LLVM vectorizer legality and fallback paths](https://llvm.org/docs/Vectorizers.html), [language specification](language-specification.md).

A later checked SIMD candidate computes an overflow bit mask in a chunk using nontrapping operations and commits it if the mask is empty. On failure, replay that chunk sequentially to preserve the first failing operation and ordered prefix. Prototype this only when the speculative read set is within initialized input and does not cross host operations or mutate shared state, the chunk can be replayed over unchanged inputs, and tests establish trap-site agreement. The fast path may lose to scalar code on short buffers, and replay costs grow with failure frequency. A no-overflow range proof is the simpler fast path when available.

First audit selected backend instruction quality and build precise byte/IR tests. Implement target-feature-controlled explicit vector operations only for supported legal lanes, with a scalar equivalent and safe treatment of tails. Auto-vectorize only small profitable patterns with proven legal lane behavior. A cost model accounts for dynamic guard cost, scalar cleanup, cache traffic, register pressure, instruction cache, and startup trip counts. A single source target-feature dispatch wrapper with a portable baseline is a later option. Budget ABI work, code size, testing, and cache use for any additional version. `restrict`-like facts can prevent repeated versioned checks. Compare optimization loss from unresolved aliasing against ordinary C and Rust, which already expose many of these facts.

### Specialization, locality, and parallelism

Author-facing range loops, compound assignment and bitwise operators elaborate to the same checked scalar operations as the explicit core. Keep range bounds, trap sites and proven disjointness through HIR. The chosen mutable-element loop in the mask-and-sum fixture exposes one iteration-scoped reborrow and a fused pass. The indexed variant exposes the equivalent induction range. Preserve the borrow of the whole view through the loop and carry the per-item origin through checked lowering. Separate masked transform and sum passes may cause extra traffic compared with a fused loop. Benchmark both. [Whole-program pilot](experiments/surface-study.md).

An ordered checked reduction is generally not safely implemented as an arbitrary associative tree. For signed 32-bit accumulation, the serial sequence `[2147483647, 1, -1]` traps on the second element, while a tree grouping the last two would return the first element. A widened or masked prefix scheme is permissible only if it proves the same occurrence and order of failures. Total wrapping sums can be associated modulo the word size, subject to any other observation ordering. A library bulk write or disjoint exact copy can lower to a kernel using proved bounds, alignment and alias facts. Lazy fusion or parallel associative combinators need a specified numeric contract and cost study first. [Futhark study](https://hjemmesider.diku.dk/~zgh600/Publications/pldi17.pdf), [library contracts](runtime-and-standard-library.md#ordered-reductions-and-bulk-array-operations).

Start with bounded monomorphization for the supported generic subset and canonical instantiation fingerprints. It exposes layout and constants near a hot operation while increasing compilation, binary size, and instruction cache cost. Compare per-instance code with explicit non-specialized interfaces when needed. Add optional measured inlining across stable body summaries and an explicit limit on cumulative specialization. An exhausted optimization budget should fall back to a semantically equivalent strategy where one is specified. Reject provably nonterminating generic expansion according to the language rules. Treat unrolling, branch layout, prefetch, and allocation elision as per-workload tactics with measured profitability rather than fixed language promises. Post-link results such as BOLT motivate attribution of code layout but do not predict Segel gains. [Compiler architecture](compiler-architecture.md), [BOLT report](https://ieeexplore.ieee.org/abstract/document/8661201).

Keep ordinary execution sequential in the first core. The first parallel experiment should partition owned data, define transfer and synchronization, and compose deterministic work with a specified partition and result order. Start with a region proven free of traps, or define cancellation, joining, and visible events for worker failure before deployment. Reordering strict floating-point reductions or racing effectful operations is a separate contract. Thread management overhead, communication and false sharing make growth with core count workload-dependent. Prefer serial execution at small sizes, cached partition plans when justified, and contiguous ranges that balance locality and available parallelism without hidden allocations. [Work-stealing bounds for fully strict computations](https://doi.org/10.1145/324133.324234), [runtime and standard library](runtime-and-standard-library.md).

## Quantitative analysis

- **Theoretical lower bound.** For work `F`, attainable compute limit `P`, bytes `D` crossing a particular bottleneck, and bandwidth `B`, ideal time is at least `max(F/P, D/B)`. A four-lane SIMD kernel cannot achieve a 4× speedup from arithmetic width when the same `D/B` dominates. The bound excludes overhead such as dependency latency and cache-line write allocation. [Roofline model](https://escholarship.org/uc/item/5tz795vq).
- **Illustrative data-layout estimate.** Summing only one field of a densely packed four-`u32` struct array touches `16n` useful array bytes in a streaming scan if every struct arrives as memory traffic. A contiguous `u32` column touches `4n`. At an assumed 20 GB/s and `n = 1,000,000`, these transfer floors are approximately `0.8 ms` and `0.2 ms`. Interleaved consumers, cache reuse, and changing the storage layout could easily reverse the trade-off. Check against measured throughput, total memory, and format-conversion cost.
- **Illustrative fusion estimate.** Two array passes reading `u32` input, writing and rereading a materialized `u32` intermediate, and writing `u32` output imply `16n` logical payload bytes. Fusing legal stages reduces that to `8n`. Actual DRAM savings can be smaller if the intermediate stays in cache. Check trap and effect order before evaluating the transfer savings.
- **Cost model for specialization and parallelism.** Compare extra compile cost `ΔC` to run savings `K × ΔR`, where `K` is expected runs of the accepted executable. Track the speed and memory budgets separately because development and deployment can have different owners or time horizons. For sequential time `T1`, candidate worker count `p`, and overhead `H(p)`, a best-case parallel win needs `T1 × (1-1/p) > H(p)` even before span, bandwidth, imbalance, and synchronization. These relations test feasibility without choosing tuning constants from theory.

## Measured code generation probe

This C/LLVM experiment isolates one potential benefit of disjointness and one obstacle from a checked operation. It used Clang 23.1.3 and GNU binutils 2.47 on x86-64 Linux, targeting baseline `-march=x86-64`. `add_alias` implements ordered wrapping addition with overlapping inputs allowed. `add_disjoint` implements the same arithmetic on the common disjoint domain, with two restricted pointers. `add_checked` deliberately adds a per-element checked arithmetic contract that requires a trap on overflow.

Save the following as `loops.c`.

```c
#include <stddef.h>
#include <stdint.h>

void add_alias(uint32_t *dst, const uint32_t *src, size_t n, uint32_t c) {
    for (size_t i = 0; i < n; ++i) dst[i] = src[i] + c;
}

void add_disjoint(uint32_t *restrict dst, const uint32_t *restrict src,
                  size_t n, uint32_t c) {
    for (size_t i = 0; i < n; ++i) dst[i] = src[i] + c;
}

void add_checked(uint32_t *restrict dst, const uint32_t *restrict src,
                 size_t n, uint32_t c) {
    for (size_t i = 0; i < n; ++i) {
        uint32_t sum;
        if (__builtin_add_overflow(src[i], c, &sum)) __builtin_trap();
        dst[i] = sum;
    }
}
```

```sh
clang -O2 -march=x86-64 -Rpass=loop-vectorize -Rpass-missed=loop-vectorize -c loops.c -o loops.o
nm --print-size --size-sort --radix=d loops.o
clang -O2 -march=x86-64 -S -emit-llvm loops.c -o loops.ll
```

| Function | Compiled function bytes, excluding padding outside symbol | LLVM loop and inspection |
| --- | --- | --- |
| `add_alias` | 216 | Width 4 and interleave 2, with pointer-distance check and scalar fallback |
| `add_disjoint` | 113 | Width 4 and interleave 2, with no pointer-distance check and scalar handling of short lengths and tails |
| `add_checked` | 40 | Scalar loop with explicit overflow test and failure branch |

The two wrapping loops show the effect of stronger static domain restrictions on one LLVM version. An explicit overflow test remained in the checked loop despite the static alias fact. The probe establishes compiled decisions and symbol sizes for these inputs and tools. Runtime, correctness, and backend portability are follow-up measurements. Include matched in-range and overflowing, aliased and disjoint tests when translating the case to Segel. For early kernel comparisons, require equivalent traces and boundary inputs across available implementations of the same contract, then measure on hot working sets and streaming inputs. [Benchmark methodology](benchmarking.md).

## Local index-guard reuse

The speed backend remembers one bound on a continuing branch when its opposite branch transfers control. It recognizes unsigned local indices compared with a fixed length or the exact view's length. A write to the index, a new branch or loop, or an unmatched array keeps the ordinary bounds check. The unoptimized backend retains the guard at each access. The reference evaluator continues to check every access. Differential tests cover writes, loop edges and different views, and the packet-table benchmark records code size and paired timing. [Bounds-check results](../benchmarks/structs/README.md#paired-bounds-check-follow-up).

## Endian word spelling

The following complete function uses 29 / 29 / 31 authored tokens in o200k_base, cl100k_base and Qwen3-4B. The equivalent byte-by-byte assembly on in-bounds inputs uses 74 / 74 / 81 tokens with the same signature. Its text begins at `fn` and includes a final newline in each case. The word operation also establishes an all-or-nothing bounds check before memory access. These counts measure spelling alone. [Tokenizer setup](../benchmarks/construction/README.md#reproduction).

```segel
fn read(bytes: &[u8], offset: usize) -> u32 =
    core::load_be::<u32>(bytes, offset);
```

```segel
fn read(bytes: &[u8], offset: usize) -> u32 =
    ((bytes[offset] as u32) << 24) | ((bytes[offset + 1] as u32) << 16) |
    ((bytes[offset + 2] as u32) << 8) | (bytes[offset + 3] as u32);
```

## Bounds carried by loop guards

On loop entry, a continuing unsigned comparison against a fixed size or the exact borrowed view length proves the index is in bounds along that edge. Collection iteration uses its immutable type or view length as the loop bound, which makes this fact visible to the backend. Conditional branches start with the incoming fact and a merge keeps facts that agree on all continuing paths. Assigning the index clears its fact. An unmatched view or a loop exit still requires the ordinary guard. The independent reference evaluator and unoptimized native builds retain bounds checks. [Paired stream results](../benchmarks/streams/README.md#loop-bounds-follow-up).
