# Benchmarks

These pilots are deliberately small and retain their raw samples. They support specific claims about the current implementation; they do not establish a general language ranking or an end-to-end LLM advantage.

| Directory | Measures | Status |
| --- | --- | --- |
| [`scalar`](scalar) | Native build time, executable time, build RSS and executable size for a 12-million-iteration checksum kernel, against Rust, Goose, C, C++, Zig, LLVM IR and QBE controls | Measured at the current compiler |
| [`session`](session) | Fresh, edited and cached checks of a generated 1,001-function module | Measured at the current compiler |
| [`authoring`](authoring) | Authored source tokens for paired Segel forms across three tokenizers | Counts reproduced at this snapshot |
| [`generation`](generation) | Local-model generation, build, validation and one repair on a single decode task | Measured pilot with Qwen2.5-Coder 1.5B |
| [`construction`](construction) | Typed holes, scoped edit scaling, tokenizer costs, matched full-function and scaffolded model generation, and paired native runtime and RSS | Measured, with no successful model task in the pilot |
| [`structs`](structs) | Native packet-table timing and memory across the six language baselines | Measured with checked nested structs |
| [`bytes`](bytes) | Authored tokens, native build time and ELF size for fixed byte initializers | Measured against element-wise initialization |
| [`streams`](streams) | Build, execution, native memory and partial-transfer behavior for a streamed ASCII filter | Measured against C, C++, and Rust |

All timing results require the machine, toolchain versions, CPU affinity and recorded raw samples to be read together. The scalar and session results record the CPU governor and observed frequency because absolute latencies move with power management. The token counts use pinned tokenizer vocabularies and are sums of separately encoded complete files.

The [benchmark protocol](../design/benchmarking.md) defines the broader evidence required for release claims. The [implementation log](../PROGRESS.md) records which tests and pilots have actually passed.
