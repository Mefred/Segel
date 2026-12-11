# Local LLM development cost

Hosted controlled generation and separate file-editing and semantic agent
pilots are documented in [OpenCode experiments](opencode.md).

Automates a small local-model Segel coding loop via Ollama's HTTP API:

`prompt -> generate -> segel check/build/run -> repair -> validate`

It records **only observable** metrics:
- Ollama response fields (`eval_count`, `prompt_eval_count`, durations when present)
- wall-clock timings
- exit codes/stdout/stderr
- attempts until validation pass/fail

No paid APIs. No invented token/cost numbers.

## Run

```bash
ollama serve                    # local server
ollama pull qwen2.5-coder:3b    # example small coding model
python3 benchmarks/llm-devcost/run.py \
  --model qwen2.5-coder:3b \
  --segel ./target/release/segel \
  --out /tmp/segel-llm-devcost.json
```

Outputs JSON with per-task attempts and a summary. Use this for controlled
before/after comparisons (same model, options, tasks, machine).

## Matched scalar development workflows

`matched.py` pairs the same specification and deterministic test inputs
across Segel source editing, Segel revisioned body edits with interpreted
checks, Rust, C, C++, Zig, and Goose. The model repairs against 16 development cases.
Successful candidates then build and run a native executable against a
different held-out set. A held-out failure is recorded without feeding it
back into the repair loop. Rust enables overflow checks. The C-family lanes
use UBSan, so their compiler and executable costs include that runtime.
Zig uses `ReleaseSafe`. Native candidates build and run in Bubblewrap with
local toolchains and fresh caches. Each selected lane first passes a trusted
control using the same driver. The runner checkpoints each completed trial
with the prompt, response, observed token counts, compiler and run timings,
and held-out result. The initial pilot ran the two Segel lanes and Rust.

```sh
python3 benchmarks/llm-devcost/matched.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse HEAD)" --model qwen2.5-coder:3b \
  --workflow segel-source segel-session rust c cpp zig goose --context focused \
  --tasks 5 --trials 2 --attempts 2 --threads 8 --timeout 90 \
  --out /tmp/segel-matched.json
```

The initial full-reference run used Qwen2.5-Coder 3B on clamped addition
and Euclidean remainder, with two repetitions per workflow and a limit of
three attempts per trial. It measured the compiler binary at
`9d69991` plus the freestanding bulk-runtime fix. The complete prompt,
outputs, validation failures, observed Ollama token counters, and timings
are available in the [raw results](results/qwen25-coder-3b-full.json).

| Workflow | Passed / trials | Attempts | Input tokens | Output tokens | Total wall time (s) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Segel source | 0 / 4 | 12 | 8,038 | 1,042 | 197.38 |
| Segel session | 0 / 4 | 12 | 7,888 | 720 | 165.87 |
| Rust | 4 / 4 | 8 | 1,700 | 1,418 | 166.61 |

Rust cost 41.65 seconds per validated task including failed attempts. No
successful-task cost can be computed for the two Segel workflows in this
run. Segel attempts frequently failed at syntax validation before the
interpreter or native validation. This pilot measures the combination of
one model, its pretrained familiarity, the prompt, and the available
tooling on two scalar tasks.

The focused-reference mode keeps the model, cases and attempt budget fixed
while using a short, unrelated example of the requested function shape.
The runner supports repeated trials and retains subprocess CPU and wait4
RSS data. The wait4 values can include the parent's memory floor. A token
count is recorded only when Ollama reports it. Observable thinking text
has a separate character count rather than an inferred reasoning-token
count.

The focused-reference follow-up used the same two tasks and two seeds,
with the same compiler and model. Each Segel lane again passed 0 of 4 trials.
Source editing consumed 3,358 input tokens and 738 output tokens in 93.93
seconds. Session editing consumed 2,761 input tokens and 548 output tokens
in 75.88 seconds. Shortening the reference reduced prompt work, while
missing semicolons, reserved identifiers and Rust-style expressions still
blocked validation. [Focused results](results/qwen25-coder-3b-focused.json).

## Five tasks across seven workflows

Qwen2.5-Coder 3B ran two seeded trials per task with two attempts per
trial. Each lane used the same five scalar tasks and the same 16
development cases per task. The native held-out sets each contained
35 or 36 distinct inputs from outside the development set. All seven
trusted controls passed before generation.

