# Explicit backend selection pilot

`run.py` compares the established Cranelift route, shared Cranelift, LLVM,
and a mixed executable whose kernel uses LLVM and driver uses Cranelift.
It checks every executable against a Python oracle before counting a
sample. The scalar workload uses the existing 12-million-iteration checksum
kernel. The fixed-frame workload updates a 256-element table for two million
iterations and checks a 64-bit rolling checksum.

The first run exposed LLVM materializing a live fill as a call to `memset`.
The freestanding startup now supplies the memory functions LLVM can select
for the tested array operations. Earlier executable sizes also included an
unused 1 MiB bump arena. The scoped-buffer milestone removed that static data.

| Workload | Shared Cranelift build / run (ms) | LLVM build / run (ms) | Mixed build / run (ms) |
| --- | ---: | ---: | ---: |
| Scalar | 10.49 / 19.55 | 29.87 / 21.44 | 28.13 / 21.38 |
| Fixed frame | 11.33 / 2.64 | 35.53 / 2.69 | 36.60 / 2.72 |

Values are medians of 12 blocks pinned to CPU 4 with Clang 23.1.3. The
report includes the initial block, CPU time, executable bytes, optional
hardware-counter snapshots, flags, exact workloads and oracle values.
The initial run pinned CPU 6, so cross-run times also reflect processor
placement. The fixed-frame LLVM and mixed failures are retained in that
log. [Initial samples](initial-ae152cf.json), [after the runtime fix](bulk-runtime.json).

LLVM had no break-even on these two kernels.

## Packed records

The packed workload updates a 256-element table of two-field records for
two million iterations. Each iteration combines fields from two neighboring
records and updates a rolling checksum. A separate Python loop computes the
expected digest, which each executable checks.

| Route | Build wall (ms) | Run wall (ms) | Instructions | Executable bytes |
| --- | ---: | ---: | ---: | ---: |
| Established Cranelift | 9.75 | 5.73 | 64.0 M | 5,528 |
| Shared Cranelift | 10.20 | 5.74 | 64.0 M | 5,536 |
| LLVM | 30.49 | 4.30 | 34.0 M | 9,136 |
| Mixed | 30.35 | 4.32 | 34.0 M | 5,368 |

The table uses compiler `4408f0f`, Clang 23.1.3 and 12 randomized blocks
pinned to CPU 0. Wall times are medians and instructions are single counters
from the initial block. Mixed compilation cuts runtime by 25% on this
kernel. The approximately 20 ms build penalty pays back after about 15 runs
at the measured medians. The corresponding Cranelift and mixed executable
processes each peaked at 12 KiB of RSS in the traced sample. The compiler RSS
in the JSON is for the Segel process. Separate Clang and linker processes
are outside that memory measure.

[Raw measurements with RSS](packed-records-4408f0f.json) and [initial
timing and counter replicate](packed-records-4408f0f-replicate.json).
An intermediate run in the sandbox completed the timing blocks while the
RSS probes failed because ptrace was unavailable. Its [raw measurements
and errors](packed-records-4408f0f-sandbox.json) are retained.

```sh
cargo build --release --locked -p segel --features llvm
cc -O2 benchmarks/tools/peak-rss.c -o /tmp/segel-peak-rss
python3 benchmarks/hybrid/run.py --segel target/release/segel \
  --compiler-revision 4408f0f --workload packed_records --samples 12 \
  --cpu 0 --perf --peak-rss /tmp/segel-peak-rss --output /tmp/packed-records.json
```

## Shared fixed-array bounds proofs

Compiler `40bfe79` proves fixed-array access bounds using conservative
integer upper bounds. The tests compare against the interpreter and model
and check that the verifier rejects an annotation that exceeds the
available byte range. The native measurements use the same two oracles
and 24 randomized blocks per compiler revision on CPU 0.

| Shared Cranelift workload | Retired instructions before / after | Executable bytes before / after |
| --- | ---: | ---: |
| Packed records | 64.0 M / 52.0 M | 5,536 / 5,408 |
| Fixed frame | 38.0 M / 30.0 M | 5,496 / 5,408 |

Cycle counts were approximately flat in the counter captures. The legacy
control also moved between runs in wall time, and the initial current
frequencies were 3.10 GHz and 2.80 GHz. These runs establish less
instruction work and smaller code. They leave the wall-time effect
uncertain. LLVM and the mixed builds retired essentially the same number
of instructions on both revisions.
[Before samples](bounds-before-4408f0f.json),
[after samples](bounds-after-40bfe79.json).

## One LLVM island in a large module

`islands.py` selects one function for LLVM and checks the linked program's
answer. The kernel calls one Cranelift function and is called from the
Cranelift entry point. The other declarations are unrelated. A wrapper
records the byte count of the exact LLVM file handed to Clang. The same
wrapper runs in both lanes.

| Checked functions | LLVM input before / after (bytes) | Median build before / after (ms) |
| ---: | ---: | ---: |
| 1,000 | 31,573 / 743 | 44.40 / 42.67 |
| 10,000 | 319,573 / 743 | 199.53 / 186.77 |

These are 12 paired blocks on CPU 0, with `b932478` before and
`dec5e91` after. An earlier run reused the same Cargo target directory
for both source trees and measured duplicate binaries. The reported run
used an isolated target directory for the second revision and records
both executable hashes. The frontend and Cranelift still compile the
whole module in this profile. [Raw island measurements](islands-dec5e91.json).

## Private functions within an island

The private-helper fixture adds an LLVM function called only from the
selected LLVM kernel. The resulting executable still crosses the
Cranelift–LLVM boundary in both directions. After the object link plan
lands, just the entry, LLVM kernel, and Cranelift seed function are global.
In the four-function control, `nm` found no remaining definition of the
private helper. All timed executables passed the checksum assertion.

| Checked functions | Global Segel functions before / after | Median build before / after (ms) | ELF bytes before / after |
| ---: | ---: | ---: | ---: |
| 1,000 | 1,000 / 3 | 44.41 / 43.63 | 62,424 / 62,376 |
| 10,000 | 10,000 / 3 | 204.50 / 199.69 | 564,168 / 564,120 |

There were 12 paired blocks for `05e4766` and `258c28c` with Clang
23.1.3 pinned to CPU 0. A local model experiment was active during this
run. The measurements establish symbol visibility and a small size
reduction. The build timing difference needs a quieter replicate.
[Raw private-helper measurements](private-islands-258c28c.json).

## Scoped allocation control

The scoped-arena fixture allocates 8,192 byte buffers. Each scope stores
64 words, reloads them in order, and releases the buffer. An independent
Python sum specifies the expected digest. All six routes passed the
oracle across 12 shuffled blocks pinned to CPU 8.

| Route | Build median (ms) | Run median (ms) |
| --- | ---: | ---: |
| Established Cranelift | 13.40 | 24.17 |
| Shared Cranelift | 13.58 | 24.46 |
| Shared Cranelift, unoptimized | 13.27 | 24.97 |
| LLVM | 44.33 | 22.33 |
| LLVM, unoptimized | 33.56 | 26.13 |
| LLVM kernel with Cranelift entry | 44.12 | 22.40 |

The measured shared and established runtimes differ by 0.29 ms on this
allocation-heavy case. The benchmark includes allocator and kernel
costs and exercises normal scoped release.
[Raw timings and counters](scoped-arena.json).

```sh
python3 benchmarks/hybrid/run.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse --short HEAD)" --workload scoped_arena \
  --samples 12 --cpu 8 --perf --output /tmp/scoped-arena.json
```
