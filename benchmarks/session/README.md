# Persistent sessions and IR testing

Project sessions retain checked declarations, a name index, and an initialized
IR interpreter. Named body edits and UTF-8 range transactions both require
the current version. A rejected edit preserves the accepted revision.
[Session protocol](../../design/llm-integration.md#implemented-local-session-protocol)

## Bounded function discovery

The synthetic project fixture uses a cross-module call chain and independent
local call trees. Each named edit changes one leaf body. A final interpreter
probe checks the result. Prefix discovery returns up to 32 matching names
plus the total.

| Functions | Startup check | First search | Median body edit | Search after 17 edits | Reply size |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000 | 4.53 ms | 0.14 ms | 18.0 µs | 17.2 µs | 584 B |
| 10,000 | 31.86 ms | 1.29 ms | 22.4 µs | 18.4 µs | 584 B |
| 100,000 | 272.76 ms | 19.82 ms | 24.9 µs | 25.6 µs | 614 B |

The first search includes indexing. Each cold and warm search is a single
observation per size. The median covers 17 same-width edits, and the index
remains live across them. Length-changing edits can incur source-span
relocation, an additional cost covered by `--variable-width`.
[Current discovery samples](results/persistent-discovery.json) ·
[Length-changing edits](results/dependency-width-f1869d0.json) ·
[Nominal struct fixture](results/nominal-after-05e4766.json)

```sh
python3 benchmarks/session/dependency_graph.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse --short HEAD)" --named-body \
  --functions 1000 10000 100000 --samples 17 --output /tmp/segel-discovery.json
```

## Interpreter and native crossover

The checksum sweep increases loop iterations while keeping the kernel and
Python oracle fixed. A warm optimized session tests named functions. Native
builds use an assertion driver and validate stable executable hashes.

| Total iterations | Warm IR session | Shared Cranelift build and run | LLVM build and run | Existing Cranelift executable |
| ---: | ---: | ---: | ---: | ---: |
| 8 | 0.061 ms | 13.81 ms | 38.18 ms | 1.34 ms |
| 16,384 | 4.02 ms | 16.28 ms | 78.25 ms | 1.38 ms |
| 65,536 | 13.65 ms | 15.80 ms | 74.38 ms | 1.43 ms |
| 262,144 | 52.98 ms | 16.17 ms | 74.55 ms | 1.73 ms |
| 524,288 | 114.57 ms | 17.26 ms | 79.90 ms | 2.18 ms |

These medians come from 12 shuffled blocks on CPU 8. Session startup was
about 1 ms and is outside the warm timings. The reference CLI exhausted its
fuel at the largest sizes. Native crossover depends on the workload and
whether an executable already exists.
[Raw CPU, wall time, and initialization measurements](results/native-crossover.json)

```sh
cargo build --release --locked -p segel --features llvm
python3 benchmarks/session/interpreter.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse --short HEAD)" --crossover \
  --samples 12 --output /tmp/segel-native-crossover.json
```

## Compact failure feedback

With `first_failure`, the session returns the first failing case and its
index and skips the cases that follow. On a 32-case heavy batch with an
intentional first-case mismatch, median response time was 0.329 ms and
the reply was 184 bytes. Full reporting took 6.806 ms and 2,875 bytes.
A single short case was slightly cheaper with full reporting. A failure
near the end of a batch still requires executing the preceding tests.
Reproduce with `interpreter.py --repair-feedback`.
[16 interleaved blocks](results/repair-feedback-2810909.json) · [IR test API](../../docs/llm-reference.md#shared-ir-testing)
