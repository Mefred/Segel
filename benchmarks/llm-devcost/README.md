# Model development cost

The benchmark compares how much work a model and its tools perform before
producing a validated executable. Controlled generation and autonomous
agent development use separate harnesses. OpenCode supports hosted runs,
and Ollama and llama.cpp support local comparisons.

## Matched workflows

[`matched.py`](matched.py) uses common task specifications and an independent
oracle for Segel source, revisioned body edits, statement-only transport,
and conventional-language controls. Segel session lanes test development
cases in IR. Successful candidates face a disjoint native holdout.
The runner checkpoints prompts, reported usage, diagnostics, tool timings,
repairs, and provider failures. Toolchain mounts and execution limits isolate
candidate builds and programs.

| Corpus | What it tests |
| --- | --- |
| `scalar` | Five integer and control-flow tasks |
| `records` | Eight packed-word tasks, including bounds, mixed endianness, variable-length integers, and checksums |
| `vm` | A byte-splice instruction edit verified by a guest program and final memory state |

The scalar and packed-record tasks use 16 development cases per trial.
Packed records have 53 distinct cases per task, including boundary
cases and 37 holdouts. The VM task has its own project harness.
[Task oracles](packed_records.py) · [VM oracle](vm_maintenance.py)

## Multi-module maintenance

The [binary decoder study](maintenance.md) compares repeated validation
in persistent Segel sessions with fresh and incremental Rust builds. It
also includes a resumable hosted comparison and a walkthrough from
context discovery to an independently validated executable.

## OpenCode results

| Matched comparison | Validated | Reported reasoning tokens | Total wall time |
| --- | ---: | ---: | ---: |
| Rust source, body-prompt ablation | 5 / 5 | 936 | 21.73 s |
| Segel focused named body, body-prompt ablation | 5 / 5 | 2,266 | 55.17 s |
| Segel focused named body, statement experiment | 10 / 10 | 4,303 | 77.18 s |
| Segel statement-only, statement experiment | 10 / 10 | 3,672 | 66.80 s |

The rows are paired within their named experiments. The body-prompt
ablation stopped on a repair timeout after 20 total trials across four
lanes. The repeated statement experiment used a separate holdout seed.
The model was GLM-5.3-Flash through OpenCode. The packed-record pilot
is incomplete, so it has no matched aggregate.
[Body-prompt results](results/glm-53-flash-body-ablation.json) ·
[Statement results](results/glm-53-flash-statement-repeat.json) ·
[Full methodology and provider limits](opencode.md)

In the project MCP pilot, the model used four calls to inspect, edit,
test, and build a binary decoder across two modules. Its executable
passed all 51 independent held-out records. This was scoped maintenance
on provided infrastructure. [Tool trace and holdout](results/glm-53-flash-mcp-project-validated.json)

## Run the benchmark

