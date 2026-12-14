# End-to-end project baseline

The controlled baseline compares Rust source, structured Rust bodies,
Segel source, and Segel statement-only edits with persistent IR. The
model sees task instructions, focused context, and authorized feedback.
The harness owns validation and repair. Autonomous trials use a separate
report and let the model choose when to inspect, edit, test, and build.

## Frozen controlled comparison

The compiler comes from `4044594`, with binary SHA-256
`19f8bda74d4a76628dbdb5acdadc1fcb55f1c42f7321a64f931e737e1271758a`.
The checkpoint pins the harness hash, Rust version, OpenCode 2.5.1,
`nvidia/z-ai/glm-5.3-flash`, task order, seeds, and attempt budgets.
Keep the original compiler binary when resuming. Each block uses
16 visible inputs and 48 disjoint native holdouts per candidate.
The complete schedule is five tasks, four repetitions, and four lanes.
[Tasks, prompts, and runner](project_maintenance.py)

One full balanced repetition recovered after the runner paused on
two consecutive timeouts. It includes all five task variants.

| Workflow | Validated | Total elapsed | Elapsed per validated task | Local work | Provider timeouts |
| --- | ---: | ---: | ---: | ---: | ---: |
| Rust source | 5 / 5 | 202.11 s | 40.42 s | 0.678 s | 0 |
| Rust bodies | 4 / 5 | 225.44 s | 56.36 s | 0.539 s | 1 |
| Segel source | 4 / 5 | 334.29 s | 83.57 s | 0.216 s | 1 |
| Segel statements and persistent IR | 2 / 5 | 325.05 s | 162.53 s | 0.072 s | 3 |

Every successful trial passed on the first attempt. All five failed
requests emitted a step-start event and timed out without text, usage,
or a candidate. The reported cost on observed steps was zero. The
elapsed totals include those timeouts. Reasoning-token coverage is
incomplete for the three lanes with timeouts. Results describe this
hosted alias and run, with only one repetition per task so far.
[Raw balanced checkpoint](results/glm-53-flash-project-maintenance-balanced-first.json)

### Bottlenecks in the observed traces

1. **Hosted completion dominates the cost.** Each lane spent more
   than 99.6% of its elapsed time inside the OpenCode request envelope.
   Five deadlines were reached before the harness had any code to
   check. That envelope includes remote latency and CLI overhead.
2. **Successful requests varied widely even within the same task.**
   Rust source used 6,323 reported reasoning tokens and 79.53 seconds
   in the network-bias request. Rust bodies used 816 and 14.90 seconds
   for the same task. On signed center, Rust bodies took 56.78 seconds
   and Rust source took 35.09 seconds. These are paired observations,
   with each task sampled once.
3. **The current run leaves syntax and repair cost underdetermined.**
   Every returned candidate in this prefix passed the visible and
   held-out tests. Segel statement prompts used 5,652 UTF-8 bytes
   across five requests, versus 4,992 for Rust source. The byte
   comparison includes the lane instructions and gives no causal
   estimate of latency or token usage.
4. **Local validation is already small relative to model time.**
   The statement lane used 72 ms of local wall time across the
   balanced repetition. The [scripted repair replay](maintenance.md)
   measures the larger relative local advantage directly. The present
   traces give little basis for a compiler optimization aimed at
   hosted elapsed time.

### Resumed controlled checkpoint

The frozen comparison completed all 20 balanced blocks. These totals include
all 80 matched trials, including timeouts and other unsuccessful attempts.
[Complete frozen comparison](results/glm-53-flash-project-maintenance-20-blocks.json) ·
[17-block checkpoint](results/glm-53-flash-project-maintenance-17-blocks.json) ·
[15-block checkpoint](results/glm-53-flash-project-maintenance-15-blocks.json)

| Workflow | Validated | Total elapsed | Elapsed per validated task |
| --- | ---: | ---: | ---: |
| Rust source | 17 / 20 | 802.53 s | 47.21 s |
| Rust bodies | 15 / 20 | 824.46 s | 54.96 s |
| Segel source | 15 / 20 | 1,039.26 s | 69.28 s |
| Segel statements and persistent IR | 13 / 20 | 1,175.68 s | 90.44 s |

The added network-bias block exposed a specific repair failure.
Structured Rust used signed `i32::saturating_sub(500)` to implement
a floor at zero. The visible check reported that `decode(0, 0)`
should return zero. The second answer kept the same subtraction and
failed that check again. The Segel source lane also used a repair
request in that block and eventually validated. The frozen baseline
uses its original feedback in every repetition.

The first Segel source response in that block used a local named
`result`. Its algorithm passed after a model repair that changed the
identifier to `value`. With the contextual return-value binding,
the unchanged first response compiles, passes the 16 visible checks,
and passes the independent native stream oracle. The replay also
measured `decode(0, 0) = -500` for both Rust attempts against an expected
zero. This is a concrete input and value pair for a feedback ablation.
These local replays do not estimate hosted repair or token savings.
[Replay harness](project_repair_replay.py) · [Raw results](results/project-repair-replay.json)
[Paused checkpoint with the incomplete block](results/glm-53-flash-project-maintenance-second-pause.json)

## Matched autonomous agents

The two maintenance agents use the same four operations and the same
eight-step model budget. Both can inspect a revision, atomically edit
two function bodies, run visible checks, and build an executable. The
Rust control checks source with the compiler and runs native
development tests. Segel reuses the checked project and IR interpreter.
A separate host checks the resulting stream executable on the hidden
records, empty input, and a truncated record. The socket sends only
tool requests and visible replies. Candidate builds and executions
run in network-isolated workspaces without provider credentials.

The application scenario uses the same tool permissions and starts
from three empty source files. Both models implement the complete
binary utility, including standard I/O and EOF handling. Both lanes
use native development tests for the complete application. The
application has its own two-repetition checkpoint for the base-128
format. Trusted controls validated both modes through the same
independent stream oracle.

The two hosted application repetitions produced one validated Rust
executable. That trial took 152.08 seconds and passed the 48 held-out
records, empty input, and a truncated record. The other Rust trial and
both Segel trials timed out at 160 seconds after retrieving context
without submitting code. Total elapsed time was 312.09 seconds for
Rust and 320.01 seconds for Segel, including all three timeouts. The
successful Rust trial reported 7,681 reasoning tokens. Usage from
unfinished steps is unavailable. Segel had no validated application
to carry forward into a matched longitudinal run.
The Rust tool server spent 233 ms in recorded calls. OpenCode emitted
the accepted edit roughly 142 seconds after starting the step that
followed context retrieval. The step interval includes inference
and provider or framework delays.
[Raw application results](results/glm-53-flash-project-application-frozen.json)

