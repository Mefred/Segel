# Compiler architecture

Segel's Rust compiler targets x86-64 Linux and links static ELF executables. Source and closed construction snapshots enter the same checked core. The independent evaluator interprets that core. The shared IR routes provide verification, deterministic optimization, direct interpretation, and Cranelift and LLVM code generation. The established Cranelift route is the default. The [project overview](../README.md) describes the implemented scope.

The semantic construction adapter accepts a versioned authoring input and builds shared frontend nodes directly. A partial check uses typed obligations. A closed build rechecks the assembled program and can use the same reference and native execution routes as source input. [Construction profile](construction-specification.md)

## Architecture alternatives

| Architecture | Advantage | Cost and failure mode | Decision |
| --- | --- | --- | --- |
| Checked AST lowered directly to instructions | Low dispatch overhead, few representations, fast startup for small programs | Absence of a stable optimization boundary makes move/drop logic, missing checks, debugging, SIMD, and target portability difficult to test independently. Maintaining a safe platform ABI, register allocation, relocations, and debug information would displace language work. | Compare using targeted direct-code and TinyCC-style measurements. Defer ownership of a machine backend. |
| Translate to C and use a system C compiler | Fast prototype with portable build tools and a mature backend | Requires explicit sequencing and representational shims for strict arithmetic, provenance, traps, and ABI differences. Adds frontend work and produces diagnostics detached from source identities. Optimizer-visible C semantics can accidentally differ by toolchain. | Use carefully specified C kernels for comparison. Keep C out of the primary pipeline. |
| Rust frontend, ownership-aware CFG, compact SSA, existing native backend | Maintains inspectable invariants and separate cost accounting. Supports a lightweight native path and backend comparisons with the same checked input. | An extra lowering and verification boundary has cost. An underpowered SSA duplicates backend work or loses information needed for optimization. | Select. Keep target-independent optimization small and add a pass only after attributing a deficit. |
| Broad extensible IR framework with multiple dialects and general scheduling | Represents tensor/bulk regions and target-specific lowering while retaining high-level information. MLIR shows the value of progressive lowering. | Adds a large dependency, IR tooling and interface complexity, and integration costs before Segel has workload or compilation evidence. | Keep structured semantics until checks are proven and build narrowly scoped intrinsic or bulk operations only if justified. |

These precedents document viable designs in their own workload and language domains. Segel's portability and performance require the matched-semantics trial below. [TinyCC](https://bellard.org/tcc/), [LLVM compiler framework](https://llvm.org/pubs/2004-01-30-CGO-LLVM.html), [MLIR rationale](https://mlir.llvm.org/docs/Rationale/Rationale/), [Go compiler and unified IR](https://go.dev/src/cmd/compile/README).

## Representation boundaries

1. **Source snapshot and lossless syntax.** Parse immutable workspace snapshots and retain tokens, trivia, syntax errors, and source spans. Recovered trees support editor work. Require a validated tree before native code generation. Build paths identify declarations independently of byte offsets so ordinary formatting can reuse semantic work.
2. **Resolved typed representation.** Resolve and type-check the authoring surface, elaborate typed constructs and compute effect and capability obligations. Normalize result propagation, place captures, match values and loops with stable originating surface IDs. Form a typed CFG before local loan liveness and forward ownership checking. Signature resolution and targeted checking use the same semantic APIs as a complete build. Signatures, layout and ABI, and optional cross-package body summaries receive separate dependencies. Typed nodes retain origin IDs for diagnostics and source mapping.
3. **Ownership-aware control-flow graph.** Encode which initialized places are moved, copied, borrowed, and destroyed, and which checks or calls can fail. Termination, early returns, and scope exits are explicit edges. Validate inserted checks, place captures, explicit loan ends and destruction obligations here. Checked arithmetic and host behavior remain common to the surface and direct core fixtures. The initial optimizer may use a range or bulk pattern independent of how the source expressed it. Preserve declared evaluation order for potentially observable operations. An optional CFG interpreter can isolate lowering bugs by comparing with the independent source-level reference evaluator, which shares no production lowering.
4. **Target-independent SSA.** Lower scalar values and block parameters, with explicit control flow, memory operations, checks, and calls. Keep ordered instruction lists for memory, host, and possibly trapping operations, with side tables for separately proven bounds, active disjoint ranges, and origin IDs. In the initial pass pipeline an operation can cross another only after a proof accounts for effects, memory interference, divergence, and the first trap. Check dominance and type consistency before backend lowering. Store instructions in compact arenas. Backend lowering may erase a fact it cannot represent. An unconditional optimizer assumption requires a proof for the backend's exact scope.
5. **Target adapter, object, and link.** Lower one declared internal calling convention and the small trusted host ABI. Emit objects with deterministic symbols, relocations, and source mappings. Link against a pinned, version-identified trusted system toolchain and explicit runtime objects. Keep test builds and objects inspectable by ordinary ELF tools. Stage user FFI and ABI stabilization after v0.

