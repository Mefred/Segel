# Packet-table struct benchmark

Two million generated 16-bit words feed a fixed eight-row table. Each implementation decodes a nested update, filters ports outside the table, and mutates the selected row. A Python oracle computes the accepted count, byte totals and final priorities using multiplication, division and remainder. Each executable independently compares every row and the accepted count with those expected values. The largest possible accumulated amount across all input is 2,046,000,000, which fits in u32.

| Lane | Build median (ms) | Runtime median (ms) | Compiler peak (KiB) | Program peak (KiB) | Executable bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Segel | 8.689 | 5.421 | 7,468 | 16 | 5,888 |
| Segel, no optimization | 9.170 | 6.570 | 6,968 | 12 | 6,200 |
| C | 55.943 | 3.186 | 3,700 | 4,332 | 17,232 |
| C++ | 65.836 | 3.180 | 3,784 | 4,276 | 17,232 |
| Rust | 65.020 | 2.035 | 135,556 | 2,284 | 4,530,536 |
| Zig | 12,833.508 | 2.634 | 369,244 | 496 | 3,738,176 |
| Zig, `-fstrip` | 2,895.556 | 1.884 | 154,380 | 432 | 300,824 |
| Goose | 58.682 | 1.976 | 9,892 | 2,380 | 80,400 |

Thirteen shuffled blocks (one provisioning block plus twelve measured blocks) ran on CPU 0 of an Intel Core Ultra 5 125H under `powersave`, using Linux 7.2.11 and glibc 2.44. Builds start a new compiler process and include linking. The filesystem and compiler-specific cache directories were kept across blocks. Native programs validated in all lanes. The raw data includes CPU and wall time for each phase and the exact command lines. [Raw samples at `02d16d5f`](results-02d16d5f.json); the earlier run at `e98c683` is retained as [`results.json`](results.json).

The GCC C and C++ builds use UBSan. The Rust and Zig modes enable checked arithmetic. The known input domain bounds every accumulation. The C and C++ lane's bounds check is explicit and their general safety guarantee differs from Segel's. Goose v2026.5 uses its default AOT profile and packed-by-default struct layout. Executable memory includes each lane's startup, linkage and sanitizer overhead. Peak RSS is a separate `VmHWM` sample of the executable or compiler process itself; compiler driver measurements do not include the memory of subprocesses. Comparisons of build memory should use an equivalent process-tree measure. The Zig `ReleaseSafe` default includes panic and debug machinery; the stripped lane shows the same program with that output removed. The first timing passes exposed a Zig syntax change and a peak helper limitation on compiler launchers. The reported run uses valid controls and traces the real Rust compiler binary.

The optimized Segel executable is about 2.7× slower than Goose and Rust on this workload and about 1.7× slower than C and C++. It builds faster than every other lane except the unoptimized Segel control and uses a small freestanding executable. This sample motivates measuring the cost of struct returns, repeated array checks, and limited cross-function optimization before choosing a backend change. The Zig build numbers describe these pinned cache and CPU conditions and are not a compiler-wide ranking.