A separate hosted profile supplies a reusable fill-or-EOF helper to
both languages and bundles validation into the edit call. Segel also
uses its source library's `write_all` and a type-inferred signed
endian store. The project starts with three empty application files.
Two trusted controls passed. The model pair on seven-bit groups
timed out in both languages after reading the empty workspace,
without submitting candidates. Those responses cannot distinguish
provider latency from reasoning or language difficulty.
[Hosted profile](project_hosted.py) ·
[Raw default-effort pair](results/glm-53-flash-project-application-stream-default.json)

### Model-written signed-center applications

The low-effort pair produced complete Rust and Segel implementations.
Both programs passed the visible cases and, on an independent rebuild of
the exact accepted source, the 48 held-out records, empty input, and a
truncated record. The original runner marked both unsolved because
its parent process looked for an executable at the wrong path. The
raw trace retains those statuses. The corrected parent path is
tested through the same tool subprocess transport.

| Language | Elapsed | Input | Output | Reasoning | Full-file edits |
| --- | ---: | ---: | ---: | ---: | ---: |
| Rust | 131.40 s | 4,229 | 183 | 736 | 2 |
| Segel | 129.84 s | 14,984 | 703 | 4,268 | 6 |

Segel's accepted code used type-inferred signed endian loads and
stores, checked `core::abs`, and the reusable stream helpers. Its
first edits tried `loop` and bare `if` conditions. The final edit
used recursion to process the stream. Both exact candidates processed
all 65,536 possible records across eight separate runs. On one stream
with a 512 KiB stack, Rust wrote all 262,144 expected bytes. The
recursive Segel program terminated after writing 64,956 bytes.
The original application oracle therefore validates record behavior
and truncation, with the more demanding stack case remaining a
failure for the model's Segel implementation. This pair changed both
the record format and the reasoning setting relative to the
default-effort application pair.
[Raw low-effort pair](results/glm-53-flash-project-application-numeric-low.json) ·
[Independent replay](results/project-application-numeric-low-replay.json) ·
[Exhaustive and bounded-stack probes](results/project-application-numeric-low-stress.json)

### Stream repair and control-flow friction

In a separate controlled repair, GLM received the accepted Segel source
and a short, verified `while (true)` hint. It replaced recursion in one
response, taking 7.59 seconds with 503 reported input tokens, 268 output
tokens, and 6 reasoning tokens. The unchanged response passed the original
holdouts and processed all 65,536 records in one run with a 512 KiB stack.
The repair took place after the algorithm was already implemented and
has no matched Rust repair in this run.
[Raw repair and stress result](results/glm-53-flash-application-stream-repair.json)

The first three application edits used `loop` as a block opener and
the fourth reached an unparenthesized `if`. The updated parser accepts
both forms. Rechecking all six exact submissions exposed a duplicate
local declaration in the first edit and an implicit `i16`-to-`i32`
conversion in edits two through five. The sixth edit still compiled.
This isolates syntax friction from the separate type and binding rules.
Rewriting only the accepted repair’s loop and conditions reduced it from
1,014 to 988 source bytes and passed the same bounded-stack probe.
[Raw compatibility replay](results/project-application-loop-replay.json)

### Same-task reasoning-effort screen

The signed-center rerun used one iteration per language and setting,
with the same prompts, seed, deadlines, loop-capable Segel compiler,
and validation criteria. The two settings ran as sequential blocks.

| Effort | Language | Passed holdouts and 512 KiB stack | Elapsed | Input | Output | Reasoning | Edit calls |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| Low | Rust | Timed out | 160.01 s | — | — | — | 0 |
| Low | Segel | Yes | 57.72 s | 6,481 | 369 | 1,000 | 3 |
| Max | Rust | Yes | 70.99 s | 4,754 | 394 | 2,778 | 1 |
| Max | Segel | Yes | 108.28 s | 8,684 | 707 | 6,039 | 1 |

All three submitted executables processed all 65,536 records in one
bounded-stack run. The low-effort Segel implementation used `loop`
and bare conditions. Its reasoning count was 77% below the earlier
low-effort Segel attempt on the same prompt, with half as many edits.
One sample per lane leaves provider variability and sampling effects
unresolved. The Rust timeout had no reported usage. In the completed
max-effort pair, Segel still took longer and used more reasoning.
[Low-effort trace](results/glm-53-flash-application-loop-low.json) ·
[Max-effort trace](results/glm-53-flash-application-loop-max.json) ·
[Low stress replay](results/project-application-loop-stress-low.json) ·
[Max stress replay](results/project-application-loop-stress-max.json)

The first low-effort Segel edit ended with a bare function result.
That spelling now uses the checked return path. The exact first
submission now compiles and still fails the native holdouts. The
successful third edit used `core::abs` to repair the negative
distances. The visible feedback now gives the first signed mismatch
in either language. For this run, input bytes `[0, 255]` produced
`-136` where the oracle expected `136`.
[Tail-expression replay](results/project-application-function-tail-replay.json)

Across eight shuffled sustained runs of the exact max-effort
implementations, median wall time was 6.93 ms for Rust, 29.29 ms for
shared Cranelift, and 29.22 ms for LLVM. These timings include the
sandbox. An engineering prototype batched the same Segel decoding
operation in fixed buffers. In a separate shuffle it took 7.07 ms,
compared with 29.94 ms for the original Segel candidate and 7.78 ms for
Rust. Both Segel variants passed the original EOF and truncation
checks and the 512 KiB stack probe. The prototype changes how much
I/O is completed before a host error, and was hand-written.
[Exact-application profiles](results/project-application-loop-native.json) ·
[Batch prototype](results/signed-center-batched-prototype.sg) ·
[Batch measurements](results/project-application-batched-prototype.json)

### Integer selection and conversion

`core::min` and `core::max` use the existing checked integer types and
an ordered compare and select. In a network-bias replay,
`core::max(500, word(first, second)) - 500` reduced the generated Segel
module from 150 to 107 source bytes. Clamping before the subtraction
also avoids overflow across the full input integer range. All original
holdouts and the sustained check passed. The change offers an
equivalent to Rust's integer methods. This replay measures source
size and correctness.
[Selection replay](results/project-network-bias-max-replay.json)

### Typed boundaries and iterative applications

The compiler now infers lossless widening at typed scalar declarations,
assignments, arguments, and returns. An immutable primitive declaration
can reuse the previous binding name, and a primitive-valued conditional
can select the result of its two arms. Original operator typing and
checked arithmetic apply inside these expressions.

Replaying the six original signed-center submissions recovered two after
widening. Both passed the ordinary holdouts and ran out of stack on
65,536 records. Immutable shadowing recovered three earlier iterative
submissions. All three passed the ordinary and sustained checks. The
minimal-context network-bias trace contained three edits using
`let val = if raw < 0 { 0 } else { raw };`. The new compiler accepted
the first two unchanged, and they passed all checks. The third retained
a separate parser error at the semicolon after its loop. These replays
measure compatibility, correctness, and stack behavior.
[Widening](results/project-widening-replay.json) ·
[Shadowing](results/project-immutable-shadowing-replay.json) ·
[Conditional values](results/project-if-value-replay.json)

