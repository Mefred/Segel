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

## Wide enum return storage

The `wide_variants` fixture snapshots and consumes 1,048,576 enum results
with a 64-byte active payload and an independent checksum. A loop-carried
recurrence determines each input. Two consecutive runs used CPU 0, one
warm-up and 16 measured blocks per compiler, with randomized backend
order within each block.

| Native route | Baseline build | Updated build | Baseline runtime | Updated runtime |
| --- | ---: | ---: | ---: | ---: |
| Shared Cranelift | 9.17 ms | 8.75 ms | 44.50 ms | 32.15 ms |
| Shared Cranelift, no optimization | 8.65 ms | 8.55 ms | 43.20 ms | 26.91 ms |
| LLVM | 28.27 ms | 27.88 ms | 1.56 ms | 1.56 ms |
| LLVM, no optimization | 22.37 ms | 22.10 ms | 49.56 ms | 38.62 ms |
| LLVM kernel with Cranelift entry | 26.62 ms | 26.71 ms | 24.84 ms | 13.59 ms |

A single counter observation per compiler counted 171.7 million retired
instructions for baseline shared Cranelift and 148.7 million after the
change. The default route also uses shared Cranelift for these wide enums.
This workload measures aggregate return traffic. An initial closed-form
input let LLVM eliminate almost the entire loop. The recurrence supplies
the input for the table.

```sh
python3 benchmarks/hybrid/run.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse --short HEAD)" --workload wide_variants \
  --samples 16 --cpu 0 --perf --output /tmp/segel-wide-variants.json
```

[Baseline samples](wide-variant-return-before.json) · [Updated samples](wide-variant-return-after.json) ·
[Closed-form control](wide-variant-closed-form-control.json)
