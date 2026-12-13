# Hosted ASCII stream filter

The [two-module Segel project](../../examples/stream-project/project.sgproject)
uppercases ASCII while preserving other bytes. The benchmark streams
8,388,631 seeded bytes with 16 KiB buffers. Every timed run is checked against
Python's uppercase output digest. A separate nonblocking pipe test verifies
partial output and the would-block exit.

## Results

These are median wall times for the source form used by the example.
Twelve shuffled blocks ran on CPU 8. Build time includes linking.

| Route | Median build (ms) | Median runtime (ms) | Retired instructions |
| --- | ---: | ---: | ---: |
| Established Cranelift | 20.35 | 45.60 | 112.93 M |
| Shared Cranelift | 20.26 | 47.22 | 112.94 M |
| LLVM | 56.65 | 3.85 | 5.54 M |
| LLVM for `ascii::uppercase` | 50.42 | 3.86 | 5.67 M |
| C | 44.98 | 15.65 | 68.98 M |
| C++ | 81.54 | 16.71 | 71.51 M |
| Rust | 98.38 | 4.58 | 5.86 M |

Counter values are single warm-up observations. The cross-language controls
share the byte transformation and I/O behavior. They use different runtime
libraries and checking guarantees. [Raw measurements](whole-byte-store-ablation.json)

## Use a whole-vector store for uppercase conversion

The Segel loop computes a selected value and writes once per byte. In this
fixture, LLVM uses full-vector stores. A conditional store version still
vectorizes the comparison but branches around scalar writes. The matched
store and arithmetic ablation measured roughly 14.86 ms with conditional
stores, 3.85 ms with a store per byte and subtraction, and 4.00 ms with a
store per byte and XOR. Shared Cranelift remains scalar on the test processor.
[Four-form comparison](whole-byte-store-ablation.json)

## Run the benchmark

```sh
cargo build --release --locked -p segel --features llvm
python3 benchmarks/streams/run.py --segel target/release/segel \
  --shared --perf --samples 12 --output /tmp/segel-streams.json
```

Use `--project` to select the primary Segel project and add
`--alternate-project` for each equivalent project to compare in the same
blocks. The four-form comparison combines a conditional or unconditional
store with subtraction or XOR of 32 for lowercase bytes. The exact commands
and compiler digests are in the report. [Hosted editing experiments](authoring/README.md)

## Streaming UTF-8 validation

The UTF-8 validator checks complete scalar values across read boundaries
with a 1,024-byte window. The baseline calls `decode` for each scalar.
The updated version calls `complete_prefix` once per window and checks
eight ASCII bytes at a time in its initial run. The Rust control uses
`std::str::from_utf8` and a locked stdin reader with the same application
window. The controls passed valid, malformed, and incomplete input before
timing.

| Validator | ASCII median | Mixed UTF-8 median |
| --- | ---: | ---: |
| Segel baseline, shared Cranelift | 17.92 ms | 19.82 ms |
| Segel prefix scan, shared Cranelift | 1.69 ms | 11.84 ms |
| Segel baseline, LLVM | 2.22 ms | 3.94 ms |
| Segel prefix scan, LLVM | 1.56 ms | 3.96 ms |
| Rust standard library | 1.01 ms | 3.10 ms |

The two inputs contained 4.65 MB of ASCII and 4.42 MB of mixed text.
The runner pinned CPU 0, discarded one warm-up, and shuffled all five
lanes in 16 paired blocks. The byte-at-a-time prefix pilot helped mixed
Cranelift more than the selected word scan in separate runs. The word
scan improved the ASCII route and recovered the initial LLVM regression.
Rust had the lowest medians on both inputs.

```sh
git worktree add --detach /tmp/segel-utf8-before 601338c
python3 benchmarks/streams/utf8.py --segel target/release/segel \
  --baseline /tmp/segel-utf8-before/stdlib/utf8-check.sgproject \
  --samples 16 --cpu 0 --output /tmp/segel-utf8.json
```

The byte-loop form uses the same prefix implementation with the initial
word loop removed and `total` initialized to zero.
[Final paired samples](utf8-prefix-results.json) · [Byte-loop pilot](utf8-prefix-byte-loop.json)