Configure the provider as described in [OpenCode setup](opencode.md#reproduction).
Add `--controls-only` to verify the selected compilers and oracle without invoking
the model. Use `--corpus records --tasks 8` for the packed-record set.

```sh
python3 benchmarks/llm-devcost/matched.py --segel target/release/segel \
  --opencode "$(command -v opencode)" --opencode-model nvidia/z-ai/glm-5.3-flash \
  --context focused --named-body --compact-feedback \
  --workflow rust segel-session segel-statements --trials 2 --attempts 2 \
  --out /tmp/segel-matched.json
```

[Local failure analysis](failure-audit.md) · [Raw reports](results/) ·
[Verified dataset](corpus/README.md)

## Record body screen

At `9776ad7` the installed Qwen 2.5 Coder 3B model attempted the first
five packed record tasks once per language with one repair allowed.
Each task has 16 development and 37 held-out cases. The
[raw results](results/records-9776ad7.json) include prompts, model
digest, counters, timings, build flags and failures. The model ran on
eight CPU threads, seed 1729, temperature 0.15, 384 output token cap.
The model server was freshly started. Cache reuse was uncontrolled.
Other local compiler work overlapped the run. The first Rust attempt
includes model loading. Wall times cannot rank the workflows.

| Workflow | Solved | Attempts | Prompt tokens reported | Output tokens | Total seconds |
| --- | ---: | ---: | ---: | ---: | ---: |
| Segel terse | 0/5 | 10 | 2,277 | 749 | 80.96 |
| Rust body | 0/5 | 10 | 2,581 | 667 | 92.14 |

All attempts failed before held-out testing. None timed out. The strict
body harness prepended a declaration even when the response included
one. This affected all ten Segel and seven Rust outputs. In a
[post-hoc replay](results/records-9776ad7-replay.json) removing exactly
one matching header before wrapping, nine Segel and five Rust attempts
compiled. Only the first Segel segment-window answer passed all cases.
Repairs still reflect the original failures. This small screen establishes
neither a cost per success nor a general language advantage. The tasks
exercise integer logic and editing, not collection APIs.

For reproduction use a release Segel build with LLVM enabled at `9776ad7`,
the installed model on a loopback Ollama server and Linux bubblewrap.
The replay checks the original compiler hash.

```sh
python3 benchmarks/llm-devcost/matched.py --segel target/release/segel \
  --compiler-revision 9776ad7 --model qwen2.5-coder:3b \
  --base-url http://127.0.0.1:11439 --workflow segel-terse rust-body \
  --corpus records --context focused --tasks 5 --trials 1 --attempts 2 \
  --threads 8 --timeout 90 --out /tmp/records.json
python3 benchmarks/llm-devcost/replay_headers.py /tmp/records.json target/release/segel
```

## Matched vector maintenance at d926fad

The [harness](vector_tasks.py) asks Qwen2.5-Coder 3B for two short
append loops in each language. It supplies the signature, initial
binding, example push syntax and return, accepting a fragment or a
complete function. Each task runs once for each of two seeds with
alternating language order and no repairs. A Python oracle checks length
and every element including a preserved sentinel across 18 combinations
of seed value and count. Positive and empty-body negative controls
ran in Linux bubblewrap before generation. Segel uses shared Cranelift
and includes the vector library in the compilation unit. Rust uses
optimized rustc with overflow checks and standard Vec. The prompt assumes
enough memory. Only Segel reports allocation failure through the returned
collection. Allocation failure is tested separately in compiler tests.

[Original results](results/vector-d926fad.json) preserve the prompts,
model digest, compiler and library hashes, CPU and tool versions, code,
diagnostics, flags, counters and timings. The loopback server started
fresh. Cache reuse was uncontrolled. The first Segel response includes
model loading. The model ran on eight CPU threads at temperature 0.15,
with a 256-token output limit and 90-second timeout. No request timed out.

Rust passed 4/4 and Segel passed 0/4. Both seeds produced the same loop
per language and task. All four Segel responses omitted reassignment of
the consumed vector even with a correct example in the prompt. The
compiler rejected the discarded owner with S0115 before execution.
This is evidence of one specific API mismatch in a small scaffolded
sample. It does not estimate general development cost.

```sh
OLLAMA_HOST=127.0.0.1:11439 OLLAMA_NO_CLOUD=1 ollama serve
# In a second shell with qwen2.5-coder:3b already installed
python3 benchmarks/llm-devcost/vector_tasks.py --segel target/release/segel --out /tmp/vector.json
```

### Replaying the vector submissions

The original four Segel generations used 710 reported prompt tokens and
148 output tokens. Rust used 678 and 118. With explicit `mut self`
declarations on the vector methods, [replaying the same eight submissions](results/vector-d926fad-replay.json)
passed 4/4 per language. The replay changes the compiler and supplied
library, preserves every generated fragment, verifies the original
driver hash and runs the same native checks. This is a post-hoc repair
of a language and library mismatch observed in these examples. No new
generation or independent success-rate estimate is implied.

```sh
python3 benchmarks/llm-devcost/replay_vectors.py benchmarks/llm-devcost/results/vector-d926fad.json target/release/segel /tmp/vector-replay.json
```

## Fresh borrowed-slice tasks at ebe166d

After the updating receiver change, [two new tasks](vector_streams.py)
asked for statements that append to a supplied collection. One keeps
the first sample of each consecutive run. The other records positive
differences between adjacent samples. Each prompt included loop, indexing
and push syntax. Neither prompt included the hidden initial element (91).
Each native executable checks the whole result for 12 inputs, including
empty input and a run beginning with 91. Python grouping and adjacent
pairs supply the expected values. Correct controls passed. Controls
writing 99 at every append preserved lengths and failed at the first
nonempty expected suffix.

| Language | Runs passed | Rises passed | Prompt / output tokens | Generation s | Build ms | Validation ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Segel | 0/2 | 2/2 | 706 / 189 | 24.25 | 70.77 | 11.81 |
| Rust | 1/2 | 0/2 | 690 / 175 | 21.71 | 316.68 | 24.12 |

[Raw one-shot trials and controls](results/vector-streams-ebe166d.json)
include all eight completions. Segel's two run filters assumed a
Rust-style last-element API or indexing a vector directly. Both failed
to compile. One Rust filter compared against the prior output and
omitted the first sample when it matched 91. Both Rust rises submissions
subtracted one from a zero length and panicked with overflow checks.
The two correct Segel rises loops were identical.

Totals include failed attempts and exclude controls. Validation ran for
two Segel and four Rust builds. The sums of generation, build and validation
times were 24.33 s and 22.05 s respectively. This includes sandbox startup.
The first Segel generation includes model loading. Cache reuse was
uncontrolled. Build totals include two early Segel rejections. Repeated
solutions, a single small model and two tasks give little evidence about
general success rates, compilation speed or relative development cost.

The runner used Qwen2.5-Coder 3B through Ollama 0.24.0 on an Intel Core
Ultra 5 125H, eight CPU threads, temperature 0.15, seeds 29117 and 29118,
alternating order and a 256-token limit. All requests completed within
90 seconds without repair. Both toolchains used the preceding vector
study's isolation, compilation and sufficient-memory assumptions.
Reproduce with the loopback server above and this checkout. Add
`--controls-only` to run without the model.

```sh
python3 benchmarks/llm-devcost/vector_streams.py --segel target/release/segel --out /tmp/vector-streams.json
```
