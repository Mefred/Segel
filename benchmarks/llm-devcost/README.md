# Local LLM dev-cost harness (scaffold)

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
