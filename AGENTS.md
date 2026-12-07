# Segel engineering instructions

Segel is a general-purpose native systems programming language engineered for LLM-generated software. Implement the initial compiler in Rust after completing the design phase.

Minimize the total computational cost and elapsed time from an LLM receiving a programming task to producing a correct, highly optimized native executable. Account for generation, editing, compilation, validation, and retries. Evaluate runtime performance, memory consumption, token efficiency, compilation speed, and correctness together. Quantify cross-metric effects and explicitly resolve conflicts against the end-to-end objective while preserving correctness and safety.

## Design phase

Complete a multidisciplinary design before implementing the compiler. Keep detailed work in separate documents under `design/`.

| Document | Required investigation |
| --- | --- |
| `design/syntax.md` | Minimize measured LLM tokenizer token counts, generation complexity, ambiguity, and error rates. Prefer canonical, familiar syntax over arbitrary character compression. Compare representative programs across relevant model tokenizers. |
| `design/execution-performance.md` | Investigate memory layout, alias analysis, SIMD, specialization, cache locality, instruction generation, parallelism, and optimization opportunities beyond conventional systems languages. |
| `design/memory-efficiency.md` | Investigate region-based allocation, data stacks, ownership inference, escape analysis, allocation elimination, compact representations, and predictable memory consumption. |
| `design/compilation-performance.md` | Design for extremely fast cold and incremental builds, parallel compilation, precise dependency tracking and invalidation, persistent compiler state, and low compiler memory consumption. |
| `design/llm-integration.md` | Investigate grammar-constrained generation, semantic editing, structured diagnostics, compiler-assisted generation, and token-efficient codebase representation. |
| `design/type-system-and-semantics.md` | Define static typing, inference, generics, effects, contracts, memory safety, concurrency safety, and precise program behavior. |
| `design/compiler-architecture.md` | Evaluate intermediate representations, optimization passes, native code generation, and a path to eventual self-hosting. Compare existing backends against Segel's requirements before selecting one. |
| `design/runtime-and-standard-library.md` | Minimize runtime overhead, hidden allocations, dependencies, and unnecessary abstractions. Document the costs of common operations. |
| `design/security-and-correctness.md` | Investigate capability-based permissions, static effect tracking, verification, and deterministic behavior. Define the safety guarantees and their enforcement. |
| `design/benchmarking.md` | Establish reproducible comparisons against Goose, Rust, C++, C, and Zig. Measure runtime, peak program and compiler memory, cold and incremental compilation latency, input and output token consumption across attempts, generation correctness, and total task-to-executable compute cost and elapsed time. |

## Evidence and benchmarks

- Investigate existing languages and compiler research, with particular attention to Goose. Cite sources, identify the assumptions behind their design decisions, and evaluate those decisions against Segel's workloads and objectives.
- Compare viable alternatives using quantitative analysis. Record assumptions, explicit trade-offs, implementation feasibility, and supporting evidence. Distinguish theoretical performance, estimated performance, and experimentally measured performance. Document uncertainty and specify how to validate consequential estimates.
- Record workloads, correctness criteria, safety guarantees, hardware, toolchain and model versions, tokenizers, prompts, compiler flags, cache conditions, and trial methodology. Report failed attempts, retries, and timeouts. Match behavior and safety guarantees across baselines where possible and disclose material differences. Preserve correctness and safety in every reported benchmark.

## Gate for compiler development

Before beginning production compiler development, complete the design studies and all four deliverables under `design/`.

- `architecture.md` integrates the selected language, compiler, runtime, and LLM workflows and resolves cross-cutting trade-offs.
- `language-specification.md` formally defines the grammar, static and dynamic semantics, and observable guarantees, including memory and concurrency behavior.
- `decisions/` records consequential decisions, alternatives, evidence, trade-offs, and conditions for revisiting them.
- `roadmap.md` defines implementation milestones, dependencies, and measurable acceptance criteria for correctness, safety, and performance.

During design, use isolated experiments to test assumptions. Defer compiler implementation until the gate is met.