For the same Segel `decode` function, spelling the three fields with `core::extract_bits` uses 72 / 72 / 76 authored tokens across o200k_base, cl100k_base and Qwen3-4B, compared with 58 / 58 / 63 using shifts and masks. The operation conveys checked field bounds and evaluates its word once. The measured spelling costs more tokens on this example. It supplies no model success or repair result. [Tokenizer setup](../construction/README.md#reproduction).

```sh
cargo build --locked --release -p segel
cc -std=c23 -O2 -Wall -Wextra benchmarks/tools/peak-rss.c -o /tmp/segel-peak-rss
python3 benchmarks/structs/run.py --segel target/release/segel \
  --goose /path/to/goose --zig /path/to/zig --peak-rss /tmp/segel-peak-rss \
  --output /tmp/segel-structs-results.json
```

## Paired bounds-check follow-up

Against the compiler at `39205f0`, retaining a local range proof after a terminating guard reduced the packet-table executable from 6,000 to 5,888 bytes. Its build and runtime medians moved from 8.064 to 7.911 ms and 5.517 to 5.401 ms respectively. The median paired runtime decrease was 0.165 ms over 31 blocks. These are small changes on one workload. The unoptimized executables were byte-identical and every timed run passed the full output oracle. [Raw paired results](bounds-results.json).

```sh
python3 benchmarks/structs/compare_bounds.py --before /path/to/baseline-segel   --after target/release/segel --output /tmp/segel-bounds-results.json
```

## Shared backend baseline for nested records

Compiler `c793c10` ran this packet table through all four Segel routes with
the same oracle, alongside the existing comparisons. The mixed build
selected both the decode and update-loop functions for LLVM.

| Route | Build median (ms) | Run median (ms) | Retired instructions | Executable bytes |
| --- | ---: | ---: | ---: | ---: |
| Established Cranelift | 9.38 | 5.58 | 111.0 M | 6,080 |
| Shared Cranelift | 9.58 | 16.11 | 164.0 M | 6,504 |
| LLVM | 34.17 | 2.27 | 32.0 M | 9,128 |
| Mixed | 35.09 | 17.32 | 200.8 M | 9,448 |
| C | 54.18 | 3.08 | 58.0 M | 17,232 |
| C++ | 62.16 | 3.07 | 57.8 M | 17,232 |
| Rust | 62.59 | 2.07 | 30.3 M | 4,530,536 |
| Zig, stripped | 2,764.11 | 1.91 | 21.0 M | 300,824 |
| Goose | 57.46 | 1.96 | 26.3 M | 80,400 |

Eight shuffled blocks followed one provisioning block pinned to CPU 0.
Each instruction count is a separate hardware-counter sample. All lanes
passed the full table oracle. Different languages retain the safety
profiles described above. The shared Cranelift loop emitted several
whole-record copies per decoded update, and its table field stores
rewrote the entire packed row. Whole-module LLVM inlined the hot
functions into the entry point and eliminated those copies. The mixed
build kept the entry boundary and performed more instruction work.
[Raw build and runtime samples, toolchains, memory, and counters](results-c793c10.json).

In a same-CPU paired comparison, direct field reads and writes in
`cefe407` reduced shared Cranelift's median runtime from 16.36 to 14.33 ms
and its retired instructions from 164.0 million to 132.0 million. The
median build time moved from 9.06 to 9.11 ms, and the executable shrank
from 6,504 to 6,272 bytes. The remaining gap to established Cranelift
includes by-value call and local snapshots and repeated slice bounds
checks. LLVM offers general aggregate scalar replacement and copy
optimization. The shared field operations have a narrower scope and
depend only on verified place types and layouts.
[Raw paired samples](direct-fields-cefe407.json), [LLVM pass reference](https://llvm.org/docs/Passes.html#sroa-scalar-replacement-of-aggregates).
## Wide aggregate returns and backend parity

All native builds reproduced the independent packet-table oracle. On
compiler `7a46dfd`, the two-million-record fixture exposed a shared
Cranelift runtime regression even though the language differential suite
passed. The LLVM-only build benefited from optimizing across the call into
the packet loop. Selecting LLVM for the loop and decoder retained a
cross-object call from the driver and did not recover that runtime. At
these medians the LLVM-only build repaid its extra build time after about
six executions versus established Cranelift.

| Route | Build (ms) | Run (ms) |
| --- | ---: | ---: |
| Established Cranelift | 29.58 | 19.06 |
| Shared Cranelift | 30.56 | 42.54 |
| LLVM | 107.08 | 5.34 |
| LLVM loop and decoder | 106.94 | 48.75 |
| Rust with checked overflow | 201.50 | 7.18 |

Disassembly showed two copies in the decoder's shared Cranelift code.
The top-level constructor zeroed and initialized a local snapshot and
then copied it to the caller's result slot. In `a77f75c`, both adapters
use the shared IR's trailing constructor pattern to write the top-level
value directly to that slot after field expressions finish. The inner
constructor still materializes a snapshot. Shared Cranelift's median run
in an 18-block paired experiment fell from 40.68 to 33.28 ms while
the single retired-instruction capture fell from 114.0 to 100.0 million.
Build medians were 30.36 and 29.84 ms. LLVM run medians were 5.28 and
5.17 ms. Counter snapshots are individual samples, and other work ran
on the host. Shared Cranelift still ran 1.73× slower than the established
route in that paired experiment. The measurements support retaining the
established default while investigating the remaining difference.

[Backend audit](packet-backend-audit-7a46dfd.json).
[Paired direct-return samples](direct-aggregate-return-a77f75c.json).

A quieter 18-block repeat used compiler `2810909` after the model trials
finished. The Cranelift change again removed 14.0 million retired
instructions in the counter capture, and reduced the run median from
13.75 to 11.52 ms. Established Cranelift ran in 5.52 ms. The LLVM-only
candidate built in 38.65 ms and ran in 1.69 ms, which repays its build
cost after eight executions at these medians. The earlier mixed lane
ran in 18.27 ms and retired about 196 million instructions in this
repeat, versus about 27 million for LLVM-only. The split between the
driver and loop materially changes the workload's optimization.
[Quiet-host repeat](packet-backend-replicate-2810909.json).

### Field-aligned copies of small padded structs

The decoder still copied its nested `Route` through an eight-byte load
after writing its two-byte priority field. Shared IR now plans short
copies at the verified field and padding boundaries, and the Cranelift
adapter uses matching load and store widths. It loads each piece before
storing and copies the actual padding bytes. The plan applies to at most
32 bytes, four fields and eight pieces. Larger layouts use the existing
bulk copies.

| Route | Median build (ms) | Median run (ms) | Retired instructions |
| --- | ---: | ---: | ---: |
| Established Cranelift | 10.34 | 5.42 | 111.0 M |
| Shared Cranelift before | 10.07 | 11.56 | 100.0 M |
| Shared Cranelift after | 10.36 | 4.61 | 108.0 M |

The 18-block comparison verified the full packet table on each run. A
single counter capture recorded 50.1 million cycles before and 19.7
million after, despite eight million additional retired instructions.
The narrower loads are consistent with avoiding a dependency on an
overlapping wider load. These counters alone do not identify the
microarchitectural stall. The other measured workloads and full
differential suite are recorded separately.
[Paired packet samples](packet-padded-copy.json).
[Scalar and fixed-frame controls](../hybrid/padded-copy-controls.json).
[Hosted-stream control](../streams/padded-copy-controls.json).

### Bounded adjacent LLVM island

`island.py` adds 512 unrelated declarations to the packet program and
selects the loop, its small direct decoder, and its unique direct caller.
The planner admits at most four functions and 256 instructions including
the root. It selected three functions and 141 instructions out of 515
functions on this fixture. Every executable checked the packet oracle.

| Route | Median build (ms) | Median run (ms) | LLVM input (bytes) | ELF bytes |
| --- | ---: | ---: | ---: | ---: |
| Established | 17.91 | 5.43 | — | 33,368 |
| Shared Cranelift | 19.73 | 4.65 | — | 33,384 |
| Whole LLVM | 46.30 | 1.67 | 114,356 | 9,128 |
| LLVM loop and decoder | 47.29 | 17.91 | 5,024 | 36,424 |
| Adjacent LLVM island | 48.66 | 1.69 | 10,634 | 36,200 |

Including the caller recovered whole-LLVM runtime with under one tenth
of its LLVM input. It did not beat whole-LLVM build time or executable
size on this fixture. The experimental planner took 24.81 ms to emit,
transport, and parse 254,031 bytes of IR JSON, outside the build column.
Against shared Cranelift, the adjacent build pays back after about 10 runs
with a precomputed plan, or 19 with this planner. The prototype generates
explicit backend flags. Automatic selection remains open.
[Raw island measurements](packet-adjacent-island.json).

### Integrated adjacent LLVM island

`--llvm-island=run` selects the same three functions directly from verified IR.
The twelve shuffled blocks per scale used CPU 8 and checked the packet oracle
after every build. The integrated and explicit adjacent lanes produced
byte-identical executables at both scales.

| Functions | Route | Build (ms) | Build CPU (ms) | Run (ms) | LLVM input (bytes) |
| ---: | --- | ---: | ---: | ---: | ---: |
| 515 | Shared Cranelift | 31.22 | 30.77 | 6.56 | — |
| 515 | Whole LLVM | 77.94 | 77.17 | 2.99 | 114,356 |
| 515 | Integrated | 81.78 | 80.87 | 3.00 | 10,634 |
| 4,099 | Shared Cranelift | 130.81 | 129.85 | 6.56 | — |
| 4,099 | Whole LLVM | 196.48 | 195.07 | 3.01 | 848,103 |
| 4,099 | Integrated | 180.41 | 178.88 | 3.04 | 10,634 |

The separate external planning step took 42.20 ms and 162.30 ms at the two
scales. The larger integrated build saved 8.2% elapsed build time compared
with whole LLVM and retained a 233,344-byte executable, while whole LLVM
produced 9,128 bytes by eliminating unrelated functions. These generated
unrelated declarations exercise compilation scaling. Application-level
performance and object reuse need separate experiments.

```sh
cargo build --release --locked -p segel --features llvm
python3 benchmarks/structs/island.py --segel target/release/segel \
  --integrated --unrelated 512 --samples 12 --cpu 8 --out /tmp/island-515.json
python3 benchmarks/structs/island.py --segel target/release/segel \
  --integrated --unrelated 4096 --samples 12 --cpu 8 --out /tmp/island-4099.json
```

[515 functions](packet-integrated-island-515.json) ·
[4,099 functions](packet-integrated-island-4099.json)

### Process-local LLVM object reuse

A project session configured with `--native-output` can cache one LLVM
object for each optimization level. The exact emitted LLVM source,
including imported signatures, internal symbols, target, layout and
trap attribution, is compared together with Clang's path and file
metadata. Repeated requests still check and lower the current revision,
generate LLVM text, compile the Cranelift partition and link the
executable. Changes to the toolchain's shared libraries require a new
session. The cache applies to the explicit session build interface.

| Functions | First build (ms) | No-op (ms) | Outside edit (ms) | Island helper edit (ms) | Profile switch (ms) |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 516 | 48.73 | 22.66 | 22.86 | 47.36 | 42.03 |
| 4,100 | 145.78 | 107.22 | 106.46 | 135.64 | 111.98 |

The first build includes checked session startup and cache population.
The 12 sessions per size verify cache hits, executable hashes, and
native results. The no-op and outside-island edit reused the object,
the internal helper invalidated it, and a fresh optimization profile
compiled its own object. At 4,100 functions the outside edit saved
29.18 ms relative to the inside edit. Cranelift and linking still
account for most of the remaining work. CPU samples include reaped
compiler and linker children, with 10 ms clock granularity.
[516 functions](llvm-cache-516.json) · [4,100 functions](llvm-cache-4100.json)

```sh
python3 benchmarks/structs/cache.py --segel target/release/segel \
  --samples 12 --unrelated 4096 --cpu 8 --out /tmp/island-cache.json
```
