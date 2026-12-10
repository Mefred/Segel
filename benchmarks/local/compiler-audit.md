# Compiler audit baseline

The starting revision was `3545cc29441dc0890dc014649c3741c86d64e343` on
x86-64 Linux with an Intel Core Ultra 5 125H. Rust 1.99.0 built the release
compiler with `cargo build --release --locked -p segel`. The binary SHA-256
was `f44d647247a3102b5d2ee4d32a6cf7fd0a44cd5098689f8e0175e1da374b79e5`.

`cargo test --workspace --locked` passed. The same suite with
`--all-features` passed with 13 ignored tests across the LLVM and hybrid
lanes. A separate clean all-feature build of reflog revision `7495d42`
failed 32 of 53 native differential tests. Its shared Cranelift emitter
allocated `element_width_bits` bytes regardless of length, recorded length
zero, substituted aggregates with scalar types, and attempted widening via
`ireduce`. The installed Cranelift 0.138.1 implements `sextend` and
`uextend`, and the new emitter exercises both instructions.
[Cranelift instruction reference](https://docs.rs/cranelift-codegen/0.138.1/cranelift_codegen/ir/trait.InstBuilder.html).

## Performance

The existing benchmark scripts checked output against their independent
oracles and recorded raw samples, commands and tool versions. The scalar and
struct pilots pinned CPU 4 with 12 measured blocks and one initial block.
Compiler builds and the desktop could contend for shared resources. The
ptrace-based RSS helper was blocked inside the sandbox. The raw wait4 values
have a parent memory floor, so they are retained for provenance only.

- Scalar Segel speed measured 11.34 ms median build time and 19.24 ms median
  running time. C measured 19.43 ms build and 19.29 ms run. Rust measured
  52.06 ms build and 24.54 ms run. See the raw data for Goose, C++, Zig and
  the handwritten-LLVM control. [Scalar samples](audit-3545cc2/scalar.json).
- The aggregate packet-table pilot used the same compiler and stock comparison
  lanes. [Struct samples](audit-3545cc2/structs.json).

The shared IR milestone retains the established Cranelift route for the full
language profile. Shared Cranelift and LLVM measure the scalar and local
fixed-array subset until the remaining semantic representations are available.

The streaming pilot checked every output against the hash of the uppercased
8 MiB payload and checked partial writes. It measured 26.72 ms to build and
60.96 ms to run Segel on CPU 5, compared with 52.90 ms and 24.26 ms for C
and 105.00 ms and 4.61 ms for Rust. Measured Segel peak RSS was 7,600 KiB
for the compiler and 32 KiB for the executable. The profile is consistently
slower on this streaming workload despite the small executable RSS.
[Streaming samples](audit-3545cc2/streams.json).

For the struct workload, Segel took 11.44 ms to build and 5.60 ms to run,
compared with 59.99 ms and 3.29 ms for C and 69.21 ms and 2.31 ms for Rust.
The comparable stripped Zig and Goose executables took 1.89 ms and 2.15 ms.

The local Ollama source-edit baseline used Qwen2.5-Coder 3B on three introductory
tasks. All three passed in four total attempts. The run took 129.51 seconds
including repairs, checks, builds, and executions. The tasks have only
single program-level outcome checks and the experiment has a single model
and one trial per task. [Raw Ollama results](audit-3545cc2/qwen25-coder-3b.json).

The existing multi-module binary parsing pilot ran 12 measured blocks on CPU
6 with its own parser oracle across Segel, C, C++, Rust, Zig, and Goose. The
sandbox restricted the separate RSS helper for this run.
[Binary parser samples](audit-3545cc2/binary.json).
