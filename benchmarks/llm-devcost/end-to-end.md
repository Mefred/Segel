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

The archived resume contains 33 trials. The table uses the eight
balanced blocks. The raw report also retains the lone completed trial
in the ninth block. The earlier signed-center Rust-body timeout remains
in the balanced totals. [Resumed checkpoint](results/glm-53-flash-project-maintenance-resumed.json)

| Workflow | Validated | Total elapsed | Elapsed per validated task |
| --- | ---: | ---: | ---: |
| Rust source | 7 / 8 | 317.98 s | 45.43 s |
| Rust bodies | 5 / 8 | 402.04 s | 80.41 s |
| Segel source | 7 / 8 | 465.63 s | 66.52 s |
| Segel statements and persistent IR | 5 / 8 | 477.96 s | 95.59 s |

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

## Reproduce and resume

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
