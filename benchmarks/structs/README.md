# Packet-table struct benchmark

Two million generated 16-bit words feed a fixed eight-row table. Each implementation decodes a nested update, filters ports outside the table, and mutates the selected row. A Python oracle computes the accepted count, byte totals and final priorities using multiplication, division and remainder. Each executable independently compares every row and the accepted count with those expected values. The largest possible accumulated amount across all input is 2,046,000,000, which fits in u32.

| Lane | Build median (ms) | Runtime median (ms) | Compiler peak (KiB) | Program peak (KiB) | Executable bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Segel | 9.023 | 5.523 | 7,600 | 12 | 6,000 |
| Segel, no optimization | 8.216 | 6.467 | 7,592 | 12 | 6,200 |
| C | 54.867 | 3.072 | 3,500 | 4,280 | 17,232 |
| C++ | 64.282 | 3.092 | 3,560 | 4,268 | 17,232 |
| Rust | 63.493 | 2.020 | 135,760 | 2,364 | 4,530,536 |
| Zig | 12,036.738 | 2.152 | 367,300 | 492 | 3,738,176 |
| Goose | 56.619 | 1.925 | 9,924 | 2,404 | 80,400 |

Twelve shuffled blocks followed an initial provisioning block on CPU 0 of an Intel Core Ultra 5 125H under `powersave`, using Linux 7.2.11 and glibc 2.44. Builds start a new compiler process and include linking. The filesystem and compiler-specific cache directories were kept across blocks. Native programs validated in all lanes. The raw data includes CPU and wall time for each phase and the exact command lines. [Raw samples](results.json).

The GCC C and C++ builds use UBSan. The Rust and Zig modes enable checked arithmetic. The known input domain bounds every accumulation. The C and C++ lane's bounds check is explicit and their general safety guarantee differs from Segel's. Goose v2026.5 uses its default AOT profile and packed-by-default struct layout. Executable memory includes each lane's startup, linkage and sanitizer overhead. Peak RSS is a separate `VmHWM` sample of the executable or compiler process itself. Compiler driver measurements do not include memory of subprocesses. Comparisons of build memory should use an equivalent process-tree measure. The first timing passes exposed a Zig syntax change and a peak helper limitation on compiler launchers. The reported run uses valid controls and traces the real Rust compiler binary.

The optimized Segel executable is about 2.9× slower than Goose on this workload. It builds faster and uses a small freestanding executable. This sample motivates measuring the cost of struct returns, repeated array checks, and limited cross-function optimization before choosing a backend change. The Zig build numbers describe these pinned cache and CPU conditions.

For the same Segel `decode` function, spelling the three fields with `core::extract_bits` uses 72 / 72 / 76 authored tokens across o200k_base, cl100k_base and Qwen3-4B, compared with 58 / 58 / 63 using shifts and masks. The operation conveys checked field bounds and evaluates its word once. The measured spelling costs more tokens on this example. It supplies no model success or repair result. [Tokenizer setup](../construction/README.md#reproduction).

```sh
cargo build --locked --release -p segel
cc -std=c23 -O2 -Wall -Wextra benchmarks/tools/peak-rss.c -o /tmp/segel-peak-rss
python3 benchmarks/structs/run.py --segel target/release/segel \
  --goose /path/to/goose --zig /path/to/zig --peak-rss /tmp/segel-peak-rss \
  --output /tmp/segel-structs-results.json
```

The timed compiler binary was built from `e98c683`. Its hash and comparison toolchains are in the raw results.

## Paired bounds-check follow-up

Against the compiler at `39205f0`, retaining a local range proof after a terminating guard reduced the packet-table executable from 6,000 to 5,888 bytes. Its build and runtime medians moved from 8.064 to 7.911 ms and 5.517 to 5.401 ms respectively. The median paired runtime decrease was 0.165 ms over 31 blocks. These are small changes on one workload. The unoptimized executables were byte-identical and every timed run passed the full output oracle. [Raw paired results](bounds-results.json).

```sh
python3 benchmarks/structs/compare_bounds.py --before /path/to/baseline-segel   --after target/release/segel --output /tmp/segel-bounds-results.json
```
