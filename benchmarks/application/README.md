# Application capability measurements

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

The interactive CHIP-8 executable with an LLVM sprite function was
31,400 bytes. It dynamically requires SDL3 and libc. The installed
SDL 3.4.18 shared object is 3,316,184 bytes on the measurement host,
before any transitive platform libraries. The freestanding CHIP-8
headless executable was 17,912 bytes. Native desktop validation used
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
