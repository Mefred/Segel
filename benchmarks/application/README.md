# Application capability measurements

## Transferable heap buffers

Both lanes allocate 2,000 buffers of 128 `u32` elements, fill each buffer,
and check the same checksum. One lane uses scoped allocation. The other
uses `Box<[u32]>` and an exclusive loan. The seeded trial order and exact
sources are in the [raw samples](owned-buffer-cost.json).

| Backend | Build, scoped / owned | Runtime, scoped / owned | Bytes, scoped / owned |
| --- | ---: | ---: | ---: |
| Shared Cranelift | 10.29 / 10.41 ms | 3.96 / 3.86 ms | 5,696 / 5,728 |
| LLVM | 46.43 / 48.48 ms | 6.40 / 6.39 ms | 9,144 / 9,144 |

These are medians of 30 randomized pairs on one CPU. The workload
measures allocation and lending. Growth adds the cost of a second live
allocation and copying the existing contents.

```sh
python3 benchmarks/application/measure_owned_buffer.py target/release/segel
```

The separate [paired headless controls](box-slice-headless.json) produced
byte-identical scalar and hosted stream executables.

## Owned string comparison

The [normalizer](../../stdlib/examples/normalize-text.sg) now adopts
validated vector storage and skips the leading BOM with a borrowed
window. The previous version (`e4f312e`) removed the BOM in place using
a general text replacement function. This comparison measures both the
change in representation and the change in the application algorithm.

| Profile | Build ms | Startup and 4 KiB µs | Executable bytes | Peak KiB |
| --- | ---: | ---: | ---: | ---: |
| Previous Cranelift | 17.58 | 178.54 | 17,816 | 32 |
| Owned string Cranelift | 16.60 | 157.33 | 13,720 | 28 |
| Owned string LLVM | 60.50 | 152.49 | 13,440 | 20 |
| Rust -O | 76.68 | 407.28 | 340,112 | 2,356 |

[Raw results](string-normalize.json) use the 15-round buffer protocol
below. The new Cranelift executable is 4,096 bytes smaller. File size
includes linker alignment. Rust uses a different validator, allocator
and buffered I/O. Short process timings include startup and cannot
isolate throughput. The input contains a BOM, which exercises the new
output window. No general speed claim follows from this workload.

```sh
python3 benchmarks/application/measure_normalize.py /tmp/segel-e4f312e target/release/segel --baseline e4f312e
```

## Generic vector comparison

The [normalizer](../../stdlib/examples/normalize-text.sg) now uses the
same vector implementation as the [event example](../../stdlib/examples/vector.sg).
Compare the previous handwritten byte buffer at `00b7903` with
`Vector<u8>` and the existing checked Rust implementation. Each fresh
release compiler process builds the project for one 4 KiB input.
[Raw trials](vector-normalize.json) include the CPU, operating system,
compiler hashes, Rust version, order and individual results.

| Profile | Build ms | Startup and 4 KiB µs | Executable bytes | Peak KiB |
| --- | ---: | ---: | ---: | ---: |
| Byte buffer Cranelift | 17.16 | 168.62 | 17,784 | 32 |
| Vector Cranelift | 16.66 | 157.56 | 17,816 | 28 |
| Vector LLVM | 60.13 | 148.77 | 13,480 | 20 |
| Rust -O | 76.33 | 407.60 | 340,112 | 2,368 |

The same 15-round randomized protocol and independent Python oracle as
the buffer comparison apply. The generic version adds 32 executable
bytes on Cranelift. Startup and host scheduling can easily obscure small
timing differences. Rust uses buffered standard I/O, a different validator
and its standard runtime. These figures compare complete applications.
They do not isolate allocator speed or establish an LLM advantage.

```sh
python3 benchmarks/application/measure_normalize.py /tmp/segel-00b7903 target/release/segel --baseline 00b7903
```

## Buffer comparison

The normalizer at `9776ad7` moves
a buffer with its metadata through `append`. Version `3ac88a9` tracks
length and capacity in the caller and passes the owner to `reserve`.
Both use the same 6,160-byte budget. The [Rust implementation](normalize.rs)
uses checked arithmetic, fallible reservation, the same logical budget
and growth steps, strict UTF-8 validation and equivalent output.

| Profile | Build ms | Startup and 4 KiB µs | Executable bytes | Peak KiB |
| --- | ---: | ---: | ---: | ---: |
| Previous Cranelift | 18.30 | 178.74 | 17,776 | 32 |
| Buffer Cranelift | 18.59 | 169.86 | 17,784 | 32 |
| Buffer LLVM | 64.05 | 158.07 | 13,480 | 20 |
| Rust -O | 79.34 | 412.87 | 340,112 | 2,348 |

