# Benchmark methodology

Status: initial protocol. The tokenizer pilots, the scalar, packet-table, binary-parser, hosted-stream, byte-initializer and session pilots, and the local-model generation and repair pilots are measurements. The full cross-language runtime comparison remains open for the higher-level surface features that the current compiler does not implement, and the model pilots produced no validated candidate for their tasks.

## Primary endpoints

A trial begins when the orchestrator receives a task and ends when a native executable passes independent correctness and safety gates and meets the predeclared runtime and memory envelope. Count generation, edits, tool calls, compilation, linking, validation, retries and waits, including the final optimized build. Measure actual wall time separately from aggregate CPU core-seconds, accelerator device-seconds where visible, and calibrated energy where available. Report model input, cached input, output and reasoning tokens where returned, and billed cost with dated pricing. Record inaccessible model compute as missing. Keep deployment workload and toolchain provisioning as explicit separate scenarios.

Report success probability by deadline and restricted mean time E[min(T, B)] at budget B, using T = infinity for failures. Report aggregate compute and tokens per validated success and the separate cost of failed trials. Report first-pass, first-build and first-oracle success, plus successful-trial latency quantiles alongside failure counts. No qualifying successes means the per-success estimator is undefined. Safety and correctness are hard constraints, then compare the remaining metrics as a Pareto frontier.

In an illustrative equal-cost independent-retry model, expected cost is c/p for per-attempt cost c and success probability p. A syntax that cuts 9% of decoding tokens breaks even at a relative success rate of 0.91 if decoding dominates cost, or 0.964 if decoding is 40% of cost. Real attempts correlate, so use complete observed sessions. An extra optimizer cost ΔB saves total deployment time after N > ΔB/s runs when each run saves s > 0 seconds. Report that sensitivity separately from time to the validated executable.

## Workloads and oracles

Freeze fixtures, permissible algorithms, outcomes and budgets before evaluation. Use a matched-algorithm lane to isolate representation/codegen and an idiomatic lane to measure available engineering choices. Include greenfield generation and edits. Mark missing features unavailable in matched runtime comparisons and show their coverage in task outcomes.

| Workload | Representative fixtures | Independent oracle |
| --- | --- | --- |
| Checked array sum, search, byte filtering | Empty, short, non-multiple of SIMD width, hot cache and larger-than-cache data. Overlap and disjoint cases have explicit separate contracts. | Exact scalar results and first overflow location. A checked i32 sum starting with [2147483647, 1, -1] traps before its last item. |
| Length-prefixed binary frames | Parse into caller-owned storage. Exercise truncation, zero-length payloads, oversized lengths and malformed trailing records. | Separate byte-state machine with exact byte order, quota and malformed-input behavior. |
| Tagged event queue | Enum, separate arrays, compact structs or relative IDs, with mixed variants and round trips. | Ordered event trace and invalid or stale handle rejection. |
| Graph build and walk | CSR and pointer/ID adjacency lanes, cyclic and duplicate edges, varying graph size and degree. | Independently computed reachability and distance vector. Match construction and cleanup boundaries. |
| Retained objects and scratch | Interleave short-lived scratch and independently retained or removed objects. | Live-object trace, allocation charge, retained and peak memory, and separately mapped address space. |
| Streaming CLI filter | Bounded caller buffers, partial reads/writes, absent authority and explicit I/O errors. | Exact outputs and host-call policy trace. Never assume a write is complete. |
| Incremental package graph | 1/20/200 modules, chains and wide graphs, comment/body/interface/generic edits, dependency removal. | Compare every incremental build or diagnostic with a clean build. Count invalidated queries and objects. |
| Parallel reduction and jobs | After concurrency is specified, fixed work, uneven work and worker failure cases. | Serial reference where required, specified permitted traces, ownership transfer and joining. |