The source library's `read_records` exposes the complete record prefix,
trailing byte count, and stop reason using caller-owned scratch space.
The signed-center library example batches output with `write_all`. It
reuses the same decoder and keeps the complete prefix available even
when a later read returns an error. All variants passed empty input,
truncation, the original holdout, and 65,536 records with a 512 KiB
stack limit. Median elapsed time includes the sandbox. The benchmark
used one warm-up per candidate and eight randomized rounds on CPU 0.

| Application | Origin | Median sustained wall time |
| --- | --- | ---: |
| Rust | Model submission | 7.51 ms |
| Segel, per-record I/O | Model submission | 29.82 ms |
| Segel, manual batching | Engineering prototype | 7.42 ms |
| Segel, `read_records` and `write_all` | Engineering example | 6.85 ms |

The paired control is the exact max-effort Rust submission. The Segel
record-library example is hand-written. The measurements show the
effect of explicit batching on this workload. The timing difference
between the batched variants is small relative to the cost of per-record
I/O. The scripted host tests also verify partial transfers, interruption,
and a terminal error after progress.
[Library example](results/signed-center-record-library.sg) ·
[Pinned measurements](results/project-application-record-library.json) ·
[Unpinned screen](results/project-application-record-library-unpinned.json)

### Fresh low-effort application trajectories

Both languages completed the minimal-context network-bias application.
Segel used five edits and reported 4,004 reasoning tokens. Rust used two
edits and reported 214. The extra min/max documentation was tested in a
second block. Rust completed in three edits. Segel fetched context and
timed out before an edit. Usage on that lane reflects only its completed
step. The compiler in these blocks predates primitive-valued conditionals.
[Minimal context](results/glm-53-flash-application-network-context-minimal.json) ·
[Focused context](results/glm-53-flash-application-network-context-focused.json)

The first independent low-effort seven-bit-groups block also passed in
both languages, including the 512 KiB stack run. Rust used two edits,
149 reported reasoning tokens, and 74.91 seconds. Segel used six edits,
3,545 reported reasoning tokens, and 130.15 seconds. Three Segel
submissions used numeric payload patterns such as `.Ok(0)`. Two further
submissions used `while (true)` without a return after the loop. This
block was run on the widening compiler before the subsequent surface
changes. The literal-true loop rule recovered both of the latter edits
unchanged. They passed the original native holdouts and sustained check.
[Seven-bit trace](results/glm-53-flash-application-seven-bit-widening-low.json) ·
[Independent bounded-stack replay](results/project-seven-bit-widening-bounded-stack.json) ·
[Literal-true loop replay](results/project-while-true-replay.json)

The pre-loop compiler comparison on the same task and reasoning setting
timed out in both lanes after repair attempts. Neither lane produced a
validated executable within the deadline. Replaying the six Segel edits
with the current compiler recovered four previously rejected submissions.
All four passed the independent holdouts and the sustained check. The
provider run stopped after those two timeouts. The next paired current
compiler and record-library blocks remain unmeasured.
[Pre-loop trace](results/glm-53-flash-application-seven-bit-pre-loop-low.json) ·
[Current compiler replay](results/project-seven-bit-pre-loop-replay.json)

For the tagged-counter longitudinal step, both accepted max-effort
projects rebuilt and passed the 512 KiB stack precheck. Both low-effort
agents retrieved the starting files and timed out at the 160-second
deadline without submitting an edit. This block provides no validated
follow-up and no complete reasoning counts.
[Tagged-counter trace](results/glm-53-flash-application-tagged-followup-low.json)
The retry timed out in both lanes as well.
[Tagged-counter retry](results/glm-53-flash-application-tagged-followup-repeat.json)

Both submitted Segel edits used an omitted slice end. Replaying those
unchanged edits after adding open-ended slice syntax moved both failures
from parsing to type checking. Both still use an `i32` where a slice
operation requires `usize`. Neither produced an executable.
[Open-ended slice replay](results/project-open-slice-replay.json)

### Hosted record-library comparison

The low-effort seven-bit application offered both languages equivalent
record batching helpers and asked for fixed-size batches. Both complete
model-written submissions passed the original holdouts and all 65,536
records under a 512 KiB stack limit. Rust used the helper. Segel kept
per-record transfers in all three edits. The first Segel edit used
`core::store_le(&mut out, ...)` where the intrinsic expects the
named writable byte storage. The next edit treated an invalid record as a
stream failure. Visible feedback identified the difference.

| Workflow | Edits | Reported input | Output | Reasoning | Development elapsed | Median sustained runtime |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Rust | 1 | 3,969 | 241 | 1,682 | 144.30 s | 5.37 ms |
| Segel | 3 | 7,658 | 1,332 | 2,683 | 90.37 s | 27.93 ms |

Native runtimes use the exact verified executables, a warm-up per lane,
and eight randomized paired runs on CPU 0. The wall times include the
sandbox. The hosted development times describe a single paired block.
It shows that providing the helper alone did not yield comparable
generated implementations on this task.
[Hosted trace](results/glm-53-flash-application-seven-bit-record-library-low.json) ·
[Bounded-stack verification](results/project-seven-bit-record-library-bounded-stack.json) ·
[Native measurements](results/project-seven-bit-record-library-native.json)

The focused batching profile removed the competing unbatched guidance
and supplied the same output-prefix abstraction to both languages.
Both adopted the helper in their seven-bit drafts. Segel timed out after
three compiler-rejected edits. Rust passed visible validation but
returned success for the incomplete record in a native holdout.
[Focused generation trace](results/glm-53-flash-application-focused-records-low.json) ·
[Independent replay](results/project-focused-records-bounded-stack.json)

A signed-center maintenance block started from the two previously
validated seven-bit applications. Both generated batched executables
processed all 65,536 records under a 512 KiB stack limit. Rust passed
all holdouts in two edits. Segel passed ordinary and empty inputs after
four edits and returned success on the truncated stream. Both models
used the batch helpers. The record library now exposes a distinct
`.Truncated` outcome alongside clean EOF. A manual repair to that exact
Segel submission used the new outcome, preserved the rest of its
algorithm, and passed all native checks.
[Signed-center maintenance trace](results/glm-53-flash-application-focused-signed-followup.json) ·
[Bounded-stack replay](results/project-focused-signed-followup-bounded-stack.json) ·
[Manual framing repair](results/project-explicit-truncation-replay.json)

In a fresh matched follow-up with the explicit framing interface, every
Segel submission used `record_boundary` and handled `.Truncated`. The
session ended in 152.84 s after six compiler rejections. The rejected
edits included module-level constants, an omitted width argument,
and matching directly on the batch struct. Rust timed out at 160 s
after two submissions. Neither session produced an executable accepted
for independent verification. The Segel request reported 2,570
reasoning tokens. Rust reported 587 reasoning tokens in partial usage
events before the timeout.
[Framed follow-up](results/glm-53-flash-application-framed-signed-followup.json) ·
[Independent replay](results/project-framed-signed-followup-bounded-stack.json)