[Raw trials](buffer-normalize.json) include 15 randomized rounds after
a warmup on one logical CPU with warm filesystem caches and fresh
processes. Each program passed eight Python oracle cases before timing.
Five separate traced runs supplied median exit VmHWM. The wait4 RSS
samples include the Python launcher floor and cannot resolve small
programs. Rust links its standard library and uses buffered I/O and a
different validator. Its allocator overhead and I/O buffers fall outside
the logical budget. These medians describe this application on one host.
Startup dominates short runs, so small timing differences cannot establish
a throughput gain. Cranelift remains the development default given the
extra 45 ms LLVM build cost for about 12 µs less per process here.

Build both Segel revisions with `cargo build --release --locked -p segel --features llvm`.
Save the previous executable as `/tmp/segel-3ac88a9`. The memory probe
requires permission to trace child processes.

```sh
python3 benchmarks/application/measure_normalize.py /tmp/segel-3ac88a9 target/release/segel
```

## Growable text application

These original measurements use the earlier reserve-based source at `8196338`.

The [normalizer](../../stdlib/normalize-text.sgproject) reads up to 4 KiB,
validates UTF-8, removes an initial BOM and adds a final newline when
needed. Its buffer grows from 128 bytes to 4 KiB within a 6,160-byte heap
budget. The verifier uses Python's strict decoder and checks partial
transfers, invalid input, the capacity boundary, and allocation failure.
Native cases run with a 512 KiB stack limit.

| Profile | Median cold build | Median process and input processing | Executable |
| --- | ---: | ---: | ---: |
| Shared Cranelift | 19.82 ms | 176.94 µs | 17,776 B |
| LLVM | 81.31 ms | 191.47 µs | 13,480 B |
| LLVM for `owned_bytes::reserve` | 43.18 ms | 172.56 µs | 17,856 B |

Thirty randomized trials ran one 4 KiB document per process. The timer
includes process startup, input, output and wait. The
[raw samples](normalize-text-cost.json) record the compiler and executable
hashes, fixture and timing order.

```sh
python3 stdlib/examples/verify_normalize_text.py target/release/segel --llvm
```

## Headless cost

Two release compilers built the same freestanding programs. The baseline
is `de8567f`, before application grants. The comparison is `af66590`,
with windowing, graphics, input, timing, and audio. Both compilers had
the LLVM feature enabled and used the default Cranelift build for these
fixtures. The script checks output, exit status, and executable SHA-256.

| Fixture | Executable bytes in both builds | Build baseline / current | Startup baseline / current | Peak RSS baseline / current |
| --- | ---: | ---: | ---: | ---: |
| Scalar frame decoder | 5,928 | 8.55 / 8.47 ms | 156.20 / 159.29 µs | 12 / 12 KiB |
| Hosted uppercase filter | 9,296 | 12.70 / 12.74 ms | 175.16 / 174.03 µs | 32 / 32 KiB |

Each executable was byte-identical between builds. The latency medians
use 30 warm paired trials on CPU 0 with randomized within-pair order.
Startup includes process launch and wait. Peak RSS uses eight separate
samples of the tracee's Linux `VmHWM` at exit. These results cover
the two fixtures and the tested host.

```sh
python3 benchmarks/application/measure_headless.py /path/to/baseline/segel /path/to/current/segel
```

[Raw comparison](headless-comparison.json)

### Shared executable reachability

The shared build emits native objects for functions reachable from the
entry. It still checks and lowers every declaration. In 30 randomized
paired trials on CPU 0, the synthetic fixture declared 1,000 unused
public helpers and reached one. The scalar control was byte-identical.

| Fixture | Build before → after | Executable bytes before → after |
| --- | ---: | ---: |
| Scalar frame decoder | 8.48 → 8.57 ms | 6,008 → 6,008 |
| UTF-8 text buffer | 15.43 → 15.28 ms | 13,576 → 13,544 |
| Synthetic library | 44.00 → 10.36 ms | 94,856 → 5,208 |

The baseline was `8648d67`. Both builds use `--shared-ir` and the runner
checks output and exit status on every trial. The large saving applies to
the library-heavy fixture where most functions are unused.
[Raw reachability results](shared-reachability.json)

```sh
python3 benchmarks/application/measure_headless.py --reachability /path/to/baseline/segel /path/to/current/segel
```

