# Hosted stream filter

The benchmark converts ASCII lowercase bytes to uppercase over 8,388,631 bytes of seeded binary input. Each program uses 16 KiB transfers and retries interruptions and partial writes. Every output was compared with a Python-generated digest. A separate test prefilled a nonblocking pipe, verified that each executable wrote the remaining 4,096-byte prefix, and checked the next write's would-block exit.

| Lane | Build wall (ms) | Build CPU (ms) | Run wall (ms) | Run CPU (ms) | Program peak (KiB) | Compiler peak (KiB) | ELF bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Segel | 13.661 | 13.435 | 36.769 | 36.225 | 32 | 7,504 | 9,096 |
| Segel, no optimization | 12.993 | 12.764 | 38.496 | 38.017 | 32 | 7,112 | 9,096 |
| C | 31.969 | 31.585 | 15.550 | 15.136 | 1,644 | 3,696 | 16,224 |
| C++ | 58.935 | 58.378 | 15.897 | 15.602 | 4,100 | 3,780 | 16,224 |
| Rust | 65.378 | 64.702 | 3.339 | 3.164 | 2,252 | 139,256 | 4,531,464 |

Timings are medians of 15 shuffled blocks after a provisioning block. Each build starts a new process and includes linking. Runs use inherited file descriptors and temporary files on Linux 7.2.11, CPU 0 of an Intel Core Ultra 5 125H with the `powersave` governor. Output hashing runs after timing. GCC and G++ 16.2.1 use `-O2`. Rust 1.99.0 uses `-C opt-level=2` with checked overflow. The RSS helper reads each executable's Linux `VmHWM` in a separate run; compiler peak comes from the same helper around the build command. The archived `wait4` RSS values include a high-water floor inherited from the Python launcher and are unsuitable for per-executable RSS comparisons. [Raw samples at `02d16d5f`](results-02d16d5f.json); the earlier run is retained as [`results.json`](results.json).

The C and C++ controls use the same POSIX implementation. Rust uses the same read and write boundary with its in-place ASCII conversion. The native libraries and safety guarantees differ. This workload still exposes a performance gap in Segel's scalar traversal: the optimized filter is about 2.4× slower than the C and C++ controls and about 11× slower than the optimized Rust control. The compiler does not vectorize or use a bulk transformation, while Rust lowers the in-place ASCII conversion efficiently; the C and C++ loops also avoid language-level bounds checks. The small freestanding Segel executable starts with only the stream adapter and peaks at 32 KiB. Zig and Goose remain covered by the scalar and packet-table pilots. [Scalar comparisons](../scalar/README.md), [packet table](../structs/README.md).

```sh
cargo build --release --locked -p segel
cc -std=c23 -O2 -Wall -Wextra benchmarks/tools/peak-rss.c -o /tmp/segel-peak-rss
python3 benchmarks/streams/run.py --segel target/release/segel \
  --peak-rss /tmp/segel-peak-rss --output /tmp/segel-streams.json
```

## Loop bounds follow-up

The same 8 MiB fixture compared two Segel builds over 25 shuffled pairs. Using the continuing loop guard to prove each indexed access removed both repeated bounds branches from the ASCII transform. The build median moved from 14.055 to 13.998 ms and the run median from 37.079 to 36.252 ms. The median paired runtime decrease was 0.889 ms. Both linked artifacts occupy 9,096 bytes. The fixture still has a large gap to the vectorized Rust control. [Raw paired samples](loop-bounds.json).

## Shared hosted baseline

Compiler `909e752` ran the same eight-MiB stream through the verified
shared pipeline. The mixed build selected only the ASCII transform
for LLVM. Every timed executable produced the expected SHA-256 digest
and passed the untimed short nonblocking write check.

| Route | Build median (ms) | Run median (ms) | Retired instructions |
| --- | ---: | ---: | ---: |
| Established Cranelift | 13.80 | 36.68 | 105.4 M |
| Shared Cranelift | 14.07 | 36.29 | 123.9 M |
| LLVM | 42.84 | 11.06 | 34.1 M |
| Mixed | 38.49 | 11.39 | 37.1 M |
| C | 31.03 | 14.68 | 69.0 M |
| C++ | 55.79 | 15.23 | 71.5 M |
| Rust | 64.46 | 3.28 | 5.9 M |

There were 16 shuffled measured blocks plus the initial block on CPU 0.
Instruction counts come from one counter observation per executable.
The mixed build added about 24 ms of compilation and saved about 25 ms
on one 8 MiB stream compared with shared Cranelift. Rust still processes
more bytes per cycle on this workload.
[Full samples, process RSS, and counters](results-909e752.json).

## Verified bounds follow-up

Compiler `6444ce3` proved the byte accesses against the existing loop
guard. Every build again passed the output digest and short-write checks.
Shared Cranelift retired 105.4 M instructions, down from 123.9 M across
the two runs. Its executable stayed at 9,296 bytes. The shared Cranelift
wall median was 37.56 ms compared with 36.29 ms in the earlier run, so
this measurement establishes an instruction reduction only. The LLVM
and mixed instruction counts were effectively unchanged.
[Follow-up raw samples and counters](results-6444ce3.json).

```sh
python3 benchmarks/streams/run.py --segel target/release/segel \
  --baseline /path/to/pre-loop-proof-segel --samples 25 --output /tmp/segel-loop-pairs.json
```

## Use a whole-vector store for uppercase conversion

In the original LLVM build, the range comparison used packed-byte SSE2
instructions. LLVM then extracted each mask lane and branched around
a scalar byte store. Rust's uppercase loop kept the result in the
vector and wrote it back with `movdqu`. In Segel, assigning the selected
byte once per iteration allows LLVM to write full vectors as well.

Twelve shuffled blocks pinned to CPU 8 compared the store and arithmetic
changes independently. Each lane verified the whole output hash and
retained the existing partial-write probe.

| Segel kernel form | Shared Cranelift (ms) | LLVM (ms) | Mixed (ms) | LLVM retired instructions |
| --- | ---: | ---: | ---: | ---: |
| Conditional store, subtract | 46.99 | 14.86 | 15.09 | 34.05 M |
| Conditional store, XOR | 46.72 | 14.86 | 14.76 | 34.05 M |
| Store each result, subtract | 47.22 | 3.85 | 3.86 | 5.54 M |
| Store each result, XOR | 46.64 | 4.00 | 4.17 | 7.11 M |

The store shape explains the LLVM improvement in this experiment. The
example now uses one store per byte and retains the checked subtraction.
Shared Cranelift on this processor remained scalar. Rust ran in 4.58 ms
in the same blocks. These figures apply to the hosted 8 MiB workload and
its I/O conditions.
[First two-form run](whole-byte-store-initial.json) ·
[Four-form ablation](whole-byte-store-ablation.json)

To reproduce, construct four copies of `examples/stream-project`.
Use the previous `ascii.sg` from revision `4044594` for conditional
stores and the current source for unconditional stores. Replace
`value - 32` with `value ^ 32` in the XOR copies only. Pass the
conditional subtraction project as the primary source.

```sh
python3 benchmarks/streams/run.py --segel target/release/segel --shared --perf \
  --project /tmp/conditional-subtract/project.sgproject \
  --alternate-project /tmp/conditional-xor/project.sgproject \
  --alternate-project /tmp/unconditional-subtract/project.sgproject \
  --alternate-project /tmp/unconditional-xor/project.sgproject \
  --cpu 8 --samples 12 --output /tmp/store-ablation.json
```