Retain source IDs and layout/debug side tables separately where doing so preserves the same diagnostics and executable behavior. In the executable path, discard full-fidelity syntax and checked bodies as soon as their dependencies have been recorded. A check request and a build request still consult the same source revision, name resolution, and type/ownership/effect rules. [Compilation performance](compilation-performance.md), [LLM integration](llm-integration.md).

## Native backends

| Candidate | Engineering evidence and limits | Trial |
| --- | --- | --- |
| Cranelift native object emitter | Rust-native integration and a documented object API. Its lowering and register allocation are organized for fast compilation, with research measurements on Wasm workloads. Check emitted SIMD, aggregate calls, trap mappings, debug support, code quality, and link behavior on the actual AOT target. | Provisional v0 backend. Integrate after the same defined-semantics tests pass and native AOT scope is adequate. |
| LLVM | Its IR and mature optimization passes offer vectorization, alias-analysis metadata, optimization remarks, and summary-based ThinLTO. LLVM also increases binding, packaging, and toolchain costs. Its poison, alias, overflow, pointer, and floating-point semantics make faithless lowering especially costly. | Evaluate `-O0` and `-O2` equivalents with retained checks and matched semantics. Select instead of Cranelift if code quality or platform requirements justify its verified end-to-end cost. Evaluate ThinLTO later for measured cross-package gaps. |
| QBE | Small SSA-oriented backend with direct C ABI conveniences. Its own CoreMark release results explain a remaining gap in inlining and depend on source edits to meet the project's stated target. Current suitability for vector kernels and debug/target needs requires direct inspection. | Compare common scalar/control-flow cases and flag unsupported features. Candidate for a small baseline, without keeping a second maintained adapter by default. |
| Direct native emission | Could pay less startup and translation overhead for a narrow subset. Fast instruction selection alone would leave data placement, good registers, correct unwind/debug tables, and processor variability to Segel. | Revisit only if backend latency materially dominates after object and linker improvements. |

