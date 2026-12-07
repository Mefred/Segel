# Benchmarks

These pilots are deliberately small and retain their raw samples. They support specific claims about the current implementation; they do not establish a general language ranking or an end-to-end LLM advantage.

| Directory | Measures | Status |
| --- | --- | --- |
| [`scalar`](scalar) | Native build time, executable time, compiler and executable peak memory, and executable size for a 12-million-iteration checksum kernel, against Rust, Goose, C, C++, Zig, LLVM IR and QBE controls | Measured at compiler `02d16d5f` |
| [`structs`](structs) | Native packet-table timing and memory across the six language baselines | Measured at compiler `02d16d5f` with checked nested structs |
| [`binary`](binary) | Two-module binary record parser with endian loads, slices and wrapping rotations, against C, C++, Rust, Zig and Goose | Measured at compiler `02d16d5f` |
| [`streams`](streams) | Build, execution, native memory and partial-transfer behavior for a streamed ASCII filter | Measured at compiler `02d16d5f` against C, C++, and Rust |
| [`bytes`](bytes) | Authored tokens, native build time and ELF size for fixed byte initializers | Measured at compiler `02d16d5f` against element-wise initialization |
| [`session`](session) | Fresh, edited and cached checks of a generated 1,001-function module; project context, edits and session memory at three project sizes | Measured at compiler `02d16d5f` |
| [`authoring`](authoring) | Authored source tokens for paired Segel forms across three tokenizers | Counts reproduced at this snapshot |
| [`construction`](construction) | Typed holes, scoped edit scaling, tokenizer costs, matched full-function and scaffolded model generation, and paired native runtime and RSS | Deterministic mechanisms remeasured at `02d16d5f`; model pilots archived, with no successful model task |
| [`generation`](generation) | Local-model generation, build, validation and one repair on a single decode task | Measured pilot with Qwen2.5-Coder 1.5B; no validated candidate |

All timing results require the machine, toolchain versions, CPU affinity and recorded raw samples to be read together. The scalar, structs, binary, streams, bytes and session results were recorded on CPU 0 under the `powersave` governor because absolute latencies move with power management. The token counts use pinned tokenizer vocabularies and are sums of separately encoded complete files.

Compiler and executable peak memory in the refreshed native pilots comes from [`tools/peak-rss.c`](tools/peak-rss.c), which reads the target process's own `VmHWM`. Linux `wait4` high-water values include a floor inherited from the Python launcher and are not used for the small freestanding executables. Archive files retain the earlier `wait4` fields for provenance.

The [benchmark protocol](../design/benchmarking.md) defines the broader evidence required for release claims. The [implementation log](../PROGRESS.md) records which tests and pilots have actually passed.