The interactive CHIP-8 executable with an LLVM sprite function was
31,360 bytes. It dynamically requires SDL3 and libc. The installed
SDL 3.4.18 shared object is 3,316,184 bytes on the measurement host,
before any transitive platform libraries. The freestanding CHIP-8
headless executable was 17,776 bytes. Native desktop validation used
SDL's X11 software renderer under XWayland and PipeWire audio.

## Ordered input authoring

The CHIP-8 keyboard mapping originally required 16 queries and manually
associated each with a bit. The current program names one ordered group in
the manifest and reads it through `host::held_mask(.keypad)`. Both produce
the same bits on the independently validated demo.

Three exploratory GLM-5.3-Flash blocks used the free NVIDIA route through
OpenCode 2.5.1, low reasoning effort, a 75-second request limit, and one
request per lane. The model generated a function body that summarizes
six actions with a pause override. Each accepted body was checked against
all 128 possible input states. Rust received the same grouped abstraction
through a trusted API. This measured small-fragment authoring with
restricted provider tools.

| Block | Workflow | Validated | Input | Output | Reported reasoning | Request elapsed |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| Body | Segel per-action | Yes | 239 | 144 | 12 | 4.07 s |
| Body | Segel ordered group | Yes | 257 | 31 | 11 | 6.48 s |
| Body | Rust ordered group | Envelope | 260 | 54 | 0 | 1.52 s |
| Body or declaration | Segel per-action | Yes | 251 | 148 | 681 | 11.84 s |
| Body or declaration | Segel ordered group | Parse | 269 | 47 | 0 | 2.02 s |
| Body or declaration | Rust ordered group | Envelope | 272 | 32 | 16 | 1.82 s |
| Body, declaration, or expression | Segel per-action | Type | 256 | 118 | 7 | 4.27 s |
| Body, declaration, or expression | Segel ordered group | Yes | 274 | 48 | 0 | 2.87 s |
| Body, declaration, or expression | Rust ordered group | Yes | 277 | 33 | 4 | 2.27 s |

The first grouped Segel response used 78% fewer output tokens than the
per-action response. It took longer to arrive. In the second block,
the grouped Segel draft used a bare final conditional with expression
branches. Rust supplied a declaration in the body-only block and a bare
expression in the declaration-compatible block. The compiler now accepts
an exhaustive final conditional with a single expression in each arm.
Replaying the unchanged grouped Segel draft passed all 128 cases.
Both original Rust answers also passed on replay after accepting their
declaration or expression as a body.

The third block used the updated Segel compiler and allowed bare
expressions in both languages. The per-action Segel response tried to
cast a Boolean to an integer and failed type checking. Both grouped
drafts passed. Their local validation took 8.0 ms for Segel's interpreter
and 60.6 ms for the sandboxed Rust build and executable. The Rust request
finished sooner and used fewer input-plus-output tokens in this block.
The blocks changed response transport and, in the third block, the
compiler. The development-cost gap and application-level comparison
remain open.

[Body-only trace](input-authoring.json) ·
[Declaration-compatible trace](input-authoring-declaration.json) ·
[Exact response replays](input-authoring-replay.json) ·
[Expression-compatible trace](input-authoring-tail.json)

## Module constants and fixed array expressions

Two preserved GLM drafts originally stopped at module constants. Both
now check their declarations and array expressions such as
`WIDTH * BATCH`. The first then reaches an arity error and the second
reaches an unresolved function. These were exact replays of rejected
submissions, and neither validates. [Replay evidence](module-constant-replay.json)

An isolated debug-build screen checked 3,000 small functions with
fixed arrays. The same literal source took 33.55 ms on both compilers.
On the new compiler, replacing the literal lengths with uses of 256
independent arithmetic constants took 36.93 ms against 33.44 ms for
literals. Each result is a median of 20 warm paired trials on CPU 0.
The emulator keeps common sizes and pacing in a shared layout module.
[Check-time samples and fixture parameters](module-constant-check-cost.json)

## Complete graphical application screen

The December 13 screen used GLM-5.3-Flash on the free NVIDIA route
through OpenCode 2.5.1 at low reasoning effort. The task was to write a complete small
application that animates a stripe across a 5×3 framebuffer, reacts to
a flip action, exits on window close, and paces presentation. Segel was
given an application manifest. Rust received an equivalent typed host
adapter linked to the same C SDL3 provider. Trusted integration code
was supplied in both lanes. The model wrote all application behavior.

The second block reversed lane order with the same task, prompts, and
deadline. All four first submissions compiled and failed the frame
oracle. They left black pixels transparent, and both Segel drafts
also retained pixels from earlier frames. A fresh session per lane
received the same visible feedback and its previous response. All four
repairs passed simulated profiles covering flips, close, presentation
failure, and virtual time. They also compiled native executables. In
the sandboxed SDL dummy driver, all five texture uploads per executable
matched the independent frame hashes.

