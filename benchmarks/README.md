# Segel benchmarks

Segel measures how much work it takes to get from a task to a validated
program, and how that program builds and runs. Each benchmark documents its
own workload, correctness oracle, toolchain, and measurement conditions.

## Native execution

| Workload | What it measures |
| --- | --- |
| [Scalar checksum](scalar/) | Dependent integer operations, compiler time, and native runtime |
| [Packet table and optimization islands](structs/) | Nested aggregate updates, selective LLVM builds, and LLVM object reuse |
| [Binary record parser](binary/) | Multi-module slice access, mixed endianness, and verified record-window checks |
| [Hosted stream filter](streams/) | Whole-input validation, partial transfers, and the effect of vector stores |
| [Backend controls](hybrid/) | Fixed frames, packed records, scoped allocation, and native backend selection |
| [Byte initialization](bytes/) | Authored tokens, build time, and ELF size for fixed arrays |

## Development and model workflows

| Benchmark | What it measures |
| --- | --- |
| [Persistent sessions](session/) | Discovery, incremental body edits, interpreter feedback, and native crossover |
| [Semantic construction](construction/) | Typed obligations, transaction cost, shared IR refresh, and native validation |
| [Model development cost](llm-devcost/) | Matched hosted and local workflows, visible repairs, and independent holdouts |
| [Verified corpus](llm-devcost/corpus/) | Reproducible training examples, repair pairs, and evaluation fixtures |
| [Source authoring](authoring/) | Tokenizer counts for equivalent checked source forms |
| [Hosted stream authoring](streams/authoring/) | Body and expression repair through source and project sessions |
| [Local decoder generation](generation/) | Six-language generation, repair, and native validation on an independent oracle |

Compare lanes within the same experiment. Reports record CPU affinity,
tool versions, flags, cache conditions, failed attempts, and raw timings as
available. Compiler CPU time, compiler-process peak RSS, executable peak RSS,
and end-to-end model latency measure different costs. Published model usage
includes only metrics reported by the provider.

[Benchmark protocol](../design/benchmarking.md)
