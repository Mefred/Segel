# Scalar checksum pilot

The program performs 12 million dependent U32 updates over a fixed seed using shifts, XOR and wrapping addition. An independent Python oracle computes the full expected checksum before any timing. Each built executable checks that value and exits successfully. Every shift count is in range and the induction index cannot overflow. The task exercises comparison and scalar code generation with little memory traffic. It cannot establish results for allocation, SIMD, compilation reuse or generation.

Run the pilot on x86-64 Linux with the Segel release binary, GCC, Clang, Rust and known Goose, Zig and QBE releases:

```sh
cargo build --release --locked -p segel
cc -std=c23 -O2 -Wall -Wextra benchmarks/tools/peak-rss.c -o /tmp/segel-peak-rss
python3 benchmarks/scalar/run.py --segel target/release/segel \
  --goose /path/to/goose --zig /path/to/zig \
  --qbe /path/to/qbe --peak-rss /tmp/segel-peak-rss
```

The [current raw results](results-02d16d5f.json) were measured at compiler SHA-256 `02d16d5f…88f346`, Cranelift 0.138.1, GCC 16.2.1, Clang 23.1.3, Rust 1.99.0, Goose v2026.5, Zig 0.17.1 and a QBE 1.3 build from its release source. The machine was an Intel Core Ultra 5 125H at Linux CPU 0, running Linux 7.2.11. The governor was `powersave`; the recorded run ended at about 4.48 GHz. The Segel source uses the concise surface spellings (typed literals, inferred bindings and an unbraced guard); rebuilding it produces the same executable bytes as the earlier explicit spelling, so the measured program is unchanged. The QBE release archive SHA-256 was `d587905d620dc5e1d2bfa7c2cc642b9b837aa89a3188c6e37b53d756cf66e320`. [QBE release](https://c9x.me/compile/release/qbe-1.3.html).

| Lane | Build median (ms) | Executable median (ms) | Compiler peak (MiB) | Executable peak (KiB) | Executable bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Segel, Cranelift speed | 8.77 | 19.27 | 6.91 | 12 | 4,872 |
| Segel, Cranelift unoptimized | 9.60 | 19.28 | 6.54 | 12 | 5,016 |
| Rust | 44.22 | 21.60 | 116.73 | 2,336 | 4,529,184 |
| Goose | 51.61 | 19.62 | 9.48 | 2,324 | 80,400 |
| C | 17.61 | 19.26 | 3.61 | 12 | 9,152 |
| C++ | 19.75 | 19.24 | 3.61 | 12 | 9,160 |
| Zig ReleaseSafe | 11,848.91 | 26.94 | 357.93 | 492 | 3,738,696 |
| Zig ReleaseSafe, `-fstrip` | 2,804.35 | 21.50 | 150.62 | 432 | 300,664 |
| Handwritten LLVM IR | 20.91 | 21.16 | 88.08 | 12 | 4,904 |
| Handwritten QBE IR | 4.22 | 19.07 | 4.30 | 12 | 8,896 |

The medians are from 12 interleaved blocks after one provisioning block. A fresh compiler process and output path are used on each repeat, with the same page cache and each toolchain's configured caches across blocks. Build time includes linking. The LLVM and QBE controls start from equivalent handwritten IR and reuse a preassembled startup object. They set reference points for backend and link cost, with different frontend and link work. Peak values come from a separate `VmHWM` sample of the compiler or executable process itself. The C, C++ and hand-written IR lanes link freestanding against the Segel startup object, so their executable peak stays near the same floor as Segel; the Rust, Goose and Zig lanes carry their standard runtime and unwinding machinery. The raw archive still records `wait4` high-water values, which include the Python launcher's floor and are unsuitable for comparing small executables.

The Zig build outcome includes the actual CLI and selected single-CPU/cache setup. The stock `ReleaseSafe` build spends most of its time producing panic, DWARF and symbolization machinery for this tiny program; `-fstrip` removes most of that output and cuts the build to 2.8 s. `ReleaseFast` is faster still but changes the checked-arithmetic guarantee, so it is not used as the matched lane. The Zig numbers describe these pinned cache and CPU conditions and are not a compiler-wide ranking. Runtime differences in this one kernel are descriptive. Future comparisons need independently comparable mode settings, memory workloads and uncertainty estimates.

Segel's native disassembly exposed a redundant overflow branch on the compiler-generated range latch. Because a valid iteration always has `index < bound`, it can use a mathematically proved increment without changing checked source arithmetic.

The [initial raw results](initial-results.json) are retained from revision `3a7d351`, where the same lanes measured 8.46 ms build and 19.72 ms run for Segel. The previous current run at `60bf7d3a` measured 9.70/19.13 ms and is retained as [`current-results.json`](current-results.json). The present compiler measured 8.77/19.27 ms. These differences are within the variation of a single-kernel pilot and are not evidence of a regression or improvement by themselves.

## Range latch follow-up

The [paired follow-up](range-proof-results.json) compared the release compiler at `25a7a1d` with the same code plus the range latch proof. The benchmark input, oracle and CPU were identical. The main function shrank from 132 to 88 bytes, and the build medians were 7.716 and 7.759 ms over 24 paired blocks. Run medians were 19.039 and 19.006 ms. This establishes a code-size improvement and no material runtime gain in this sample.

Build the two compiler revisions separately and pass their binary paths to `python3 benchmarks/scalar/compare_range.py BEFORE AFTER` to repeat the paired check.
