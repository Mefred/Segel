# Hosted stream authoring

Two maintenance tasks change one named stream function to lowercase uppercase
ASCII or mask decimal digits. The source and project-session lanes use the
same task prompt and hosted caller. Each native holdout checks empty input,
all byte values, and data spanning multiple read buffers.

The harness supports full-body and expression-slot prompts. In expression
mode, a trusted scaffold supplies iteration and the model supplies the
Boolean guard and replacement expression. The project-session lane validates
the transaction and probes a bounded 63-byte transfer before building.

| Latest expression-slot comparison | Source | Project session |
| --- | ---: | ---: |
| Validated trials | 3 / 4 | 3 / 4 |
| Reported input tokens | 761 | 761 |
| Reported output tokens | 210 | 210 |
| Total elapsed time | 24.69 s | 18.86 s |

Qwen2.5-Coder 1.5B and Granite Code 3.5B ran locally. The elapsed time
includes requests, edits, builds, and validation wherever reached. This
small comparison measures repair behavior with the same visible context.
[Raw byte-literal and expression-slot trial data](byte-literals.json)

```sh
cargo build --release --locked -p segel
python3 benchmarks/streams/author.py --segel target/release/segel \
  --models qwen2.5-coder:1.5b granite-code:3b --expressions --byte-literals \
  --output /tmp/segel-stream-authoring.json
```

Provision the model names on the local Ollama endpoint before running.
[Hosted stream runtime](../README.md) · [OpenCode model experiments](../../llm-devcost/README.md)