The first backend study uses scripted or handwritten IR fixtures for the common subset before building a production frontend. Cover integer branches and arithmetic, bounds and failure paths, borrowed and disjoint buffer loops, a by-value aggregate ABI call, relocations, and self-contained programs with many small functions. Run the same result and trap oracle and instrument translation, backend wall and CPU time, peak RSS, object bytes, linking, and executable latency. Build cold and warmed, run across multiple controlled trials, and inspect assembly when an implementation fails a workload. Record feature coverage separately from scalar throughput. Correct the adapter or narrow the evaluated implementation scope if a backend cannot preserve an observable requirement. [Cranelift ObjectModule](https://docs.rs/cranelift-object/latest/cranelift_object/struct.ObjectModule.html), [Cranelift performance report](https://bytecodealliance.org/articles/wasmtime-10-performance), [LLVM language reference](https://llvm.org/docs/LangRef.html), [Clang ThinLTO](https://clang.llvm.org/docs/ThinLTO.html), [QBE 1.3 release notes](https://c9x.me/compile/release/qbe-1.3.html).

## Optimization and validation

The native differential suite also runs the established backend's ordinary
source fixtures through the verified IR, both interpreter modes, shared
Cranelift and LLVM. It compares the independent evaluator's complete return or
trap, including trap bytes in the executable. Wide enums with
unpacked struct and nested enum payloads use shared IR through both native
adapters. Differential tests cover snapshots, payload projection, propagation,
and wide arguments and returns across mixed-backend call boundaries.
Moving an affine payload consumes the variant after checking its
discriminant. The verifier rejects transferring the same payload twice.
Copyable enum arrays and slices use the same checked stride in the
interpreter and both native adapters. Inline elements store two words,
and wide elements retain canonical zeroed padding.
The frontend and verifier derive layouts for structs and enums with the
same bounded graph evaluator. It checks cycles that cross both types and
derives copyability and physical field offsets throughout the graph.
Wide enum construction can write directly into the caller's return
storage. Assigning a wide call result can target the local slot once
evaluation of all arguments is complete.

Start with CFG simplification, constant folding, removal of dead total operations, scalar replacement of local aggregates, bounded range proofs for checks, and redundant copy elimination. Implement reusable intraprocedural proofs before interprocedural search. A fast fallback retains checks or uses scalar code when proof budgets are exhausted. Treat checked arithmetic, allocation failure, and externally observable actions according to the formal specification. Surface optimization evidence through reproducible remarks and disassembly, separate from the correctness diagnostics used in the edit loop.

The shared IR represents scoped typed allocation and release explicitly.
Scoped slice views reuse the checked borrow instruction and bind the
resulting pointer and length to a lexical view. Leaving the scope drops
that binding without releasing or copying the underlying storage.
Allocation checks the module's byte limit before computing the storage
size. Views carry an element count. The verifier admits zero-initializable
elements and follows the allocation origin through borrows and
checked addresses, requires the owner to be live at each use, and checks
for outstanding allocations at each return. Release is idempotent so that
one scope exit can cover paths with and without an early `free`.
Recoverable allocations branch immediately on their checked success result.
The ownership verifier admits the allocation and its derived views only
along the successful edge.
An optional project heap budget limits simultaneous live bytes across
calls. The model and interpreter update it on allocation and release.
The native linker supplies an initial budget to the shared startup
assembly only for projects that set a budget.

Affine locals use a consuming IR instruction. The verifier propagates
moved slots and values through normal control-flow edges and checks
transfers at calls, assignments, and returns. Direct field projections
can inspect an available affine local. Both native adapters use the
existing aggregate ABI for these moves, and the interpreter marks a
moved slot unavailable in failure reports.

Shared native executable builds follow direct calls from the checked entry
before assigning reachable functions to objects by backend and optimization
level. Every declared function still goes through checking and IR verification.
A direct call across objects adds an import to the
caller and an export to the callee's object. The program entry is also
exported for the runtime. Private definitions remain available for
optimization within their own object.

An explicit LLVM island can add small direct callees and a unique
caller to the root within a fixed instruction and function budget.
A persistent project session can reuse its most recent exact LLVM
object at each optimization level. The cache compares the emitted
LLVM source and the pinned compiler identity. Compilation still
regenerates shared IR and Cranelift objects and links every build.
[Island and object reuse measurements](../benchmarks/structs/README.md#process-local-llvm-object-reuse).

Wide struct calls use caller-owned return storage. An assignment can
use its frame local as the return slot, with a completed value becoming
available only on normal return. By-value arguments retain snapshots.

Avoid a proliferation of default tuning levels. Provide one named optimized build configuration and an unoptimized validation/debug configuration over identical semantics. Interprocedural specialization, cross-package inlining, vector transformation, or richer IR require measured coverage, build-time/code-size budgets, and evidence that they improve the eligible workload with all safety checks retained. Begin with an empirical sensitivity study that adds and subtracts one pass at a time and records the affected functions. CPU or target features influence instruction selection and cost assumptions, never change whether safe code is valid. [Execution performance](execution-performance.md).

Use verified IR invariants and semantic differential tests on checked graphs, unoptimized code, and optimized binaries. Use exhaustive small-width mathematical tests and fixed-width boundary suites for checked arithmetic, wrapping operations, and comparisons. At the first implementation milestone include an independent core evaluator and tests that compare its return, first trap class and site, and ordered host events against other execution paths. Fuzz program generation within the defined safe subset and minimize divergences. Check backend-lowering rules with exhaustive or solver-backed validation when the domain is tractable. Run costly validation in CI or development, outside the standard build path. Alive2 is a precedent for bounded LLVM translation validation and a possible verifier for LLVM-specific rules. Cranelift's instruction-selection research verifies selected upstream patterns and motivates testing Segel's adapter independently. [Alive2](https://github.com/AliveToolkit/alive2), [independent Cranelift instruction-selection validation](https://cfallin.org/pubs/asplos2024_veri_isle.pdf), [Csmith differential testing](https://www.flux.utah.edu/paper/yang-pldi11/).

## Self-hosting and thresholds

The Rust implementation establishes an independent specification oracle, target adapter tests, and stable artifact formats before any rewrite. A future Segel compiler first has to cover deterministic development tooling, parsing, compact arenas, diagnostics, file I/O, enough standard library, and useful performance for itself. It can initially share a backend via a narrow, versioned interface. Build a stage-1 Segel compiler with stage 0. Use stage 1 to rebuild stage 2, then use stage 2 to rebuild stage 3. Compare normalized artifact hashes for stages 2 and 3 and compare their conformance results against the independently tested stage 0. Keep the Rust bootstrap materials available to check for common inherited defects and measure the maintenance burden.

Backend and IR rankings above are engineering hypotheses. A single executable backend on one target, typed CFG scope checks, and a reproducible native interface are achievable milestones. Two independent highly optimized backends, fully verified compilation, transparent whole-program layout changes, and self-hosting are separate research and feasibility decisions. Revisit the provisional choice on measured parity gaps, unmet safety/ABI obligations, or silicon/target expansion. [Benchmark methodology](benchmarking.md), [roadmap](roadmap.md).