The compiler now suggests a local `let` for module-level constants, shows
checked parameter types on arity errors, and names the actual scrutinee
type when a match is invalid. Rechecking the same six submissions
preserved all six rejections, error codes, and source spans, while
making four of the messages more specific.
[Diagnostic replay](results/project-framed-diagnostic-replay.json)

### Local small-model maintenance and record generation

Qwen2.5-Coder 3B repeated the existing byte-splice maintenance task with
the same model digest, first prompts, example, two-attempt limit, and
51 development and held-out cases as the historical comparison. Both
source trials from the current Segel compiler passed after one attempt.
They emitted the byte-for-byte same source as all four historical Segel
attempts. Its final expression is now a checked return. The structured
Segel lane and Rust source lane still failed both repetitions.

| Current workflow | Validated | Requests | Evaluated input tokens | Output tokens | Total elapsed |
| --- | ---: | ---: | ---: | ---: | ---: |
| Rust source | 0 / 2 | 4 | 1,394 | 512 | 57.22 s |
| Segel source | 2 / 2 | 2 | 590 | 158 | 25.71 s |
| Segel named body | 0 / 2 | 4 | 1,226 | 188 | 29.48 s |

The historical Segel source lane completed zero of two, using 1,386
evaluated input tokens and 312 output tokens across four requests.
Accepting the final expression removed both repair requests in the new
run. This is a repeated result on one maintenance task with identical
successful responses. It establishes local compatibility and an observed
development-cost improvement on this task. The sample cannot support
a general comparison with Rust or with the hosted experiments.
[Historical VM screen](results/qwen25-coder-3b-vm-example.json) ·
[Current VM screen](results/qwen25-coder-3b-vm-current-surface.json)

On two independent packed-record tasks, the same local model validated
Segel's segment-window implementation on its first attempt. Rust validated neither
task. Both languages exhausted the 128-token output allowance on their
polynomial-update submissions. That task leaves language learnability
and the generation budget confounded. DeepSeek-Coder 1.3B validated neither
language in one matched segment-window block.
[Packed-record Qwen screen](results/qwen25-coder-3b-records-current-surface.json) ·
[DeepSeek screen](results/deepseek-coder-1-3b-records-current-surface.json)

### Broader Qwen 3B comparison

The next block used all five scalar and eight packed-record tasks,
plus the existing VM maintenance task. It used one repetition, holdout
seed 63149, a 192-token output allowance, and up to two requests per
task. Both Segel lanes received identical first prompts. They compiled
with `372fc72` and the frozen `4044594` respectively. The model weights,
CPU inference settings, deadlines, and holdouts were shared across
lanes. All failed requests contribute to the totals.

| Source workflow | Validated | First attempt | Requests | Evaluated input | Output | Inference | Other elapsed | Time per validated task |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Rust | 6 / 14 | 6 | 22 | 5,637 | 3,161 | 304.93 s | 1.66 s | 51.10 s |
| Segel at `372fc72` | 1 / 14 | 1 | 27 | 7,940 | 2,439 | 251.52 s | 0.32 s | 251.84 s |
| Segel at `4044594` | 0 / 14 | 0 | 28 | 8,345 | 2,518 | 236.94 s | 0.23 s | — |

The Segel completion was VM maintenance. The separate named-body VM
control failed both attempts. None of the Segel responses in the broad
block reached the generation allowance. Eleven Rust responses did.
Shorter Segel responses did not improve overall validated development
cost. These are single repetitions with a fixed task set, and some
verification builds ran concurrently with local inference. Timings
describe these executions. A snapshot near the end of the block
observed an Ollama worker high-water RSS of 2,275,832 KiB. The native
check records include subprocess RSS and elapsed time, including
sandbox overhead.
[Scalar traces](results/qwen-3b-matched-current-and-frozen-scalar.json) ·
[Packed-record traces](results/qwen-3b-matched-current-and-frozen-records.json) ·
[VM traces](results/qwen-3b-matched-current-and-frozen-vm.json)

Three scalar trajectories used Rust-style mutable bindings or counted
loops. Accepting `let mut`, a bare `for` header, and an unused `_`
index recovered both exact decimal-digit responses. Both passed
development and held-out cases. The same change let two normalized
remainder and two centered-distance responses compile. Those still
failed their development oracles. The clamped-sum and interval responses
also used Rust integer methods, with errors in their algorithms.
[Scalar replay](results/qwen-3b-loop-and-binding-replay.json)

The 256- and 384-token polynomial blocks each produced two complete
Segel responses and one complete Rust response. Rust's complete
response failed the oracle. At 384, the Rust repair introduced duplicate
`main` declarations and still reached the output limit. The new mutable-binding and loop syntax advanced both Segel
replays to a type error where an eight-bit byte was shifted and combined
with a wider accumulator. The compiled language still requires the
bitwise operands to agree in type. The earlier 128-token block used a
45-second timeout. The larger budgets used 60 seconds and each request
finished inside the shorter deadline.
[256-token block](results/qwen-3b-polynomial-budget-256.json) ·
[384-token block](results/qwen-3b-polynomial-budget-384.json) ·
[Polynomial replay](results/qwen-3b-polynomial-language-replay.json)

The application replay now recognizes literal payloads such as `.Ok(0)`.
All three historical edits using only `.Ok(0)`, `.Ok(1)`, and
`.Ok(2)` still leave the other `.Ok` values uncovered. The diagnostic
points to the missing fallback. The compiler does not assume the buffer
length restricts the range of a callee's integer result. A one-arm manual
repair to the first submission passed the independent application oracle
and all 65,536 records under a 512 KiB stack limit.
[Application replay](results/project-seven-bit-literal-pattern-replay.json) ·
[Manual fallback verification](results/project-seven-bit-literal-fallback.json)

The fresh two-task loop and binding comparison used the same prompts and
seed. On decimal digit, the new Segel compiler accepted the first
submission, which was byte-for-byte identical across both Segel
compilers. The earlier compiler rejected both attempts. New Segel used
219 evaluated input tokens and 71 output tokens in 8.87 seconds. Rust
also passed on its first attempt, using 129 input tokens and 88 output
tokens in 7.82 seconds. Normalized remainder still failed on both Segel
compilers. Rust passed.
[Fresh comparison](results/qwen-3b-familiar-bindings-and-loops.json)

### Source-first named editing

A named edit can now accept the complete function a model would write
for the source workflow. The compiler retains the checked declaration
and applies only the body. The Segel source and source-first lanes had
identical prompts and produced byte-for-byte identical candidates for
VM byte splice and segment window. Both passed on the first attempt.
Source-first reused the checked revision for visible IR tests and built
the accepted source for independent native holdouts.

