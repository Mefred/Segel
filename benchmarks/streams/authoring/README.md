# Model repair of a hosted stream filter

Two tasks replace a single known function in the stream project. They either lowercase uppercase ASCII or mask decimal digits while preserving all other bytes. The strong source lane locates that same function on disk and uses the same focused prompt as the project-session lane. Both lanes use the same hosted caller and validate native output on empty data, all 256 byte values, and a reversed byte sequence spanning multiple read buffers. A build or failed oracle provides one repair attempt.

The full-body lanes request a braced body in a JSON field. The normalization follow-up also accepts a full function with the exact original header. The expression lanes keep the loop scaffold and ask for a Boolean guard and a byte replacement expression. The session expression lane validates its edit and runs a bounded reference probe with 63-byte transfer chunks before a native build. The final variant adds printable byte-literal guidance on a compiler that supports the spelling.

| Variant | Native successes per lane | Input tokens per lane | Output tokens per lane | Source total wall (s) | Session total wall (s) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Full function body | 0 / 4 | 1,824 | 616 | 62.693 | 58.653 |
| Accept exact source header | 0 / 4 | 1,754 | 555 | 58.924 | 51.296 |
| Two typed expression slots | 2 / 4 | 791 | 237 | 25.553 | 21.369 |
| Expression slots with byte-literal guidance | 3 / 4 | 761 | 210 | 24.685 | 18.855 |

Qwen2.5-Coder 1.5B Q4_K_M and Granite Code 3.5B Q4_0 ran locally on Ollama 0.24.0 with temperature zero, seed 83471, 4,096 context tokens, a 380-token output limit, eight CPU threads and zero GPU layers. Lane order was seeded and interleaved within each model/task pair. The timer includes context acquisition, model requests, edits, probes, builds, and oracle checks wherever reached. Token counts come from Ollama. Separate reasoning tokens and actual inference compute were unavailable. Provisioning and the model warm-up are outside the timers. This small pilot leaves cache and run-order effects in the provider timing.

Gemma 3 1B provisioning returned a registry error requiring a newer Ollama version. It was outside the measured runs.

Both lanes used the same number of tokens and reached the same success count in each paired variant. Breaking the task into typed expressions made it easier for these models to produce executable changes. In the final variant neither successful model needed a byte literal in its output, so the improvement cannot be attributed to the syntax. The strict body envelope rejected repeated whole-function answers. Extracting a matching function header admitted more candidates, whose behavior still failed. The session gains here are checked transactions and targeted diagnostics. The observed wall-time deltas are insufficient to establish an inference-cost advantage.

A successful session expression trial uses three machine interactions. Its initial selection used 85 request bytes and 356 response bytes. For the Qwen lowercase result, the edit used 423 / 54 bytes and the probe used 983 / 1,085 bytes. The model saw the typed slots and task instructions, while the harness consumed these payloads.

The reports preserve prompts, responses, retries and first failures. The expression smoke run captured a source diagnostic with a path prefix. The reported expression comparison strips source diagnostic paths and uses the same concise compiler message in both lanes. Reproduction uses the compiler hashes in the reports. [Full bodies](full-body.json), [normalized bodies](full-body-normalized.json), [expression smoke run](expression-smoke.json), [matched expressions](expressions.json), [byte-literal guidance](byte-literals.json).

```sh
python3 benchmarks/streams/author.py --segel target/release/segel \
  --models qwen2.5-coder:1.5b granite-code:3b --expressions --byte-literals \
  --output /tmp/segel-stream-authoring.json
```