| Workflow | Passed / trials | Attempts | Input tokens | Output tokens | Total wall (s) | Wall per validated task (s) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Segel source | 0 / 10 | 20 | 5,200 | 1,324 | 156.75 | — |
| Segel session | 0 / 10 | 20 | 4,448 | 1,139 | 139.56 | — |
| Rust | 7 / 10 | 13 | 1,858 | 1,731 | 142.77 | 20.40 |
| C | 5 / 10 | 16 | 2,684 | 2,671 | 222.02 | 44.40 |
| C++ | 5 / 10 | 16 | 2,684 | 2,671 | 212.41 | 42.48 |
| Zig | 2 / 10 | 19 | 3,889 | 4,297 | 565.61 | 282.81 |
| Goose | 0 / 10 | 20 | 3,500 | 1,464 | 153.23 | — |

Wall per validated task divides the total, including failures and repairs,
by the number of passes. Both Segel lanes failed at source validation in
all 20 attempts. The outputs included missing semicolons, reserved
identifiers, and expressions from other languages. The session path
therefore never reached interpreted repair in this run. Goose reached
native development validation six times and failed those cases.

The experiment used Segel `6444ce3`, the harness at `7ed8887`, and local
Ollama 0.24.0 with eight CPU threads, no GPU, and temperature 0.15.
Native builds used cold sandbox caches, which contributed about 201 s
to Zig's lane outside generation. Other development and benchmark
processes shared the host during the run. The model started with
different familiarity across languages. These trials measure the
selected prompts and tools on small scalar tasks. They give no
estimate for LLM-assisted application maintenance.
[Raw controls, prompts, responses, and validation costs](results/qwen25-coder-3b-five-tasks.json).

## Verified examples and JSON envelopes

The follow-up held the five task specifications, two seeds, two-attempt
budget, interpreter validation and native holdout fixed. It ran the focused
body baseline again, a body prompt with a verified mutation and loop
example, and the same JSON-envelope prompt with masking disabled or
enabled. The compiler was rebuilt from `98d2c2a`. All trusted controls
passed. Times include all failed attempts. Other work shared the host.

| Workflow | Accepted envelopes / attempts | Checked bodies | Passed trials / 10 | Input / output tokens | Total wall (s) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Focused body | — | 0 | 0 | 4,448 / 1,139 | 196.27 |
| Verified example | — | 2 | 0 | 5,662 / 986 | 193.18 |
| JSON prompt | 0 / 20 | 0 | 0 | 5,820 / 1,196 | 190.24 |
| JSON Schema | 20 / 20 | 2 | 0 | 5,924 / 1,077 | 237.89 |

The unmasked envelope lane returned Markdown and object-like fragments
where a JSON string was expected. All four accepted bodies solved the
centered-distance task incorrectly. The interpreter reported actual negative
distances and selection of the farther multiple. No generated candidate
reached the native holdout. The focused baseline reproduced its earlier
token counts exactly, with wall time increasing from 139.56 to 196.27 seconds.
No per-success cost is defined in this run.
[Failure analysis](failure-audit.md). [Raw follow-up](results/qwen25-coder-3b-reliability.json).

```sh
python3 benchmarks/llm-devcost/matched.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse HEAD)" --model qwen2.5-coder:3b \
  --workflow segel-session segel-examples segel-envelope segel-schema \
  --context focused --tasks 5 --trials 2 --attempts 2 --threads 8 --timeout 90 \
  --out /tmp/segel-reliability.json
```

## Grammar-constrained scalar bodies

llama.cpp `b13171` loaded the same cached Qwen2.5-Coder 3B GGUF
(`4a188102020e9c9530b687fd6400f775c45e90a0d7baafe65bd0a36963fbb7ba`).
Both lanes used its chat template, six CPU threads, 4,096 context tokens,
the verified example prompt, and a 384-token output cap. The grammar lane
enabled a restricted Segel body grammar. The pair used three tasks, two
seeds and two attempts. Both development and holdout validation were the
same as in the envelope study.

| Decoder | Checked bodies / attempts | Timeouts | Passed trials / 6 | Observed input / output tokens | Total wall (s) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Unconstrained | 7 / 12 | 0 | 0 | 3,505 / 636 | 233.87 |
| Scalar grammar | 8 / 12 | 2 | 0 | 2,773 / 1,050 | 415.27 |

