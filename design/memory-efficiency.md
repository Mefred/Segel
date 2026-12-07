# Memory efficiency

## Lifetime and representation model

Use inline values, affine owned storage, shared read borrows, and exclusive write borrows. Use bounded slices instead of encoding a header in every allocated object. Heap-owning constructors and operations that can grow a buffer expose allocation and failure through their API. Ordinary moves transfer ownership. They can lower to register/descriptor copies or destination passing, with no semantic clone and no scan of an owned object graph. Bulk element copying remains a separate operation. Inline values can still cost proportional to their size when they move across an ABI boundary.

Scope and ownership determine validity. Function-local analysis infers initialization, moves, and loan conflicts without consulting the entire program. Use stable owned allocation for dynamic storage that must outlive a frame, bound statically sized native stack frames, and use caller-provided storage for known result shapes when the ABI permits it. Document stack limits and classify host stack exhaustion separately from language-defined traps. Allocation placement is an optimization made after validation. Data stack selection, address reservation, and global escape analysis are outside the initial semantics.

## Compare allocation strategies

| Strategy | Advantages | Limits and decision |
| --- | --- | --- |
| Independently owned heap objects and buffers | Arbitrary destruction order, portable native ABI, immediate ownership transfer | Per-allocation overhead, fragmentation, pointer chasing, and allocator high-water retention. Include this baseline. Combine it with flat containers and allocator-aware APIs. |
| Single or multiple data stacks | Fast bump allocation and bulk reuse for nested lifetimes, stable addresses with sufficient reservation | Disjoint phases work well. Interleaved lifetimes need more stacks, retained dead storage, or promotion. Static stack count adds analysis and virtual address policy. Keep optional scratch use and compare matched algorithms. |
| Scoped explicit arenas | One named lifetime and budget, locality, amortized allocation and bulk recycling | Peak usage is the entire phase footprint. Early release requires subregions or storage redesign. First experiment with bounded scratch storage for trivial-drop values, whose references cannot escape. This can be a library design after the core borrow API can express allocation of disjoint slices under one arena lifetime. |
| Universal automatic region inference | Allocation classes can disappear from source. Locality and allocation elimination can follow from proofs | Region polymorphism, escaping values and recursion can extend lifetimes and harm residency, diagnostics, and incremental work. Use bounded local placement as an optimization. Defer universal inference. |
| Tracing GC / pervasive reference counting | Easy heap graphs, implicit sharing. Precise reference counting can transfer dead storage into new values | Tracing requires roots and collection policy. Counting creates traffic, needs a cycle policy, and can create destructor bursts. Neither is a default. Emulate common graph workloads with owned arenas and typed handles. |
| Movable isolated region with an affine root | Promotes or transfers a graph by moving one root. Handles express cycles without per-edge reference counts | A graph may retain dead members until region reset. Cross-region references, address stability, and stale handles require explicit rules. Research after independent ownership and bounded arenas. |

Goose v4 draft §§9–10 uses a restricted allocation model. Its compiler assigns a static count of virtual-reserved data stacks, scopes rewind them, and its C backend uses hidden stack indices. Its safe references can alias and its worker model gives each program its own memory. Goose also provides reusable pools and relative references so interleaved lifetimes in a pool need not cause stack retention for each element. Compare parsing and tree construction, then long-lived caches and interleaved structures using Goose's pool representation where appropriate. Report peak committed memory and reserved virtual memory separately. [Goose language specification, v4 draft](https://aardappel.github.io/goose/docs/goose_spec.html)

