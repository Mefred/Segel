# Implementation roadmap

The [implementation log](../PROGRESS.md) records checked-in coverage. M0 is complete. M1, M2 and M3a have native scalar and copyable-struct vertical slices. Their full gates remain open, and the remaining milestones are planned. Numeric thresholds are provisional engineering targets, to be calibrated on the pinned reference machine after the first baseline runs. Changes to safety or semantics require a decision record and updated conformance cases.

| Milestone | Dependency and deliverables | Gate |
| --- | --- | --- |
| **M0 · Design baseline** | Ten studies, research references, measured fragment and whole-program tokenizer pilots, executed comparator fixtures and mechanism probes. Integrated architecture, formal v0 core and surface specifications, benchmark protocol, decision records and cross-disciplinary review. | Every required subject has an accountable design decision or experiment. Evidence classes, v0 boundaries and unresolved empirical hypotheses are documented. |
| **M1 · Executable model and fixtures** | M0. Define versioned conformance fixtures and profile manifests, independent reference evaluator for the safe core, separate core grammar oracle and surface recovery fixtures. Define elaboration equivalence, trace/source-site mapping, single-evaluated assignment, nested error and temporary cleanup, loop latches, and last-use loan acceptance. Establish the controlled runner and C/C++/Rust/Goose/Zig baseline provenance. Record semantic outcomes as trace, value, trap class/site, or observed budget exhaustion. Run small handwritten backend feasibility fixtures before locking the first adapter. | Directed cases cover every core operator, short-circuit and bounds edge, normal drop and trap, denied authority and version failure. At least 100 distinct rejected/accepted fixture pairs stress local moves, loans, types and effects. Each failure has a stable rule code. |
| **M2 · Rust frontend and checked IR** | M1. Lossless syntax tree, resolution/import checks, types and rigid generics, typed surface elaboration, local last-use loan dataflow, and effects. Checked CFG, a structural verifier, source map and a single-shot check interface with structured diagnostics. | Format and parse round trips for canonical fixtures. Checker accepts/rejects the specified suite. Differentially compare core and surface fixtures with the same contracts, including early exits from partially evaluated operands and last-use edges through branches and loops. Record semantic and source-map identities independently. Snapshot checkout, cancellation and invalid edits leave reusable inputs consistent. |
| **M3a · Native scalar baseline** | M2. Native object generation via Cranelift, deterministic symbols/link order, trusted Linux ELF linker/startup, explicit traps and a freestanding profile. Add conservative scalar SSA lowering and an optimization-disabled control. | At least 10,000 seeded bounded programs over supported core features compare between independent model and native modes with zero known mismatches. Invalid programs do not emit runnable artifacts. Inspect imports of a pure object for unexpected heap, runtime-init or OS dependencies. |
| **M3b · Hosted workflows** | M3a. Pinned stream provider, caller buffers, parsing/formatting library, unforgeable capabilities and externally isolated execution. Add fallible owned byte buffers with a process-lifetime service after the allocation contract is versioned. Add authority-scoped snapshot queries and conditional semantic edits. | Check each host grant against runnable negative as well as positive cases. Force read/write partial results, authority denial, reserve failure and quota release at deterministic boundaries. Verify stale/invalid edits leave the workspace unchanged. Audit object imports, known host/link provenance and runtime symbols. |
| **M4 · Build and native code quality** | M3a. Immutable package objects, optional declaration-level reuse, bounded parallel checking/codegen, timed linker. Run equal-semantics backend probes using Cranelift, LLVM and QBE. Add cheap bounded folds, range and scalar replacement, then inspect missed optimizations. | Differentially compare at least 1,000 seeded snapshot mutations with clean check/build. Include cache corruption, toolchain changes, generic body edits, removed dependencies and provider revision changes. Apply native and compile gates below. Keep one backend unless data supports replacing it. |
| **M5 · End-to-end validation** | M3b and M4. Measure builds, executables and agent task sessions in matched-tooling and best-supported-tooling lanes. Compare surface against explicit core, lexical against last-use loans, explicit against forwarded reborrows, and diagnostics and context selection before optional grammar masking. Measure elaboration and loan-pass cost separately and report its effect on complete validated task time. | Produce raw artifacts and paired confidence intervals for all six languages where features are comparable. Show coverage, success floor and failures. Unsupported features stay visible. No claim of overall advantage without supported compile/runtime and task endpoints. |
| **M6 · Targeted language extensions** | After native baseline and initial evidence. Specify individual extensions for returned views, scoped arenas, generalized iterators, native SIMD and richer bulk syntax, floats, owned fork/join or audited foreign interface. Extend the model and benchmark before exposing each one. | Each extension has a compatible spec and trace, negative tests, budget accounting and a measured acceptance criterion on a named workload. Rerun baseline snapshots and agent tasks so local gains do not hide end-to-end regressions. |
| **M7 · Portability and self-hosting** | After conformance, profiling and package/build stability. Add a second target and verify it before replacing Rust components. First self-host a formatter or library, then isolated compiler stages with a pinned Rust bootstrap path. | Check stage-to-stage behavior with clean deterministic inputs and publish bootstrap provenance. Require independent fallback and cross-target conformance before relying on the new compiler for its own release. |