| Qwen 3B workflow | Validated | Requests | Evaluated input | Output | Total elapsed |
| --- | ---: | ---: | ---: | ---: | ---: |
| Rust source | 0 / 2 | 4 | 1,028 | 577 | 51.21 s |
| Segel source | 2 / 2 | 2 | 537 | 149 | 20.71 s |
| Segel named body | 1 / 2 | 3 | 812 | 146 | 21.39 s |
| Segel source-first | 2 / 2 | 2 | 537 | 149 | 14.59 s |

Source-first used about 66 ms outside inference across both trials.
Ordinary Segel source used about 119 ms. Request latency accounts
for nearly all of the observed wall-time difference. Equal prompts,
outputs, and token totals show that the persistent interface can
retain source behavior on these tasks.
[VM trace](results/qwen-3b-source-first-vm.json) ·
[Segment-window trace](results/qwen-3b-source-first-record.json)

### Local multi-module maintenance

The two-module seven-bit decoder exercise gave Qwen 3B two requests per
lane and a 384-token output allowance. No lane validated. Both Rust
responses used a malformed JSON envelope. The Segel source lane reached
native execution and failed visible tests. The Segel statement lane
returned complete declarations despite the instruction to return
statements. Replaying those declarations as atomic named edits accepted
both submissions. The IR oracle then showed that both still used the old
wire layout, producing 513 where input `[1, 2]` required 257.
[Local maintenance trace](results/qwen-3b-multi-module-seven-bit.json) ·
[Named transaction replay](results/qwen-3b-multi-module-source-replay.json)

Applying the same JSON schema to each lane produced decodable envelopes
on all six requests. None validated. Rust reached a failed visible case
and then an invalid numeric conversion. Segel source reached two failed
visible cases. The statement lane still supplied declarations where the
workflow expected statements. Constraining the outer representation
removed one failure category while leaving the implementation problems
observable.
[Constrained envelope comparison](results/qwen-3b-multi-module-seven-bit-schema.json)

### Checked field widths, scalar dispatch, and repair witnesses

A requested field type can now be narrower than the input word when
the literal field width proves representability. In the four-bit
`u16`-to-`u8` extraction probe, the checked spelling used 61 bytes
and seven IR instructions. The explicit checked-cast spelling used 67
bytes and ten instructions. These counts also held after ordinary
shared IR optimization.
[Field width probe](results/project-bit-field-width-proof.json)

The fresh 256-token polynomial trial moved both Segel attempts from
type errors to incorrect results. Losslessly widening the byte before
its left shift recovered legal execution. It did not repair the
algorithm. On a different matched task, checked scalar matching recovered
Qwen's opcode dispatcher unchanged. A fresh matched repetition validated
both current Segel and Rust on the first attempt. Pre-match Segel failed
both attempts. Current Segel used 250 evaluated input tokens and 80
output tokens. Rust used 160 and 86. The independent expanded-length
screen validated in neither language.
[Bit-composition screen](results/qwen-3b-bit-composition-screen.json) ·
[Scalar-match replay](results/project-scalar-match-replay.json) ·
[Fresh scalar-match screen](results/qwen-3b-scalar-match-screen.json)

Source-first sessions can return direct callee signatures from the
checked revision and bounded scalar returns from a failed invocation.
On a 20,000-function cold-check probe with one direct call per function
after the first, median elapsed time changed from 64.85 to 66.45 ms.
Median peak RSS changed from 55,404 to 56,048 KiB over eight paired runs
on CPU 0. This compares compiler revisions containing all the semantic
changes, with other inference activity on the host.
[Cold-check probe](results/project-checked-dependency-index-cost.json)

For seven-bit groups and tagged counter, four Qwen lanes compared
visible output-only feedback with an additional observed helper return.
Rust got the equivalent value from a sandboxed native probe. Every
lane had the same visible reference cases and made one repair request
per task. None passed. The added helper value increased evaluated
input by 38 tokens per language across the two tasks. Both tagged
Segel candidates also used binary literals. The compiler now accepts
that spelling. Both exact replays reached the oracle and still failed
on the wire semantics.
[Matched witness screen](results/qwen-3b-visible-dependency-witness.json) ·
[Binary literal replay](results/project-binary-literal-model-replay.json)

### Hosted authoring and maintenance

In the first recorded autonomous maintenance block, both lanes timed out
at 160 seconds. Both generated correct code for network bias, but the
edit tools wrapped the returned declarations in a second function body.
The Segel tool rejected two such edits and the Rust tool rejected three.
Both agents spent additional model steps on the same transport error.
[Raw autonomous block](results/glm-53-flash-project-agent-first-block.json)

The named Segel transaction accepts an exact copy of the checked
declaration header and replaces only the body. The screening harness
accepts the corresponding form for Rust, including a repeated checked
import. Replaying all five rejected edits independently against revision 1
accepted all five. Each passed 16 visible cases, 48 held-out records,
empty input, and a truncated stream after native compilation. These are
replays of five responses from two trials of one task. Fresh paired trials
are needed to estimate any effect on model reasoning, completion, or cost.
[Replay harness](project_authoring.py) · [Raw replay](results/project-authoring-replay.json)

The bundled workflow runs the visible checks and native build within the
edit call for either language. The same five responses passed the
independent stream oracle in a local replay. A successful path requires
two tool calls including context, down from four. Compiler failures leave
the old revision intact. A type-correct change with a failed visible case
keeps the new revision available for repair and skips the native build.
Both screening lanes report function, input, expected result, and
observed result for a scalar mismatch. The Rust lane captures the
observed value with a bounded native probe. Segel uses its IR test
result. Hosted measurements are needed to quantify the effect on cost.

One interleaved hosted network-bias block validated all four variants.
Both bundled lanes completed with one edit and one context call.

| Workflow | Elapsed | Reported input | Reported output | Reported reasoning | Tool calls |
| --- | ---: | ---: | ---: | ---: | ---: |
| Rust named | 46.69 s | 9,020 | 758 | 1,776 | 8 |
| Rust bundled | 17.38 s | 2,429 | 354 | 620 | 2 |
| Segel named | 26.64 s | 4,932 | 462 | 947 | 4 |
| Segel bundled | 19.78 s | 2,525 | 453 | 629 | 2 |

Segel's bundled run used 34% fewer reported reasoning tokens and took
26% less time than its named run. Bundled Rust finished faster. The
named Rust agent first used signed saturation and repaired the edit
after receiving the observed `-500`. This is a single repetition on the
task that exposed the original failures. Variant effects and model
sampling variation remain confounded.
[Raw authoring block](results/glm-53-flash-project-bundled-first.json)

The two replication tasks, tagged counter and packed decimal, also
validated in every lane. Across all three balanced tasks, bundled
Segel used half as many tool calls and fewer reported input tokens
than named Segel. Its elapsed time and reasoning counts rose. Most of
the reversal came from a 141.09-second tagged-counter trial that
reported 9,449 reasoning tokens and passed its first edit. It spent
part of the submitted code rechecking byte bounds already given in
the task.