The reported token sums exclude timed-out requests because the client did
not receive counters. Their wall time is included. In the clamped-sum
task, the grammar still admitted `if` as an identifier in expression
position, leading to long incomplete outputs. Both lanes shared the
host with Ollama and compiler tests, so the timing difference cannot be
attributed solely to grammar masking. The gap in successful tasks is
zero and the additional cost argues against using this grammar as a
default. [Raw paired results](results/qwen25-coder-3b-llama-grammar.json).

Start `llama-server` on a loopback port with the local model file,
`--threads 6 --threads-batch 6 --ctx-size 4096 --parallel 1 --n-gpu-layers 0`.
Use `matched.py` with `--workflow segel-llama segel-grammar --llama-url
http://127.0.0.1:11441 --tasks 3 --trials 2 --attempts 2 --threads 6 --timeout 90`.
The exact grammar and formatted prompts are stored in the report.

## VM instruction maintenance

The maintenance task supplies the wordcode VM's dispatch and register update.
The model writes only the value computation for an added opcode that
replaces one byte of the destination register. Each candidate faces 16
development cases and 35 held-out native cases. The driver assembles and
executes complete guest programs and checks the result, the memory write,
and two neighboring sentinels. The Rust driver implements the same guest
instructions exercised by these tests. Segel uses the existing VM.
The trusted implementation passed every case in Rust and in all tested
Segel native profiles, including mixing LLVM for the new computation.

The compared lanes are whole-function source with native feedback,
revisioned Segel body edits with interpreter feedback, and whole-function
Rust with native feedback. Both Qwen2.5-Coder 3B experiments used two
seeds and two attempts, with a 128-token cap. The second run added one
input/output example excluded from both test partitions. The scalar IR
development checks in the Segel session validate the helper. Its native
holdout also validates instruction decoding and memory behavior.

| Model workflow | Original passed / 2 | Original input / output tokens | Example passed / 2 | Example input / output tokens |
| --- | ---: | ---: | ---: | ---: |
| Segel source | 0 | 1,240 / 285 | 0 | 1,386 / 312 |
| Segel session | 0 | 1,094 / 188 | 0 | 1,211 / 188 |
| Rust | 0 | 1,257 / 459 | 0 | 1,394 / 512 |

Session candidates repeatedly replaced the low byte instead of the high
byte. Rust also selected the wrong byte and sometimes exhausted the
output budget. The example did not move a candidate through development
validation. Cost per success is undefined. Both runs retain all outcomes,
including time and the isolated native controls.
[Original trials](results/qwen25-coder-3b-vm.json).
[Example trials](results/qwen25-coder-3b-vm-example.json).

```sh
python3 benchmarks/llm-devcost/matched.py --corpus vm \
  --segel target/release/segel --compiler-revision "$(git rev-parse HEAD)" \
  --workflow segel-source segel-session rust --context focused --named-body \
  --model qwen2.5-coder:3b --trials 2 --attempts 2 --threads 8 \
  --max-output 128 --timeout 45 --out /tmp/segel-vm-task.json
```

Add `--vm-example` to reproduce the second prompt. This is one maintenance
task with a trusted integration scaffold. It tests the edited code in a
VM but supplies the rest of the implementation.

## Packed-record evaluation tasks

The `records` corpus adds eight matched tasks covering bounded ranges,
polynomial updates, variable-length integers, signed sensor deltas,
modular timestamps, mixed-endian records, opcode dispatch, and
run-length accounting. It uses the existing two-integer harness so
the same visible checks, repair budgets, and native holdouts can be run
through Rust and Segel. Each independently seeded task has 53 distinct
input pairs, with curated edge cases and 37 held-out pairs. The model
sees the specification before its first attempt. The harness retains
the corpora and failure evidence locally. These evaluation tasks are
excluded from the training corpus.

```sh
python3 benchmarks/llm-devcost/matched.py --segel target/release/segel \
  --opencode "$(command -v opencode)" --context focused --named-body \
  --compact-feedback --workflow rust segel-session segel-statements \
  --corpus records --tasks 8 --trials 1 --attempts 2 --timeout 80 \
  --seed 652489 --out /tmp/packed-records.json
```