## Practical systems increments

Binary operations and the caller-buffer VM cover checked dispatch and typed failures. The nested value-struct slice covers nominal layout, arrays and slices of structs, by-value calls, mutation and equivalent graph construction. Its acceptance includes initialization order, copy-at-argument sequencing, proof of independent array updates, and matching results and trap sites in both native profiles.

Local projects build multi-module native applications and support revision-checked source editing, persistent interpreter validation, and selective LLVM islands. The SDL3 application profile supports framebuffer presentation, input actions, timing, and PCM with deterministic simulation. The [CHIP-8 example](../examples/chip8/README.md) runs in both profiles. Hosted stdin and stdout use manifest grants, checked effects, and a scripted provider. Wide enum payloads use the verified shared IR layout and internal ABI. Nested `Result` and `Option` transfer affine payloads through matches and propagation.

Transferable typed ownership supports `Box<T>` for one initialized
copyable value, including nested structs and enums. Boxes move through
locals, arguments, and returns.
The shared IR verifies transfer and destruction on normal exits.
Shared and exclusive lexical loans expose the box as a length-one slice
and suspend ownership changes until the loan ends.
Runtime-sized owning slices extend these rules to initialized heap buffers.
They can grow fallibly through an explicit allocate, copy and move.
[Nested owning variants](decisions/021-nested-enum-ownership.md) transfer
through `Option`, `Result`, pattern matching and propagation. Struct fields
support recursive destruction and disjoint loans.
[Field exchange](decisions/027-field-exchange.md) supports bounded storage
of owners in tagged slots. A future storage gate
is a verified initialized prefix for collections of affine elements,
including partial construction and cleanup on allocation failure.
Scoped allocation supports integers,
booleans, copyable structs, and copyable enums with an optional failure handler.
Projects can cap total live heap bytes across calls using `heap_budget`.
Shared and exclusive slice views can be renewed through nested lexical
scopes. The checker restores the parent loan after the scope exits.
[Generic functions](decisions/018-generic-functions.md) can transfer
owners and grow boxed slices of copyable values. [Nominal specializations](decisions/019-generic-types.md)
support vector growth with an explicit used length, including tagged
records. [Collection operations](decisions/025-prefix-views.md) expose
only the logical prefix to clients. [Owned UTF-8](decisions/022-sealed-strings.md) supports validated
adoption and scoped reads. [Floating point](decisions/023-floating-point.md) covers both scalar precisions and checked integer conversions.
[Aggregate equality](decisions/028-aggregate-equality.md) preserves IEEE
comparison rules. The [binary32 workload](../benchmarks/application/README.md#binary32-coordinate-transforms)
checks coordinate arrays and measures strict arithmetic across backends. [Borrowed UTF-8](decisions/026-borrowed-text.md) supports scalar-aligned
subranges. Upcoming gates include initialized storage for affine elements and manifest-granted
filesystem access with a deterministic host. Returned views require
an explicit checked lifetime relationship to their source. The graphics engine
and IDE remain separate projects beyond this language stabilization cycle.
The [standalone engine boundary](graphics-engine-integration.md) defines the
ABI, lifetime, and validation requirements for that integration.

The [text module](../stdlib/text.sg) edits UTF-8 in caller buffers. Its
offsets count bytes, and edits validate both UTF-8 inputs and scalar
boundaries before mutation. Applications can use it with scoped or fixed storage.

## Semantic construction research track

Run these gates in parallel with maintenance of the existing native baseline.

| Gate | Deliverable and acceptance |
| --- | --- |
| **C0 · Partial native vertical slice** | Declare interfaces, inspect typed holes, build a control skeleton, fill or replace body fragments, reject invalid or stale transactions, reopen a deterministic snapshot and compile through the checked native backend. Verify independent model/native equality for supported behavior and test refusal when any hole remains. |
| **C1 · Mechanism separation** | Compare whole source, narrowed source context, structured snapshots, compact fragment/transaction codecs, then obligations and typed intent. Record input as well as output tokens on at least three tokenizer families and actual model counts. Measure compiler time, wire volume, cold initialization, scoped recheck and native build. Include predeclared 1/100/1,000/8,000-entity profiles. |
| **C2 · Proof and systems slices** | Add bounded counterexample and boundary probes, then independently test one aggregate/control slice that exercises ownership, resource constraints and handle or view lifetimes. Specify incomplete loan and exit obligations before extending partial validity to mutable storage. Use model/native differential tests including allocation bounds and denied effects when those profiles are enabled. |
| **C3 · Matched architecture promotion** | Pair held-out repair and new-build tasks on two or more models with Rust, C, C++, Zig, Goose and Segel source. Add strong tooling lanes including focused edits, scoped retrieval and checked feedback. Charge model/cache/solver and all tool work, report failures and uncertainty, and require the existing native performance gates. Select canonical storage only if the mechanisms pay their costs on systems workloads. |

Quantitative targets for C3 are at least 10% lower time and inference compute per validated success on the first practical gate, with success within 3 points of the strongest matched control. Aim for 25% fewer supplied context tokens and 25% fewer tokens and edits on repairs, then test whether context remains bounded for large modules with fixed local fan-out. Target a 10-point first-attempt correctness gain on tasks with measured baseline headroom. Report the actual success distribution and avoid combining different validator strengths. The ambitious target is 50% less total model compute per validated task. Runtime uses the established 1.20× geomean and 1.50× per-kernel upper investigation thresholds. Target peak executable and compiler memory within 1.20× of behavior-matched comparators on their respective workload suites, with byte-precise treatment of address reservations. Recalibrate against pinned baselines and publish confidence intervals. No one microbenchmark grants promotion.

## Calibration and stopping criteria

- **Correctness and safety.** Zero known trace mismatches, cached/clean semantic disagreements, escaping local references, forged grants or unauthorized provider activity in claimed coverage. Keep failing seeds and re-run across optimization modes. Bounded differential runs increase coverage and do not prove absence of defects.
- **Cold and incremental latency.** Measure a 20-module fixture on a pinned reference machine with source and package caches explicitly controlled. Initial p95 budgets are 100 ms for a no-op check and 250 ms for a body change in a leaf module through checked diagnostics. Aim for 500 ms p95 clean check on the same fixture and 2 s p95 clean link-inclusive build. Also report the 1- and 200-module cases and variance. Initial process-tree RSS planning budgets are 256 MiB on the 20-module fixture, 1 GiB on the 200-module fixture. Tune only after phase accounting identifies the limiter. Parallelism must fit the memory budget.
- **Code quality.** Primary kernel target is a geomean runtime within 1.20× of the fastest behavior-matched baseline with no individual matched release kernel exceeding 1.50× before investigation. Show distributions and cross-category results. If Cranelift misses these gates, identify whether layout, source checks or lowering is responsible, then test the same units on LLVM/QBE before adding more optimizer scope. A small cold-compile advantage alone is not a release-quality claim.
- **Generation and total cost.** Pre-register a practical first target of at least 10% lower restricted mean task time or compute per validated success versus a matching control, with validated success no worse by more than 3 percentage points. Confirm both elapsed time and compute separately and report uncertainty. A cheaper setting that misses the success bound does not advance. Use pilot variance to choose sufficient task counts and retain effects of provider and model choice separately.
- **Resource changes.** Any cache, new specialization, inlining mode, region policy or hosted dependency must show where it pays for its cold work, memory, or complexity. Define reproducible break-even scenarios and record observed regressions. Keep it experimental unless it stays safe and improves the decision-relevant workload.

Dependencies, pinned inputs, reporting and workload definitions are in the [benchmark protocol](benchmarking.md). Architecture changes should update the [decision records](decisions/README.md).
