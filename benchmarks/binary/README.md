# Binary record parser

This workload parses a packed 16-byte record stream with mixed endianness. It exercises a two-module Segel project, shared slice parameters, little- and big-endian word loads, a nested struct return, wrapping addition and full-width rotation. The application fills an 8,192-byte seeded buffer, parses it for 4,096 rounds, and checks the summary fields against an independently computed oracle.

Each record occupies 16 bytes:

| Offset | Field | Encoding |
| ---: | --- | --- |
| 0 | `id: u32` | little-endian |
| 4 | `kind: u8` | low three bits used |
| 6 | `length: u16` | little-endian |
| 8 | `word: u32` | big-endian |
| 12 | `tail: u16` | little-endian |

For every record with `kind < 4`, the parser adds `id` and `length` to `total`, adds `rotate_left(word, tail & 31)` to `mix`, and increments `count`. For `kind == 4`, it adds `tail` to `total`. Other kinds are ignored. All accumulation is explicitly wrapping. The 8,192-byte buffer holds 512 records per round; 4,096 rounds produce 2,097,152 records. The oracle values are `total = 3,591,372,800`, `count = 1,048,576` and `mix = 2,290,089,984`.

A separate 256-byte, one-round fixture checks `total = 2,271,587,080`, `count = 8` and `mix = 715,997,615`. The runner evaluates it through `segel eval verify.sgproject`, checks both the project and a generated single-file control, and requires every built executable to exit zero after validating the hardcoded oracle.

| Lane | Build median (ms) | Runtime median (ms) | Compiler peak (KiB) | Executable peak (KiB) | Executable bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Segel, two-module project | 9.239 | 5.936 | 7,672 | 20 | 6,200 |
| Segel, single-file control | 9.149 | 5.965 | 7,444 | 20 | 6,208 |
| Segel, no optimization | 8.850 | 6.929 | 7,132 | 20 | 6,232 |
| C | 37.364 | 1.321 | 3,712 | 1,632 | 15,976 |
| C++ | 111.795 | 2.036 | 3,780 | 4,108 | 16,032 |
| Rust | 61.831 | 1.497 | 129,688 | 2,296 | 4,530,656 |
| Zig `ReleaseSafe` | 11,582.608 | 1.421 | 367,752 | 500 | 3,738,624 |
| Zig `ReleaseSafe`, `-fstrip` | 2,719.412 | 1.171 | 154,468 | 440 | 300,920 |
| Goose | 80.431 | 2.827 | 10,396 | 2,376 | 80,400 |

Twelve shuffled blocks followed one provisioning block on CPU 0 of an Intel Core Ultra 5 125H under `powersave`, using Linux 7.2.11 and glibc 2.44. Builds start a fresh compiler process and include linking. Each block uses a fresh output path, and compiler caches persist across blocks. The recorded run started at 4.5 GHz and ended at 3.4 GHz; absolute latencies move with the power state. GCC and G++ 16.2.1 use `-O2`. Rust 1.99.0 uses `-O` with overflow checks. Zig uses `ReleaseSafe`; the stripped lane removes debug and panic output but keeps the checked mode. Goose v2026.5 uses its default AOT profile. The C and C++ controls use ordinary unsigned arithmetic, while Segel, Rust and Zig use their explicit wrapping operations. Goose uses plain `u32` addition; its accumulated values stay within range on this input.

The two-module project and the generated single-file control differ by 0.03 ms, within the noise of this sample, so module separation and cross-module inlining are not a measurable cost here. Segel builds fastest and produces the smallest executable, by a wide margin. Its runtime is about 4.5× the C control, 4.0× Rust, 5.1× the stripped Zig lane and 2.1× Goose. This workload exposes a larger gap than the scalar checksum kernel: the parser performs several checked loads and index calculations per record, and the current compiler does not vectorize or unroll the record loop. The result is descriptive for this record shape and does not establish a language-wide ranking.

[Raw samples at `02d16d5f`](results.json).

```sh
cargo build --release --locked -p segel
cc -std=c23 -O2 -Wall -Wextra benchmarks/tools/peak-rss.c -o /tmp/segel-peak-rss
python3 benchmarks/binary/run.py --segel target/release/segel \
  --goose /path/to/goose --zig /path/to/zig --peak-rss /tmp/segel-peak-rss \
  --output /tmp/segel-binary-results.json
```

## Shared IR guarded record windows

For a guard such as `offset + 16 <= data.len`, the verifier can now prove
that a subsequent byte or endian word access at a checked constant offset
fits inside the record window of that same view. The pass retains the
addition overflow guards and drops only proven address checks. The
differential tests compare the result, trap kind, and source span across
the reference evaluator, both interpreter modes, and native backends.

| Route | Build median (ms) | Runtime median (ms) | Retired instructions |
| --- | ---: | ---: | ---: |
| Established Cranelift | 15.36 | 8.60 | 143.4 M |
| Shared Cranelift before | 15.84 | 9.93 | 130.8 M |
| Shared Cranelift with window proofs | 15.10 | 4.84 | 76.3 M |
| Whole-program LLVM | 60.02 | 2.05 | 29.9 M |

The 18 shuffled blocks pinned to CPU 8 verified all result fields and
stable executable hashes. The paired runtime reduction had a median of
5.09 ms and ranged from 4.47 to 5.36 ms. Counter values are single warm-up
captures. The hosted uppercase control produced identical shared Cranelift
executables before and after.
[Binary parser samples](shared-window-proof.json) ·
[Hosted stream samples](../streams/shared-window-proof.json)

```sh
python3 benchmarks/binary/run.py --segel /path/to/after-segel \
  --baseline-segel /path/to/before-segel --zig "$(command -v zig)" \
  --goose "$(command -v goose)" --shared --perf \
  --lanes segel baseline_shared segel_shared segel_llvm \
  --samples 18 --cpu 8 --output /tmp/binary-window.json
```
