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

There is no break-even runtime on either measured workload. An automatic
LLVM selector would need a workload where LLVM's runtime benefit pays for
the added compiler time. Choice remains explicit at the function boundary.
