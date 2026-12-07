# Scalar checksum pilot

The program performs 12 million dependent U32 updates over a fixed seed using shifts, XOR and wrapping addition. An independent Python oracle computes the full expected checksum before any timing. Each built executable checks that value and exits successfully. Every shift count is in range and the induction index cannot overflow. The task exercises comparison and scalar code generation with little memory traffic. It cannot establish results for allocation, SIMD, compilation reuse or generation.

Run the pilot on x86-64 Linux with the Segel release binary, GCC, Clang, Rust and known Goose, Zig and QBE releases:

```sh
cargo build --release --locked -p segel
python3 benchmarks/scalar/run.py --segel target/release/segel \
  --goose /path/to/goose --zig /path/to/zig --qbe /path/to/qbe
```

The [current raw results](current-results.json) were measured at compiler SHA-256 `60bf7d3a…7331e3ed`, Cranelift 0.138.1, GCC 16.2.1, Clang 23.1.3, Rust 1.99.0, Goose v2026.5, Zig 0.17.1 and a QBE 1.3 build from its release source. The machine was an Intel Core Ultra 5 125H at Linux CPU 0, running Linux 7.2.11. The governor was `powersave`; the recorded run ended at about 4.50 GHz. The Segel source now uses the concise surface spellings (typed literals, inferred bindings and an unbraced guard); rebuilding it produces the same executable bytes as the earlier explicit spelling, so the measured program is unchanged. The QBE release archive SHA-256 was `d587905d620dc5e1d2bfa7c2cc642b9b837aa89a3188c6e37b53d756cf66e320`. [QBE release](https://c9x.me/compile/release/qbe-1.3.html).

| Lane | Build median (ms) | Executable median (ms) | Build max RSS median (MiB) | Executable bytes |
| --- | ---: | ---: | ---: | ---: |
| Segel, Cranelift speed | 9.70 | 19.13 | 21.29 | 4,872 |
| Segel, Cranelift unoptimized | 9.81 | 19.32 | 21.29 | 5,016 |
| Rust | 46.24 | 21.30 | 113.89 | 4,529,184 |
| Goose | 53.49 | 19.49 | 47.44 | 80,400 |
| C | 18.91 | 19.08 | 39.56 | 9,152 |
| C++ | 20.02 | 19.30 | 43.99 | 9,160 |
| Zig ReleaseSafe | 12,181.37 | 26.57 | 358.11 | 3,738,608 |
| Handwritten LLVM IR | 22.42 | 21.09 | 88.13 | 4,904 |
| Handwritten QBE IR | 4.39 | 19.07 | 21.29 | 8,896 |

The medians are from 12 interleaved blocks after one provisioning block. A fresh compiler process and output path are used on each repeat, with the same page cache and each toolchain's configured caches across blocks. Build time includes linking. The LLVM and QBE controls start from equivalent handwritten IR and reuse a preassembled startup object. They set reference points for backend and link cost, with different frontend and link work. Build RSS is the largest phase's Linux `wait4` high-water value. All execution RSS values hit the same 21.29 MiB harness floor and lack resolution for this workload.

The Zig build outcome includes the actual CLI and selected single-CPU/cache setup. Its build time calls for phase investigation rather than a compiler-wide ranking. Runtime differences in this one kernel are descriptive. Future comparisons need independently comparable mode settings, memory workloads and uncertainty estimates. Segel's native disassembly exposed a redundant overflow branch on the compiler-generated range latch. Because a valid iteration always has `index < bound`, it can use a mathematically proved increment without changing checked source arithmetic.

The [initial raw results](initial-results.json) are retained from revision `3a7d351`, where the same lanes measured 8.46 ms build and 19.72 ms run for Segel. The current compiler does more checking and measured 9.70/19.13 ms on this run. The difference is within the variation of a single-kernel pilot and is not evidence of a regression or improvement by itself.

## Range latch follow-up

The [paired follow-up](range-proof-results.json) compared the release compiler at `25a7a1d` with the same code plus the range latch proof. The benchmark input, oracle and CPU were identical. The main function shrank from 132 to 88 bytes, and the build medians were 7.716 and 7.759 ms over 24 paired blocks. Run medians were 19.039 and 19.006 ms. This establishes a code-size improvement and no material runtime gain in this sample.

Build the two compiler revisions separately and pass their binary paths to `python3 benchmarks/scalar/compare_range.py BEFORE AFTER` to repeat the paired check.