| Block | Workflow | Validated | Requests | Input | Output | Reported reasoning | Request time | Local validation, build and run | Native bytes |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | Rust | After repair | 2 | 1,091 | 428 | 96 | 106.65 s | 0.68 s | 17,960 |
| 1 | Segel | After repair | 2 | 1,094 | 520 | 31 | 26.72 s | 0.23 s | 18,096 |
| 2 | Rust | After repair | 2 | 1,091 | 427 | 162 | 31.48 s | 0.66 s | 17,960 |
| 2 | Segel | After repair | 2 | 1,093 | 504 | 12 | 13.88 s | 0.22 s | 18,096 |

The costs include both attempts. Local wall time sums simulation,
compilation, linking and native validation. It excludes trusted fixture
setup and the time to formulate the shared feedback. Segel used
43 reported reasoning tokens across both blocks versus 258 for Rust,
and 3,211 input-plus-output tokens versus Rust's 3,037. Summed request
and local time was 41.05 s for Segel and 139.48 s for Rust. The 100.97 s
Rust first request in block 1 accounts for most of that difference.
The direction held in the second block with the reversed order.
This result covers one repeated task and a matched host abstraction.
Provider-reported tokens and request times cannot isolate remote
computation. Practical ecosystem and larger application comparisons
remain open.

[First responses and failed validations](complete-application-screen.json) ·
[First repairs](complete-application-repair.json) ·
[Reversed-order first responses](complete-application-repeat.json) ·
[Reversed-order repairs](complete-application-repeat-repair.json)

```sh
python3 benchmarks/application/complete_screen.py \
  --opencode /path/to/opencode --segel /path/to/segel \
  --out /tmp/segel-application-screen.json
```

Supply the authorized `NVIDIA_API_KEY` through the environment for a
live run. `--controls-only` builds and validates the trusted controls.
`--replay FILE` revalidates an archived response with the original
compiler and host runtime. `--repair-from FILE` repeats the recorded
repair setup for the specific black-pixel failure above.

## Empty slot cleanup

The shared speed pass tracks the first 64 owning slots in a function.
Other slots retain all drops. Writes establish ownership. Moves and drops
end it. At a join, a single predecessor that can still hold an allocation
keeps cleanup necessary. Analysis converges before rewriting instructions.
The optimization leaves initialization, source-level drop order, and the
independent reference model unchanged.

Compared with `0bba388`, GNU `size` reports a reduction in text from
8,765 to 8,477 bytes for the same normalizer and from 1,620 to 1,133
bytes for `examples/box-fields.sg`, both built with `--shared-ir`.
The normalizer ELF stayed at 17,784 bytes. Cranelift median build
time changed from 18.87 to 19.14 ms and startup-inclusive processing
from 178.67 to 175.59 µs over 15 rounds. The [samples](empty-drops.json)
use the Buffer comparison protocol above. The timing changes are small.
The measured benefit here is reduced generated code.

```sh
python3 benchmarks/application/measure_normalize.py /tmp/segel-0bba388 target/release/segel --baseline 0bba388
target/release/segel emit-ir --opt stdlib/normalize-text.sgproject
```

## Sealed vector comparison

[Raw measurements](sealed-vector-normalize.json) compare the normalizer
at `56a1f4f` with sealed prefix views, consolidated growth and string
adoption. Both Segel builds use the 6,160-byte budget. The harness pins
one CPU, checks eight inputs, then measures 15 randomized rounds of fresh
builds and startup-inclusive runs on a 4 KiB UTF-8 input with warm caches.
It checks the output against Python on every run. Five additional runs
measure peak memory. All completed without retries. The report records
the hardware, compiler hashes, flags via the harness, and trial order.
The Segel compilers used Rust 1.100.1, release mode and the LLVM feature.
The LLVM route used Clang 23.1.7.

| Median | Build ms | Startup and 4 KiB µs | ELF bytes | Peak KiB |
| --- | ---: | ---: | ---: | ---: |
| Previous Cranelift | 19.05 | 181.90 | 13,720 | 24 |
| Sealed Cranelift | 19.62 | 163.50 | 17,856 | 28 |
| Sealed LLVM | 67.67 | 171.87 | 13,480 | 20 |
| Rust -O | 83.03 | 463.96 | 340,112 | 2,364 |

The stronger API costs 0.57 ms in median Cranelift build time and
4,136 executable bytes here. Keep the invariant checks. Investigate
code layout and owner transfers before attributing the size change to
one operation. Startup noise limits conclusions about throughput.
Rust has different I/O buffering, validation and runtime costs. This
comparison measures the whole program and supplies no model cost data.

