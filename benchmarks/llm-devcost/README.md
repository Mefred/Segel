# Local LLM development cost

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
