# Hosted stream filter

The benchmark converts ASCII lowercase bytes to uppercase over 8,388,631 bytes of seeded binary input. Each program uses 16 KiB transfers and retries interruptions and partial writes. Every output was compared with a Python-generated digest. A separate test prefilled a nonblocking pipe, verified that each executable wrote the remaining 4,096-byte prefix, and checked the next write's would-block exit.

| Lane | Build wall (ms) | Build CPU (ms) | Run wall (ms) | Run CPU (ms) | Program peak (KiB) | ELF bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Segel | 14.268 | 13.968 | 39.176 | 38.347 | 32 | 9,096 |
| Segel, no optimization | 13.971 | 13.492 | 39.847 | 39.003 | 32 | 9,096 |
| C | 33.833 | 33.239 | 16.206 | 15.694 | 1,628 | 16,224 |
| C++ | 61.887 | 60.992 | 16.241 | 15.820 | 4,140 | 16,224 |
| Rust | 68.745 | 67.309 | 3.280 | 3.078 | 2,324 | 4,531,464 |

Timings are medians of 15 shuffled blocks after a provisioning block. Each build starts a new process and includes linking. Runs use inherited file descriptors and temporary files on Linux 7.2.11, CPU 0 of an Intel Core Ultra 5 125H with the powersave governor. Output hashing runs after timing. GCC and G++ 16.2.1 use `-O2`. Rust 1.99.0 uses `-C opt-level=2` with checked overflow. The RSS helper reads the executable's Linux `VmHWM` in a separate run. The archived wait4 RSS values include a high-water floor inherited from the Python launcher and are unsuitable for per-executable RSS comparisons. [Raw samples](results.json).

The C and C++ controls use the same POSIX implementation. Rust uses the same read and write boundary with its in-place ASCII conversion. The native libraries and safety guarantees differ. This workload exposes a performance gap in Segel's scalar traversal. The compiler leaves repeated checks in the loop and Rust uses optimized bulk transformation. The small freestanding Segel executable starts with only the stream adapter. Zig and Goose remain covered by the scalar and packet-table pilots. [Scalar comparisons](../scalar/README.md), [packet table](../structs/README.md).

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
