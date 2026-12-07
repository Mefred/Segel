# Tokenizer pilot

Six hand-authored Segel snapshots cover sum, search, enum matching, exclusive updates, I/O with an explicit capability, and a checked contract. Offside converts block braces to colons and indentation and drops statement semicolons. Abbreviated substitutes designated whole keyword tokens. The variants preserve identifiers and corresponding semantic constructs. These are source rendering controls. Neither a Segel compiler nor an offside parser was built, and no model generations were run.

| Rendering | UTF-8 bytes | OpenAI o200k_base | OpenAI cl100k_base | Qwen3-4B |
| --- | ---: | ---: | ---: | ---: |
| Canonical braces | 1,336 | 376 | 374 | 381 |
| Offside control | 1,209 | 343 | 341 | 348 |
| Abbreviated keywords | 1,236 | 376 | 374 | 381 |

Offside saved 33 tokens in each encoding, or 8.7–8.8%. Abbreviation saved 100 bytes and zero tokens. The largest offside gains came from nested match and I/O code. This small, purpose-built corpus cannot estimate prompt size, actual generation or repair outcomes. Test full generation and semantic edits before reconsidering syntax. The I/O example uses the selected hosted signatures and has no executed conformance result.

## Reproduce

Use Python 3.14.8 with `tiktoken==0.12.0` and `tokenizers==0.22.1`. Run from the repository root. The Qwen file hash is pinned in the script. OpenAI vocabularies are fetched and integrity-checked by tiktoken on first use. Counts include final LF and exclude chat templates, code fences, and special tokens.

```sh
curl -fL 'https://huggingface.co/Qwen/Qwen3-4B/resolve/8136a03248eac0530d0f630f9a4e21810f9137de/tokenizer.json' -o /tmp/segel-qwen3-4b-tokenizer.json
python3 design/experiments/count_tokens.py /tmp/segel-qwen3-4b-tokenizer.json
```

[Corpus](token_corpus.json), [measurement script](count_tokens.py), [raw counts](token_counts.csv), [tiktoken](https://github.com/openai/tiktoken/tree/0.12.0), [Qwen revision](https://huggingface.co/Qwen/Qwen3-4B/tree/8136a03248eac0530d0f630f9a4e21810f9137de).