Use seeded property tests, mutation testing of the oracle and hidden boundary tests maintained independently from generated solutions. Keep private variants to reduce leakage. A test pass establishes evidence within its coverage. [EvalPlus](https://proceedings.neurips.cc/paper_files/paper/2023/hash/43e9d647ccd3e4b7b5baab53f0368686-Abstract.html) and [SWE-bench](https://arxiv.org/abs/2310.06770).

The construction study compares two full-function tasks across all six source languages and a prefix graph lane. A separate matched sketch trial compares source expression substitution with revisioned semantic filling. Publish both results separately. Supplied outlines and trusted runner code have different roles from model-authored solutions. Charge the exact outline, model-facing projection and diagnostics included in the prompt. Keep whole module, focused source and graph context counts separate. [Experiment protocol and raw samples](../benchmarks/construction/README.md).

## Baselines and fairness

Pin source revisions and executable digests for Segel, aardappel/Goose, Rust, C++, C and Zig, together with the target/features, standard libraries and linker. Use the same Clang family release for the primary C/C++ pair and cross-check GCC where a major conclusion depends on backend behavior. Publish exact invocation and input conditions.

| Baseline | Required lanes |
| --- | --- |
| Goose | Full C/AOT path includes the Goose frontend, emitted C, C build and link. Report the TinyCC in-process compile/run track separately from delivered executables. |
| Rust | Ordinary safe code and optimized explicit arithmetic policy. Use a separately labeled Cranelift lane if available at the pinned revision. |
| C++ | Match bounds, arithmetic, lifetime and error behavior with checked APIs. Separate idiomatic and tuned variants. Match verified input preconditions. |
| C | Match explicit checks and failure behavior. Validate with a reference and separately instrumented safety runs. Report that checks and tests do not establish a static language-wide memory-safety guarantee. |
| Zig | Use a checked release profile and explicit arithmetic/error semantics. Record any target- or toolchain-dependent gap. |
| Segel | Include check-only, native build and optimized execution. Profiles preserve the same semantic and safety checks. |

Publish guarantee gaps for each fixture, including unsafe operations, overflow policy, failure order, bounds checks, input validation, concurrency, floating point and allocation quotas. A genuinely weaker guarantee in a compared lane cannot substantiate a headline win. Record such experiments separately. Goose's own measurements show representation opportunities in its selected workloads and timings under specific C toolchains. Independently rerun pinned cases and document differences. [Goose benchmark results](https://aardappel.github.io/goose/bench/results.html), [benchmark design](https://aardappel.github.io/goose/bench/design.html).

## Whole-program authoring comparison

The [surface study](experiments/surface-study.md) supplies four complete programs in the core and surface plus Rust, Goose, C, C++ and Zig. Preserve stock/library boundaries and count all authored adapters and capability, ownership, error and test code with at least two tokenizer families. Report per-task results, source size, equivalence domain and runtime guarantee differences. The original pilot built the comparator binaries and counted the spec-reviewed Segel sources. The implementation log tracks subsequent native coverage. Host capabilities and temporary array-literal borrows still block parts of the original set. Repeat the executable comparisons on held-out native workloads and multi-file edits, recording documentation, tool context, retries, first-pass validity, and first-wrong or stale-loan error categories. [Implementation log](../PROGRESS.md).

## Native measurement

1. Record CPU, affinity, parallelism, SMT, frequency, kernel, RAM, cache conditions, dependencies and source/input hashes. Distinguish compiler cold state, fresh process, warm page cache and truly cold filesystem. Report toolchain provisioning separately.
2. Measure uninstrumented end-to-end commands and isolated frontend, checking, passes, backend, linker, startup, throughput, and cleanup where available. Report one-worker and fixed parallel builds, no-op rebuild, body/interface/generic edits and high fan-out changes. Compare clean and incremental artifacts.
3. Validate each executable or batch. Randomize and interleave configurations across independent processes. Start with a 20-block variance pilot, prespecify target precision and maximum sample count, then report median, p95, per-input ratios and paired hierarchical confidence intervals. A ±5% 95% interval is a planning precision target for major native ratios. Retain failed and noisy runs and disclose any predeclared exclusions. [Mytkowicz et al.](https://sape.inf.usi.ch/publications/asplos09.html), [Kalibera and Jones](https://kar.kent.ac.uk/33611/).
4. Report per-process and process-tree RSS, build CPU time, executable peak and retained RSS, allocated/charged and mapped bytes, page faults, code/data size and optionally hardware counters. Use group accounting where available and document fallback measurement. Publish inclusive and steady-state metrics for setup- or teardown-heavy workloads.

## Generation and editing measurement

Pair tasks by model, language, intervention and replicate. Pin model snapshots, decoding parameters, seeds where supported, tool and prompt budgets, documentation, model context, cache conditions and the orchestrator. Record exact prompts, responses and tool events under approved data policy. Compare common tools across languages and best available tools separately. Include plain edits, diagnostics, context selection, semantic edits, constrained generation, and combined modes as distinct ablations. Compare equal documentation budget with documentation-rich conditions to expose familiarity effects. Keep agent and compiler revisions immutable within each run.

Use at least 30 independent tasks per major lane for the variance pilot, spanning at least two model/tokenizer families where available. Size confirmatory runs for a prespecified minimum useful effect after measuring paired variance. Treat tasks, not correlated retries, as top-level resampling units. Distinguish syntax rejection, type/loan/effect rejection, wrong output, safety failure, unavailable feature, timeout, provider/infrastructure failure and validated success. Save per-turn durations, reasoning/output/input token observations, cache hits, attempts and tool calls.

Archive raw attempt JSONL and native-run CSV with config, source, toolchain, fixture and command output hashes. Include run status, phase timestamps, process-tree memory, resource totals and method for missing data. Publish sensitivity across task categories and budgets. Display feasibility targets and measurements separately.

The [tokenizer pilot](experiments/tokenizer-study.md), [execution probe](execution-performance.md), [memory model](memory-efficiency.md) and [runtime probe](runtime-and-standard-library.md) provide initial mechanism evidence. The [scalar](../benchmarks/scalar/README.md), [packet table](../benchmarks/structs/README.md), [binary parser](../benchmarks/binary/README.md), [hosted stream](../benchmarks/streams/README.md), [byte initializer](../benchmarks/bytes/README.md), [session](../benchmarks/session/README.md), [construction](../benchmarks/construction/README.md) and [authoring](../benchmarks/authoring/README.md) pilots now provide measured Segel data. The deterministic construction mechanisms were remeasured at compiler `02d16d5f`; its model records and the local-model generation and repair records remain historical pilots with no validated candidate. Two measurement artifacts require care: `wait4` high-water memory carries the parent launcher's floor and cannot resolve small executables, so executable and compiler peaks come from the separate `benchmarks/tools/peak-rss.c` `VmHWM` helper; and Zig's default `ReleaseSafe` build spends most of its time producing debug/panic/symbolization machinery, so the toolchain lane records both the stock and `-fstrip` builds rather than presenting the default as a compiler-wide result. Full cross-language, feature-complete and end-to-end model-task tables remain open.