```sh
python3 benchmarks/application/measure_normalize.py --baseline 56a1f4f /tmp/sg-56a1f4f target/release/segel
```

## Binary32 coordinate transforms

The [Segel project](../../stdlib/transform.sgproject) and [Rust control](transform.rs)
read two little-endian u16 counts. They construct a 256-column grid of
32,768 points in a generic vector and run 64 affine transforms per point.
Each frame counts contacts within a radius of five around a moving center.
The result is one little-endian u32 hit count and 65,536 binary32 coordinates.
[Python](../../stdlib/examples/verify_transform.py) follows each trajectory
separately, rounding to binary32 after each operation. Every measured run
matched all 262,148 bytes, including 319,134 hits. No fast math or FMA
contraction was requested. The domain is finite and excludes NaNs.

Run from the repository root on x86-64 Linux with Clang available.

```sh
cargo build -p segel --locked --features llvm --release
python3 stdlib/examples/verify_transform.py target/release/segel --llvm
python3 benchmarks/application/measure_transform.py target/release/segel
```

[Baseline data](transform-baseline.json) use compiler 7eadf48 installed
with LLVM support. The driver pins CPU 0 on a Core Ultra 5 125H, Linux
7.3.9, Rust 1.100.1. It validates all lanes, warms caches, and runs 11
seeded randomized rounds with fresh processes and output executables.
Wall times include linking for builds and startup, allocation and file
I/O for execution. Throughput divides 2,097,152 point updates by that
full time. The mixed lane selects LLVM for `app::step` alone.

| Lane | Build ms | Run ms | M updates/s | ELF bytes | Compiler / program VmHWM KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Shared Cranelift | 19.06 | 18.88 | 111 | 13,800 | 9,516 / 144 |
| LLVM | 56.27 | 10.24 | 205 | 13,440 | 6,228 / 144 |
| Mixed | 34.00 | 18.86 | 111 | 17,968 | 9,568 / 144 |
| Rust | 87.31 | 3.24 | 648 | 341,096 | 146,448 / 2,392 |

Times and memory are medians. Five separate traced runs read each process's
exit VmHWM. Compiler peaks exclude subprocesses such as Clang and the linker.
Kernel accounting reported less than the 256 KiB point array for these
short-lived Segel programs. Treat those values as undercounts. Raw wait4
peaks include the launcher floor. Segel reserves 262,152 logical heap bytes
including its header. Rust uses fallible exact reservation, ordinary Vec
initialization and buffered standard I/O without a matching logical quota.
The Rust build strips symbols and keeps overflow checks. Runtime, allocator
and linking differences limit any general conclusion.

The [initial timing screen](transform-initial.json) invoked Rust via rustup.
The first attempt at traced memory measurement stopped at the rustup
re-exec with wait status 133 before serializing that run. The retained
baseline invokes the toolchain compiler directly. During workload development
a redundant borrow on a store and an absent stream grant failed checking.
The final program uses the input stream for bounded dimensions. The oracle
also covers short headers, invalid dimensions, partial transfers, empty
vectors and allocation failure one byte below the required budget.

### Removing redundant NaN checks

The [second set of trials](transform-optimized.json) uses the same
workload hashes, options and schedule. Native emitters omit normalization
of arithmetic intermediates consumed only by another arithmetic operation
or a comparison. The final observed bits remain strict. The same Python
oracle matched every byte on all 44 timed executions.

| Lane | Build ms | Run ms | M updates/s | ELF bytes | Compiler / program VmHWM KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Shared Cranelift | 18.55 | 16.36 | 128 | 13,800 | 9,504 / 144 |
| LLVM | 54.48 | 5.29 | 397 | 13,440 | 6,184 / 144 |
| Mixed | 34.13 | 16.13 | 130 | 17,968 | 9,576 / 144 |
| Rust | 88.29 | 3.21 | 654 | 341,096 | 146,476 / 2,332 |

The two compiler versions ran in separate sessions. LLVM's execution
range moved from 10.16–10.40 ms to 5.23–7.38 ms. Shared Cranelift moved
from 18.66–19.80 ms to 16.14–18.62 ms. Build ranges overlap. These are
observations for one application and machine. The data support retaining
the cheaper development build and the optional LLVM route. Using these
medians, LLVM recovers its 35.93 ms extra build cost over shared Cranelift
on the fourth execution. The Rust control remains faster at execution.
The mixed build crosses native boundaries inside the point loop and
provides little throughput benefit here. Memory caveats above still apply.
