# Packet tables and LLVM islands

The packet table decodes two million words, updates rows containing nested
structs, and checks the final counters against an independent Python oracle.
The aggregate-heavy workload exercises field copies, array indexing, and
by-value calls. A paired 18-block experiment measured 5.42 ms for established
Cranelift and 4.61 ms for shared Cranelift with field-boundary copies.
[Packet-table samples](packet-padded-copy.json)

## Integrated adjacent LLVM island

`--llvm-island=run` selects the update loop, its small direct decoder, and
its unique caller on this fixture. The planner works on verified IR and caps
an island at four functions and 256 instructions. Including the caller lets
LLVM optimize across a boundary that remains in the loop-and-decoder-only
build.

| Functions | Route | Median build (ms) | Median runtime (ms) | LLVM input |
| ---: | --- | ---: | ---: | ---: |
| 515 | Shared Cranelift | 31.22 | 6.56 | — |
| 515 | LLVM | 77.94 | 2.99 | 114,356 bytes |
| 515 | Integrated island | 81.78 | 3.00 | 10,634 bytes |
| 4,099 | Shared Cranelift | 130.81 | 6.56 | — |
| 4,099 | LLVM | 196.48 | 3.01 | 848,103 bytes |
| 4,099 | Integrated island | 180.41 | 3.04 | 10,634 bytes |

Twelve shuffled blocks per size ran on CPU 8. The integrated and explicitly
selected adjacent islands produced identical executables. The synthetic scale
comes from generated unrelated declarations. Whole LLVM eliminates them,
leaving a much smaller executable. [515 functions](packet-integrated-island-515.json) ·
[4,099 functions](packet-integrated-island-4099.json)

```sh
cargo build --release --locked -p segel --features llvm
python3 benchmarks/structs/island.py --segel target/release/segel \
  --integrated --unrelated 4096 --samples 12 --out /tmp/segel-packet-island.json
```

## Process-local LLVM object reuse

An opt-in project session compares the emitted LLVM partition and compiler
identity before reusing one object per optimization level. It still generates
shared IR and Cranelift objects and links every executable.

| Functions | First build | No-op build | Outside-island edit | Inside-island edit |
| ---: | ---: | ---: | ---: | ---: |
| 516 | 48.73 ms | 22.66 ms | 22.86 ms | 47.36 ms |
| 4,100 | 145.78 ms | 107.22 ms | 106.46 ms | 135.64 ms |

The first build includes session startup. Twelve runs per size checked cache
hits and executable results. An edit to an included LLVM helper invalidated
its object. [516 functions](llvm-cache-516.json) · [4,100 functions](llvm-cache-4100.json)

```sh
python3 benchmarks/structs/cache.py --segel target/release/segel \
  --samples 12 --unrelated 4096 --out /tmp/segel-llvm-cache.json
```

[Project build protocol](../../docs/opencode-project.md) ·
[Cross-language packet-table harness](run.py)
