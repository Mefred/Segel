# Source authoring pairs

The two histogram programs implement the same operation and verify the same result. Both pass the reference evaluator and optimized and unoptimized native tests.

| Form | Bytes | o200k_base | cl100k_base | Qwen3-4B |
| --- | ---: | ---: | ---: | ---: |
| Explicit indexing, initialization and comparison | 277 | 126 | 126 | 128 |
| Direct iteration, repeat, inferred length and equality | 242 | 98 | 98 | 101 |

The forms together save 21.1–22.2% of authored source tokens in this fixture. The measurements use ordinary source text and cover neither generated attempts nor runtime performance. Tokenizers and Qwen input are pinned as in the [original study](../../design/experiments/surface-study.md).

```sh
python3 benchmarks/authoring/token_counts.py /tmp/segel-qwen3-4b-tokenizer.json
```

In the paired sum programs, inferring the range index from the `square(i32)` call removes one cast. Counts fell from 77/77/82 to 74/74/78 across the same vocabularies. A bound anchored by an explicit integer type, an argument type, or a typed local stays concrete. The inference experiment measures authored syntax only.

The frame decoder uses `Result<u32, FrameError>` and nested payloadless errors. Dotted contextual construction and omitted parentheses save 17 tokens in each vocabulary, from 220/220/228 to 203/203/211. Both programs check successful decoding, truncation and an invalid tag.

The [executable frame example](../../examples/frame.sg) propagates a failed byte read with `?`. Its explicit counterpart matches each read, saves the successful value and returns the same error on failure. The complete programs use 300/300/325 tokens with propagation and 417/417/445 with explicit matching. This fixture measures a 27.0–28.1% reduction in authored tokens. Both forms exercise the same four successful and failing inputs in the reference and native profiles.