Region inference can place allocations without syntax overhead, as shown in Tofte and Talpin's translation. Cyclone's combination of lexical regions, unique pointers, and dynamic memory mechanisms addresses lifetimes where a lexical region is awkward. Arvidsson et al. use reference capabilities to arrange a forest of independently managed regions and offer an alternative for cyclic structures. Perceus shows that compiler-inserted counting can reuse uniquely referenced storage in a functional core. Its garbage-free result is for cycle-free executions. Each result has a different source model and does not establish Segel performance. [Tofte and Talpin](https://www.cs.cmu.edu/afs/cs/academic/class/15745-s06/web/handouts/tofte-popl94.pdf), [Cyclone memory management](https://homes.cs.washington.edu/~djg/papers/cyclone_memory.pdf), [Reference Capabilities for Flexible Memory Management](https://arxiv.org/abs/2309.02983), [Perceus](https://www.microsoft.com/en-us/research/wp-content/uploads/2021/06/perceus-pldi21.pdf)

## Separate allocation savings from memory savings

**Theoretical.** Rewinding a single bump pointer is constant time. Releasing a chain of slabs costs proportional to the number released, and user-visible cleanup costs proportional to the number of live cleanup obligations. For live payload $L(t)$, peak logical demand is $\max_t L(t)$. An arena also retains dead allocations until reclamation. Its high-water mark includes all retained bytes and alignment padding. For power-of-two alignment $a$, padding between allocations is at most $a-1$ bytes. Virtual reservation, committed bytes, RSS, live payload, cache/TLB misses and page faults measure different costs.

**Theoretical counterexample.** Allocate $A_1,\dots,A_k$ and release them in the same order while all are still present when the first release occurs. Every pair of lifetimes crosses. If each release must reclaim its bytes immediately and each stack reclaims only at its top, $k$ stacks are necessary for this sequence. Allowing holes, retaining dead values, or moving allocations changes the problem.

**Measured in an isolated accounting model.** For each of 2,048 transactions allocate 65,536 scratch bytes and retain 64 result bytes before dropping scratch. A single bump stack with deferred reclamation stays pinned behind each retained result. A separate reusable scratch region and individually owned results reduce the modeled storage high-water mark by a factor of 683.3. This experiment counted synthetic bytes with zero allocator metadata and no padding. It did not measure RSS, runtime, or Goose's stack assignment.

```python
count, scratch, result = 2048, 65536, 64
single_stack = separate_regions = retained = 0
for _ in range(count):
    single_stack += scratch + result
    retained += result
    separate_regions = max(separate_regions, scratch + retained)
print(single_stack, separate_regions, round(single_stack / separate_regions, 1))
# 134348800 196608 683.3
```

**Estimated upper bound for replacement.** If profiling attributes fraction $f$ of runtime to an allocation operation and the replacement costs zero, isolated runtime speedup is at most $1/(1-f)$ under the fixed workload and cost decomposition. For $f=0.2$ the upper bound is 1.25×. Cache changes and input-dependent behavior require measurement. A 24-byte record replaced by a 16-byte record reduces theoretical footprint from 24 to 16 MiB for 1,048,576 records and can improve streamed bytes per element, subject to alignment and layout.

**Estimated movement cost.** For a 64 MiB payload, an effective copy rate of 20 GiB/s implies roughly 3.1 ms per full transfer under that assumption. A constant-size descriptor move avoids those copied bytes when the owner and alias rules allow it. It still pays synchronization, and the receiving task can incur cache and NUMA costs during later use. Segel v0 can test large moves across calls. A future worker comparison should measure transfer latency and end-to-end consumption separately.

## Authoring surface and storage

Source loan shortening changes the static permission interval. It does not free the owner, shorten its drop schedule or relax the logical allocation contract. Reborrows and literal views lower to explicitly scoped permissions. An implicitly materialized shared array argument is a fixed-size core temporary, with normal initialization and environment stack limits. It introduces no hosted allocation. Optimize its storage under the same payload and observation rules as an explicit array. [Surface specification](surface-specification.md).

## Compact values and analysis boundaries

- Start with contiguous byte buffers, arrays, and dense variants. Report record size, alignment, per-element padding, and allocations in the layout inspection tool. Make field order and representation promises only at explicit ABI boundaries. Gate niche layouts on a valid-value invariant, with initialization and decoding checks at trust boundaries.
- Explore structure-of-arrays layouts when kernels touch a subset of fields. For graph-like workloads compare dense index tables and stable owned nodes. An arena of at most $2^{32}-1$ directly addressed elements can store a 32-bit index plus an out-of-band generation policy instead of a 64-bit pointer. Recycling needs a nonwrapping generation or a defined exhaustion policy for stale-handle rejection. The extra lookup can lose to a direct pointer in random access workloads.
- Implement allocation-free current-frame scalars and out-slots first. In later optimized builds use conservative escape classes for return, owned aggregate store, callback, task transfer, FFI and unknown calls. Cross-module proofs consume explicit, versioned summaries. Cancel analysis within a fixed budget and keep the existing allocation. Java escape analysis demonstrates stack promotion and confinement in a different runtime. [Choi et al.](https://www4.cs.fau.de/~isa/choi_stack_allocation.pdf)
- Preserve logical allocation failure where the API exposes it. Replacing an explicit fallible allocation with stack storage requires proof that failure is impossible on that path or accounting that preserves the observable budget outcome. Reusing capacity after a move is legal where identity, borrows, cleanup, and the allocation contract permit it. Define mandatory calls and charges for instrumented allocation before comparing optimized profiles.
- In v0 a heap owner can use private runtime metadata to release storage through a process-lifetime allocator service. The explicit allocation permit controls acquisition. A constructor may borrow it temporarily, while the owner contains no source-level loan of that permit. Borrowed custom allocator state needs additional lifetime rules or an owned service context and should be evaluated with custom allocators later.
- Keep stack growth bounded by a documented target policy. Use checked arithmetic for size, alignment, and capacities. Report allocation counts/bytes and maximum live payload as well as total and per-thread address reservation, peak RSS, and post-burst retention. Resource exhaustion can be a host-level failure even when language-level allocation failure is precise.

## Validation

Use a flat parser, a binary tree, an interleaved cache, a graph with stale handles, and a large movable buffer in paired designs. Compare identical encodings, allocator policy, bounds, and failure behavior. Include a repeated burst phase to distinguish reuse from release to the OS. Include forced small budgets and use the reference execution to verify failure points, output, and cleanup order. Record cycles per allocation, allocations/bytes per operation, resident and virtual peaks, cache misses, generation attempts, and compilation cost. Reject default arenas if retention regresses ordinary mixed-lifetime workloads. Revisit global inference only if local and explicit placement miss material wins that exceed the costs in analysis, diagnostics, and portability.