| Workflow | Validated | Total elapsed | Reported input | Cache reads | Output | Reasoning | Tool calls |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Rust named | 3 / 3 | 151.45 s | 20,681 | 11,520 | 1,869 | 5,716 | 16 |
| Rust bundled | 3 / 3 | 87.68 s | 8,974 | 0 | 1,387 | 3,139 | 6 |
| Segel named | 3 / 3 | 153.32 s | 19,783 | 8,064 | 1,650 | 8,932 | 12 |
| Segel bundled | 3 / 3 | 195.93 s | 17,116 | 0 | 1,274 | 11,287 | 6 |

Measured local tool work totaled 90 ms for bundled Segel and 516 ms
for bundled Rust. All executable holdouts passed. Bundled Rust took
less elapsed time and used fewer reported reasoning tokens on every
task in this small comparison.
[Raw replication](results/glm-53-flash-project-bundled-replication.json)

OpenCode's Agent Client Protocol supports separate sessions inside a
persistent process. The existing offline probe measured median cold
initialization and session setup of 287 ms and 409 ms, respectively, and
6 ms for a new session in an initialized process. This isolates startup,
which is small relative to hosted development requests. In the autonomous
trace, OpenCode exposes tool timestamps and usage for finished steps.
Time to first provider token, provider queue time, and usage of the
unfinished final step are unavailable in the captured CLI events.
[OpenCode ACP documentation](https://opencode.ai/docs/cli/acp/) ·
[Offline startup samples](results/opencode-2.5.1-acp-startup.json)

The follow-up runner reopens the accepted two-module Rust and Segel
projects from the bundled maintenance block, rebuilds them, and
rechecks the original native holdouts before starting a signed-center
change. Each lane starts a fresh model session and a fresh compiler
process from the previous accepted sources. The hosted driver is
provided in both stages. The follow-up measures continuity of
project state with fresh compiler state and model conversation.
[Follow-up runner](project_followup.py)

Both agents validated the signed-center follow-up in one edit. Rust
took 23.04 seconds and reported 678 reasoning tokens. Segel took
38.03 seconds and reported 1,849. Including the first bundled task,
the two-stage totals were 40.41 seconds and 1,298 reasoning tokens for
Rust, compared with 57.81 seconds and 2,478 for Segel. Seed rebuild and
validation are recorded separately. The Segel agent wrote a branch
for a signed magnitude that the Rust agent expressed with `.abs()`.
The checked `core::abs` operation reduced the replayed Segel module
from 162 to 102 source bytes with passing native holdouts. The replay
measures source size and correctness. Fresh trials measure inference
and reasoning.
[Raw follow-up](results/glm-53-flash-project-followup.json) ·
[Magnitude replay](results/project-signed-center-abs-replay.json)

## Reproduce and resume

The local comparison uses the installed Qwen model and the Ollama loopback
endpoint. Use the compiler revisions in the report to repeat the frozen
comparison. Each corpus checkpoints independently. Run with the same
arguments and `--resume` to continue an incomplete checkpoint.

```sh
python3 benchmarks/llm-devcost/matched.py \
  --segel /tmp/segel-showcase-language --compiler-revision 372fc72 \
  --historical-segel /tmp/segel-showcase-compiler --historical-revision 4044594 \
  --model qwen2.5-coder:3b --context focused --corpus records --tasks 8 \
  --workflow rust segel-source segel-historical --seed 63149 --trials 1 \
  --attempts 2 --max-output 192 --threads 8 --timeout 60 \
  --out /tmp/segel-qwen-matched-records.json
python3 benchmarks/llm-devcost/project_local.py \
  --segel target/release/segel --model qwen2.5-coder:3b \
  --task seven_bit_groups --out /tmp/segel-qwen-local-maintenance.json
```

Add `--constrain-envelope` and choose a fresh output path to apply the
same two-string JSON schema to each lane.

Repeat the bounded repair comparison with
`python3 benchmarks/llm-devcost/project_checkpoint.py --segel target/release/segel --out /tmp/segel-witness.json`.
It uses locally installed Qwen 3B with one request for each task and lane.

Use the authorized NVIDIA configuration in the
[OpenCode setup guide](opencode.md#reproduction). Run one model
experiment at a time. The runners checkpoint completed trials and
pause on provider failures. Their resume commands reject changes to
the pinned configuration or compiler.

```sh
# Continue the frozen controlled run.
python3 benchmarks/llm-devcost/project_maintenance.py \
  --segel /tmp/segel-showcase-compiler --opencode "$(command -v opencode)" \
  --out /tmp/segel-showcase-maintenance.json --resume

# Continue the separate matched maintenance agents.
python3 benchmarks/llm-devcost/project_agent.py \
  --segel /tmp/segel-showcase-compiler --opencode "$(command -v opencode)" \
  --out /tmp/segel-autonomous-frozen.json --resume

# Continue the complete application experiment.
python3 benchmarks/llm-devcost/project_agent.py --scenario application --repeats 2 \
  --segel /tmp/segel-showcase-compiler --opencode "$(command -v opencode)" \
  --out /tmp/segel-application-frozen.json --resume
```

To start a new checkpoint, use a fresh output path and omit `--resume`.
Add `--controls-only` to verify a checkpoint's controls without inference.
For a fresh authoring comparison, run the command below. It interleaves
the frozen and named edit implementations in both languages. Reusing the
same output path resumes completed trials with their original binaries.

```sh
python3 benchmarks/llm-devcost/project_authoring.py \
  --baseline-segel /tmp/segel-showcase-compiler --segel target/release/segel \
  --opencode "$(command -v opencode)" --out /tmp/segel-authoring-screen.json
```

Use `--bundled` and a fresh checkpoint to compare named and bundled
authoring. Both variants use the same compiler binary and failure witness
format in that comparison.

The hosted profile accepts a separate `--reasoning-effort` setting
for both lanes. The program records the setting in the checkpoint
and the OpenCode configuration in each trial. The default-effort
application pair was recorded at `7baa163`.
[NVIDIA model card](https://build.nvidia.com/z-ai/glm-5-3-flash/modelcard) ·
[OpenCode model body settings](https://opencode.ai/docs/models/#options)

```sh
python3 benchmarks/llm-devcost/project_hosted.py \
  --segel /tmp/segel-compressed-native --opencode "$(command -v opencode)" \
  --task signed_center --seed 49231 --numeric-reference --reasoning-effort low \
  --out /tmp/segel-hosted-numeric.json
```

The max-effort pair provides independently validated starting
applications for a tagged-counter format change. In the follow-up,
both lanes open the accepted files in a new agent session and use
the same bounded-stack and batching requirements. The runner
rechecks both seed executables before inference.

```sh
python3 benchmarks/llm-devcost/project_hosted.py \
  --segel /tmp/segel-tails --opencode "$(command -v opencode)" \
  --task tagged_counter --seed 58831 --reasoning-effort low \
  --start-from benchmarks/llm-devcost/results/glm-53-flash-application-loop-max.json \
  --out /tmp/segel-complete-tagged.json
python3 benchmarks/llm-devcost/project_hosted.py \
  --segel /tmp/segel-tails --replay /tmp/segel-complete-tagged.json \
  --stack-kib 512 --out /tmp/segel-complete-tagged-verified.json
```

Use the original candidate compiler to continue from the accepted
maintenance projects. Omitting `--opencode` prepares and independently
validates the restored projects without running a model.

```sh
python3 benchmarks/llm-devcost/project_followup.py \
  --segel /tmp/segel-contextual-result --opencode "$(command -v opencode)" \
  --trace benchmarks/llm-devcost/results/glm-53-flash-project-bundled-first.json \
  --out /tmp/segel-project-followup.json
```

Use `maintenance_summary.py REPORT.json` for balanced and all-recorded
totals, observed token usage, tool actions, and local timings. Hosted
timings include the CLI, with recorded tool time assigned to local work.
The raw reports retain build, linking, and native holdout samples.
The `wait4` values are subprocess observations with wrapper effects.
The autonomous executable oracle records elapsed time and output, and
[separate sustained measurements](maintenance.md#native-execution)
profile the trusted repaired implementations.

Use the current model-facing compiler for the exact network-bias replay.
The reference binary is the earlier loop- and tail-expression-capable
compiler. The archive records its hash. Omit `--reference` and switch
to the signed-center max-effort trace to profile all four executables.

```sh
python3 benchmarks/llm-devcost/project_language_replay.py \
  --segel target/release/segel --reference /tmp/segel-tails \
  --trace benchmarks/llm-devcost/results/glm-53-flash-application-network-context-minimal.json \
  --out /tmp/segel-network-replay.json
taskset -c 0 python3 benchmarks/llm-devcost/project_language_replay.py \
  --segel target/release/segel \
  --trace benchmarks/llm-devcost/results/glm-53-flash-application-loop-max.json \
  --out /tmp/segel-record-profile.json
```

Run a separate hosted comparison with equivalent fixed-record helpers
available in both languages. Its prompt asks both agents to process
batches in caller-owned buffers. Use the same runner with `--replay`
to verify the resulting executables under the sustained stack limit.
Use `--focused-records` to describe the batch reader and prefix writer
directly. Use `--framed-records` to expose the explicit truncated-record
outcome in either language.

```sh
python3 benchmarks/llm-devcost/project_hosted_records.py \
  --segel target/release/segel --opencode "$(command -v opencode)" \
  --task seven_bit_groups --seed 39014 --reasoning-effort low \
  --out /tmp/segel-hosted-records.json
python3 benchmarks/llm-devcost/project_hosted_records.py \
  --segel target/release/segel --replay /tmp/segel-hosted-records.json \
  --stack-kib 512 --out /tmp/segel-hosted-records-verified.json
```

## Generated native executable audit

All 15 successful candidates from the balanced hosted repetition were
rebuilt with a native driver that makes one million data-dependent calls.
The driver checks a checksum independently computed in Python. Each
candidate passed all ten timed runs. The timer starts inside the network
sandbox and includes native process startup. Segel uses the same shared
Cranelift route as the original native holdout.

| Task | Rust source | Rust bodies | Segel source | Segel statements |
| --- | ---: | ---: | ---: | ---: |
| Network bias | 3.39 ms | 3.19 ms | 3.76 ms | — |
| Signed center | 3.25 ms | 4.23 ms | 4.16 ms | 3.96 ms |
| Seven-bit groups | 4.08 ms | 3.88 ms | — | 4.96 ms |
| Tagged counter | 4.63 ms | 4.47 ms | 3.56 ms | — |
| Packed decimal | 2.88 ms | — | 4.27 ms | — |

An empty entry has no validated candidate. The paired executable
results vary by implementation and task. For packed decimal, the
generated shared Cranelift executable was 48% slower than its Rust
source counterpart. The tracee's observed peak RSS ranged from 8 to
12 KiB for the freestanding Segel artifacts and 2,076 to 2,156 KiB for
the Rust artifacts. This captures the launched processes, including
their different runtime startup paths. [Runtime and RSS samples](results/project-generated-runtime-audit.json)

### Packed decimal backend comparison

The same validated Segel candidate was rebuilt with three profiles.
Each executable passed one warm-up and 12 shuffled samples on one
CPU, with one million data-dependent calls per sample and the same
independent checksum. Compilation is a single sandboxed build per
profile. Tracee RSS is a separate probe.

| Profile | Median native run | Build wall time | Executable bytes | Peak tracee RSS |
| --- | ---: | ---: | ---: | ---: |
| Rust source | 1.779 ms | 56.775 ms | 4,530,200 | 2,176 KiB |
| Segel shared Cranelift | 3.425 ms | 13.539 ms | 5,920 | 8 KiB |
| Segel LLVM island rooted at `app::decode` | 1.877 ms | 34.465 ms | 9,120 | 12 KiB |
| Segel whole LLVM | 1.863 ms | 33.101 ms | 9,120 | 8 KiB |

The LLVM profiles recovered most of the gap to Rust on this candidate.
The island took slightly longer to build than whole LLVM in this
small project. Disassembly showed two calls per input in the shared
Cranelift loop and seven overflow branches across the two helpers.
LLVM inlined the helpers, removed the overflow branches from the loop,
and emitted a conditional move for the floor at zero. The experiment
does not isolate the cost of each change. Each profile has only one
build and RSS sample.
[Raw results](results/project-packed-decimal-backends.json)

A masked-integer prototype proved the products and sums safe in the
packed-decimal helper. It reduced the executable's overflow branches
from seven to one and its stripped size from 5,248 to 4,984 bytes.
Shared Cranelift median runtime was 3.522 ms before the pass and
3.554 ms with it, across 18 shuffled runs. Eight builds per variant
had medians of 12.984 ms and 12.992 ms. The LLVM island ran in
1.855 ms. The equivalent stripped Rust executable was 332,792 bytes
and ran in 1.744 ms. The remaining cost of helper calls and code layout
was outside the scope of this test. The prototype stays in the archived
patch. The single RSS observations include process
startup and wrapper effects as described above.
[Prototype patch](results/packed-decimal-masked-overflow.patch) ·
[Raw measurements](results/project-packed-decimal-masked-overflow.json)

```sh
cc -O2 benchmarks/tools/peak-rss.c -o /tmp/segel-e2e-peak-rss
python3 benchmarks/llm-devcost/maintenance_runtime.py \
  --segel /tmp/segel-showcase-compiler --task decimal_record --samples 12 \
  --checkpoint benchmarks/llm-devcost/results/glm-53-flash-project-maintenance-balanced-first.json \
  --generated-segel-profiles shared island llvm --peak-rss /tmp/segel-e2e-peak-rss \
  --out /tmp/segel-decimal-backends.json
```

```sh
cc -std=c23 -O2 -Wall -Wextra benchmarks/tools/peak-rss.c -o /tmp/segel-peak-rss
python3 benchmarks/llm-devcost/maintenance_runtime.py \
  --segel /tmp/segel-showcase-compiler --cpu 8 --samples 10 \
  --peak-rss /tmp/segel-peak-rss \
  --checkpoint benchmarks/llm-devcost/results/glm-53-flash-project-maintenance-balanced-first.json \
  --out /tmp/segel-generated-runtime.json
```
## Typed scratch allocation screen

Qwen2.5-Coder 3B generated an eight-nibble histogram with fallible,
zero-initialized `u16` scratch storage. The Segel compiler was
`4eb8eb8`. Each configuration had one request per language and seed,
with two seeds and alternating lane order. Native validation used
46 independent cases per seed, including empty storage, the exact
1 MiB boundary and an over-limit request. Rust used its ordinary fallible
`Vec` interface. This was one task with three authoring configurations.

| Authoring | Language | Validated | Input tokens | Output tokens | Request wall time |
| --- | --- | ---: | ---: | ---: | ---: |
| Focused reference | Rust | 0/2 | 416 | 331 | 33.51 s |
| Focused reference | Segel | 0/2 | 546 | 434 | 40.56 s |
| Verified example | Rust | 0/2 | 638 | 348 | 32.36 s |
| Verified example | Segel | 0/2 | 712 | 280 | 25.36 s |
| Allocation scaffold | Rust | 0/2 | 430 | 136 | 17.95 s |
| Allocation scaffold | Segel | 0/2 | 424 | 262 | 19.67 s |

Three Segel responses in the full-function lanes attempted Rust-style raw
allocation. The fourth called `core::alloc` as an expression. Both Segel
scaffold responses used the correct allocation form but returned complete
declarations instead of statements. Replaying the declarations directly
still failed to parse. The Rust reference and scaffold responses compared
a `u32` nibble with a `usize` length. Both Rust examples compiled and
failed the all-zero input with one counter. No measured configuration
validated, so cost per validated task is undefined.

Run the screen with a release compiler built from the pinned revision.
Omit the presentation option for the focused reference, or pass
`--example` or `--scaffold` for the other two modes.

```sh
python3 benchmarks/llm-devcost/typed_scratch.py --segel target/release/segel \
  --out /tmp/typed-scratch-reference.json
```

[Runner](typed_scratch.py) · [Reference results](results/qwen3b-typed-scratch-reference.json) ·
[Example results](results/qwen3b-typed-scratch-example.json) ·
[Scaffold results](results/qwen3b-typed-scratch-scaffold.json) ·
[Declaration replay](results/qwen3b-typed-scratch-scaffold-replay.json)

A subsequent replay isolated the nibble computation and the comparison
with a `usize` limit from the scaffold responses. The original compiler
rejected the comparison. Checking and native validation passed after
adding lossless comparison widening. The probe supplied the input types
and extracted only those statements, so it establishes compatibility for
that fragment. It leaves full-task completion and inference costs
unmeasured. [Comparison replay](results/typed-scratch-comparison-replay.json)

## Scoped slice authoring screen

Qwen2.5-Coder 3B received two fixed-buffer tasks with matching Rust and
Segel slice guidance, over two seeds and one request per trial. Both trusted
controls passed 69 independent test cases per task. Neither language
validated any of its four model responses. Both languages ignored the
suggested named window in every response. All four Segel responses used
Rust's `(0..=6).contains(&y)` guard and failed parsing. Rust compiled both
suffix sums, but they counted parity in the original array. Its tail updates
failed because they wrote through an immutable array binding.

| Lane | Validated | Reported input tokens | Output tokens | Request elapsed |
| --- | ---: | ---: | ---: | ---: |
| Rust | 0/4 | 694 | 502 | 38.78 s |
| Segel | 0/4 | 822 | 486 | 36.66 s |

The first Rust request included a 3.42-second model load. These totals
describe attempted tasks with no validated result. The screen measured
initial adoption and did not isolate the cost of working inside a view.
[Runner](scoped_slices.py) · [Raw results](results/qwen3b-scoped-slices-source.json)

The follow-up supplied the bounds guard and scoped view to both languages.
The prompt asked for only statements at a marked insertion point.
Rust validated one tail update. All four Segel responses repeated the full
function, which the statements-only harness rejected. Rust also repeated
the declaration on both suffix-sum trials.

| Scaffold lane | Validated | Reported input tokens | Output tokens | Request elapsed |
| --- | ---: | ---: | ---: | ---: |
| Rust | 1/4 | 682 | 328 | 29.28 s |
| Segel | 0/4 | 856 | 498 | 44.85 s |

[Scaffold results](results/qwen3b-scoped-slices-scaffold.json)

On replay as full declarations, both Rust suffix sums validated unchanged.
The original Segel compiler rejected all four declarations at `.len()`.
After adding that length spelling and final expressions in tail-position
`with` blocks, both Segel suffix sums passed the same independent checks.
The two tail updates still failed on additional syntax or an undefined
`window`. Replay measures compiler compatibility with fixed outputs.
[Before replay](results/qwen3b-scoped-slices-declarations-before.json) ·
[After replay](results/qwen3b-scoped-slices-declarations-after.json)

The next fresh block let both lanes submit a full declaration or a statement
fragment. All eight responses submitted declarations and reached the
320-token output limit. Rust passed both suffix sums. Segel passed one suffix
sum and one tail update. One Segel rejection used a `let` slice binding,
and the other referenced an undefined `window`. Both Rust tail updates
compiled and failed the independent oracle.

| Flexible lane | Validated | Reported input tokens | Output tokens | Request elapsed |
| --- | ---: | ---: | ---: | ---: |
| Rust | 2/4 | 682 | 1,280 | 84.67 s |
| Segel | 2/4 | 856 | 1,280 | 89.78 s |

The flexible screen used `e57d745` and measured two tasks with repeated
seeds. Both the compiler and the accepted response formats changed since
the strict scaffold screen, so the comparison does not isolate their effects.
[Flexible results](results/qwen3b-scoped-slices-flexible.json)

After adding lexical `let` slice bindings, the previously rejected Segel
suffix sum passed unchanged. The same four submitted Segel declarations
then validated in 3/4 cases. The other Segel rejection still referenced an
undefined `window`. The Rust replay stayed at 2/4. This measures
compatibility with already generated code.
[Named-slice replay](results/qwen3b-scoped-slices-named-replay.json)

```sh
python3 benchmarks/llm-devcost/scoped_slices.py --scaffold-or-declaration \
  --segel /path/to/segel --out /tmp/scoped-slices.json
python3 benchmarks/llm-devcost/scoped_slices.py --replay-declarations \
  benchmarks/llm-devcost/results/qwen3b-scoped-slices-flexible.json \
  --segel /path/to/segel --out /tmp/scoped-slice-replay.json
```
