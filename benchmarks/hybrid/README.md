# Native backend controls

These controls build equivalent Segel programs using established Cranelift,
shared Cranelift, LLVM, and explicit backend selection. An independent digest
checks native results. The harness records build, runtime, and optional
hardware counters.

## Scalar and fixed-frame workloads

| Workload | Established Cranelift runtime | Shared Cranelift runtime | LLVM runtime | LLVM kernel with Cranelift entry |
| --- | ---: | ---: | ---: | ---: |
| Scalar checksum | 19.00 ms | 19.09 ms | 20.89 ms | 20.81 ms |
| Fixed frame | 2.30 ms | 2.28 ms | 2.39 ms | 2.32 ms |

The fixed-frame loop updates a local array of 256 integers. Shared IR can
prove some masked indices fit that array. [Samples](padded-copy-controls.json)

## Packed records

The packed-record kernel updates two `u16` fields per entry, including a
dependency on a neighboring element. Within the same control suite, median
runtime is 5.81 ms for established Cranelift, 4.63 ms for shared Cranelift,
4.37 ms for LLVM, and 4.36 ms for the explicit mixed build. These are results
for one array layout and one access pattern. [Samples](padded-copy-controls.json)

## Scoped allocation control

Each of 8,192 scopes allocates a buffer, stores and reads 64 words, and lets
the scope release the allocation. Twelve shuffled blocks on CPU 8 checked
the independent sum. Runtime includes allocation and release.

| Route | Median build (ms) | Median runtime (ms) |
| --- | ---: | ---: |
| Established Cranelift | 13.40 | 24.17 |
| Shared Cranelift | 13.58 | 24.46 |
| LLVM | 44.33 | 22.33 |
| LLVM kernel with Cranelift entry | 44.12 | 22.40 |

[Raw timing and counter samples](scoped-arena.json)

## Run the benchmark

```sh
cargo build --release --locked -p segel --features llvm
python3 benchmarks/hybrid/run.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse --short HEAD)" --workload scoped_arena \
  --samples 12 --perf --output /tmp/segel-scoped-arena.json
```

Use `--workload scalar`, `--workload fixed_frame`, or `--workload packed_records`
to select another fixture. See the [packet-table experiments](../structs/README.md)
for bounded caller-aware LLVM islands and process-local object reuse.
