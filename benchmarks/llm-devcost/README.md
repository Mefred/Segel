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
