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

```sh
python3 benchmarks/streams/run.py --segel target/release/segel \
  --baseline /path/to/pre-loop-proof-segel --samples 25 --output /tmp/segel-loop-pairs.json
```
