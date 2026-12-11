# Source authoring pairs

These source pairs implement the same operations with equivalent result checks.
The benchmark counts ordinary tokens in complete files across three pinned
vocabularies. The figures describe authored source size.

| Equivalent forms | o200k_base | cl100k_base | Qwen3-4B |
| --- | ---: | ---: | ---: |
| Histogram with explicit indexing and initialization | 126 | 126 | 128 |
| Histogram with direct iteration, repeat initialization, and equality | 98 | 98 | 101 |
| Sum with an explicit range-index cast | 77 | 77 | 82 |
| Sum with an inferred range-index type | 74 | 74 | 78 |
| Frame decoder with explicit matches for each error | 417 | 417 | 445 |
| Frame decoder with `?` propagation | 300 | 300 | 325 |

Verify the examples through the reference evaluator and native builds. The
tokenizer script uses `tiktoken==0.12.0` and `tokenizers==0.22.1`, plus the
pinned Qwen3-4B vocabulary described in the
[tokenizer study](../../design/experiments/tokenizer-study.md).

```sh
python3 benchmarks/authoring/token_counts.py /path/to/qwen3-4b-tokenizer.json
```

[Source forms and methodology](../../design/experiments/surface-study.md) ·
[Model generation measurements](../llm-devcost/README.md)
