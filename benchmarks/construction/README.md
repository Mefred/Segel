# Semantic construction experiments

Three experiments compare the experimental compiler-mediated interface with source workflows. The authoring tests use the same checked core and Cranelift backend for the two Segel frontends. Native oracles and test runners are trusted fixtures outside the generated code. The trials do not establish an inference-cost advantage.

## Full-function model pilot

The model wrote each of two functions from task prose. The frame decoder checks length, tag and checksum in order before returning a little-endian payload. The other task computes a u32 sum capped at 1,000 without overflow. Both tasks used 160 native checks per candidate, including directed endpoints and independently generated values. Each lane got the same task behavior, at most two attempts, and a compiler diagnostic or the first failing test input when available. The driver extracts a single fenced block uniformly and otherwise passes through the reply.

All 14 trusted controls passed. No model candidate passed all checks, on either the first attempt or repair. Both graph tasks produced prefix-format errors on both attempts. Source candidates reached the oracle unevenly and failed on build, arithmetic, or behavior. The C and C++ prompts were identical and their replies matched. These rows describe cost through failure. Cost per successful executable is undefined.

| Lane | Prompt tokens | Generated tokens | Reached native validation / 4 | Elapsed across two tasks (s) |
| --- | ---: | ---: | ---: | ---: |
| Segel source | 1,164 | 514 | 0 | 27.59 |
| Segel prefix graph | 1,329 | 495 | 0 | 28.60 |
| Rust | 1,142 | 761 | 3 | 41.69 |
| C | 883 | 389 | 4 | 21.52 |
| C++ | 883 | 389 | 4 | 20.90 |
| Goose | 1,090 | 588 | 2 | 32.88 |
| Zig | 969 | 804 | 0 | 48.07 |

Qwen2.5-Coder 1.5B Q4_K_M, digest `d7372fd828518a4d38b1eb196c673c31a85f2ed302b3d1e406c4c2d1b64a0668`, ran in Ollama 0.24.0 with temperature zero, seed 84273, a 4,096-token context, output cap of 384, and eight CPU threads with no GPU. Reported counts are `prompt_eval_count` and `eval_count`. The server did not provide separate reasoning tokens, inference energy, or precise prefix-cache attribution. Timers include model requests, compiler interactions, builds and validation where reached. Model loading was provisioned out of band. Order was seeded. The graph client records its full exchanges, including requests that never reach lowering and the smaller context projection sent to the model.

The machine was an Intel Core Ultra 5 125H with Linux 7.2.11 and glibc 2.44. Toolchains were Rust 1.99.0 with checked overflow, GCC/G++ 16.2.1 with UBSan, Zig 0.17.1 ReleaseSafe, and Goose v2026.5. Bubblewrap 0.13.1 ran builds and executables with no external network, a fresh build directory and restricted process resources. The first run with a 20-second compiler CPU budget killed the cold Zig frame control with status 137 after about 20.3 seconds. The archived rerun used 50 seconds compiler CPU / 60 seconds wall for all lanes and passed all controls. UBSan is a weaker program guarantee than safe ownership or uniform trapped arithmetic. No inference result compares a privileged or memory-unsafe workload. [Raw model results](results/model-pilot.json), [previous six-language pilot](../generation/README.md).

## Scoped editing and representation

The deterministic agent declared an unfinished field extractor and a caller, inspected the hole and its dependents, confirmed native build refusal, introduced a nested hole, observed and recovered from a rejected fill, probed the closed program, persisted it and built it in both native modes. The independent interpreter probe and both executables returned 171 for the trusted case. The source version passed the same exit check. [Construction trace and raw scale profiles at `02d16d5f`](results/mechanisms-02d16d5f.json); the earlier run is retained as [`results/mechanisms.json`](results/mechanisms.json).

| Functions | Source edit median (ms) | Graph edit median (ms) | Source open (ms) | Graph open (ms) |
| --- | ---: | ---: | ---: | ---: |
| 1 | 0.019 | 0.039 | 0.124 | 0.989 |
| 100 | 0.094 | 0.045 | 0.245 | 1.393 |
| 1,000 | 0.756 | 0.051 | 1.769 | 8.351 |
| 8,000 | 6.610 | 0.105 | 13.427 | 63.659 |

Each profile alternates one target body between adding 1 and 2, with 31 interleaved pairs. Source uses an exact one-character range edit and still rechecks the module. Graph validates the changed body against immutable existing signatures. For this shape a graph edit takes about 1/63 the time of a source edit at 8,000 functions. Initial graph load takes about 4.7× as long there. As a planning estimate the single open-time gap is recovered after roughly eight edits at that scale. Each open cell is one sample and includes session startup and decoding. The experiment measures synthetic body validation and local RPC overhead. It neither models package builds nor compares an incrementally checked text frontend. The refreshed run was pinned to CPU 0 on the recorded host; the earlier run at `890648da` is retained unchanged. The refreshed run measured higher graph-edit and open medians than that archive, but the two runs differ in compiler revision and unrecorded power state, so the difference is not a controlled comparison.

Graph-context bytes were constant across these four sizes where the target scope and compatible callable set were fixed. At 8,000 functions the full graph reply was 505 bytes, the selected graph fields 113, the whole source module 272,005, and the narrowly selected source declaration 39. On o200k_base the projected graph view used 35 tokens versus 16 for the focused declaration. The full graph reply used 138. In the archived baseline experiment, the initial query filtered every interface until it exhausted candidates. Indexing by result type lowered the 8,000-function median for this query from 58.0 μs to 22.6 μs across 31 paired calls. Both versions returned identical candidate context. Broader changes can still affect query cost through local body size and the number of scopes.

| Authored program | Source function | Prefix body | Structured body | Graph snapshot |
| --- | ---: | ---: | ---: | ---: |
| Frame decoder | 117 / 117 / 139 | 109 / 109 / 126 | 395 / 382 / 399 | 440 / 423 / 443 |
| Capped sum | 50 / 50 / 61 | 36 / 36 / 44 | 172 / 168 / 176 | 216 / 210 / 221 |

Counts are actual `o200k_base` / `cl100k_base` / Qwen3-4B tokenizer outputs using tiktoken 0.12.0 and tokenizers 0.22.1. These are separately encoded authored artifacts, and the prefix count omits its guide and signature context. The graph frame uses the bitfield intent operation, which the source spells with a shift and mask. JSON incurs substantial formatting cost at the model boundary. The compact authoring hypothesis loses its nominal savings when the tested model cannot emit the format. Runtime wire volume and model context are separate budgets.

## Scaffolded fragment pilot

A trusted partial solution with one missing expression was supplied to both source and semantic lanes. The source client substitutes one parenthesized expression into the outline. The graph client retrieves the hole's type and bindings, sends the same form of expression in an atomic fill and exports the closed program. Both compile through Segel and run the corresponding 160-case oracle. This is a small completion and repair task. The scaffold supplies most algorithmic decisions.

All eight trusted fragment controls passed. Plain text yielded entire functions or responses with an assignment label, including one correctly computed capped-sum operand. The JSON trial used an Ollama schema with one string field and normalized an optional leading `HOLE =` label for both lanes. Every constrained response had a usable envelope. The model still selected wrong or ill-typed expressions, and no generated candidate passed the oracle.

| Output mode and lane | Prompt tokens | Generated tokens | Reached native validation / 4 | Elapsed across two tasks (s) |
| --- | ---: | ---: | ---: | ---: |
| Plain source | 1,223 | 219 | 0 | 17.16 |
| Plain graph | 1,367 | 331 | 0 | 18.10 |
| JSON source | 1,189 | 78 | 3 | 11.12 |
| JSON graph | 1,310 | 102 | 2 | 10.76 |

The envelope improved format compliance and reduced output cost in this pilot. The graph's additional typed context increased prompt tokens and did not improve validated success. Full-function and scaffolded results remain separate. The scaffold contains task-specific code. JSON validation of the response made no guarantee about expression type or behavior. [Plain-text results](results/fragment-plain.json), [JSON results](results/fragment-json.json).

An additional JSON trial used Qwen2.5-Coder 3B and compiler `40bfe79`
with the same two trusted scaffolds and a two-attempt limit per task.
All four deterministic controls passed. Graph completion passed the
frame oracle on its first try. The source lane reversed the byte order
twice. Both lanes failed the capped-sum completion.

| Lane | Passed / tasks | Attempts | Prompt tokens | Generated tokens | Total elapsed (s) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Source fragment | 0 / 2 | 4 | 1,166 | 44 | 20.26 |
| Graph fragment | 1 / 2 | 3 | 824 | 31 | 12.71 |

The graph prompt includes bindings and the expected type, and took fewer
total tokens here because it needed one fewer attempt. This is one run per
lane per task with a trusted partial solution. It gives no estimate of
full-function development success or cost across tasks and model families.
[Raw Qwen2.5-Coder 3B responses and controls](results/qwen25-3b-fragment-json.json).

### Shared IR repair with a native holdout

The same two scaffolds now reserve 16 seeded development cases for IR tests
and 144 distinct held-out cases for native validation, per task. Both
lanes use the same interpreter and independent expected results. The
source lane checks the completed scaffold in a fresh source session. The
graph lane fills a checked expression hole in a persistent construction
session. The prompts differ in whether the bindings are listed explicitly.
A development mismatch provides the expected and actual values for the
first failed input. Once development succeeds, the native holdout determines
the outcome and ends the trial. All eight trusted controls passed.

| Model and lane | Passed / tasks | Attempts | Input / output tokens | Wall (s) |
| --- | ---: | ---: | ---: | ---: |
| Qwen2.5-Coder 3B source | 0 / 2 | 4 | 1,195 / 37 | 45.57 |
| Qwen2.5-Coder 3B graph | 1 / 2 | 3 | 832 / 27 | 27.03 |
| DeepSeek Coder 1.3B source | 0 / 2 | 4 | 1,678 / 206 | 34.62 |
| DeepSeek Coder 1.3B graph | 0 / 2 | 4 | 1,730 / 126 | 19.80 |

Qwen returned the correct byte order on its first graph attempt. In the
source lane it reversed the byte order and then copied the unrelated
example expression. Both lanes produced valid expressions for the
saturation task and failed its development tests. DeepSeek produced
invalid fragments or envelopes and reached no interpreted execution.
These are two fixed scaffolds, one seed per lane, Ollama 0.24.0, and up to
96 generated tokens per attempt. Other inference work shared the host.
Use `--fragment-pair --fragment-format json --fragment-ir --max-output 96`
with the reproduction command below, and select the model under test.
[Qwen raw trials](results/qwen25-3b-fragment-ir.json).
[DeepSeek raw trials](results/deepseek-13b-fragment-ir.json).

### Scoped obligations and integer-expression masking

Two follow-ups gave both lanes identical local obligations and bindings
without the full scaffold in the model prompt. The graph lane obtained
its bindings from the compiler. The source control supplied the same
bindings. A second decoder condition constrained the string to a sequence
of in-scope names, decimal literals and integer operators. The task and
prompt stayed fixed within that comparison. The completed program still
passed through the ordinary checker, IR development suite, and native
holdout.

| Model and lane | Scoped JSON passed / 2 | Scoped input / output tokens | Masked passed / 2 | Masked input / output tokens | Scoped / masked wall (s) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Qwen source | 1 | 488 / 43 | 1 | 474 / 33 | 17.29 / 10.28 |
| Qwen graph | 1 | 478 / 45 | 1 | 474 / 33 | 9.57 / 4.93 |
| DeepSeek source | 0 | 945 / 116 | 0 | 916 / 74 | 14.74 / 8.51 |
| DeepSeek graph | 0 | 932 / 116 | 0 | 907 / 72 | 8.46 / 5.07 |

Both Qwen routes solved the frame obligation with the scoped prompt.
The integer mask prevented comparisons in the saturation hole, where
unrestricted Qwen returned Booleans. The masked candidates were integers
and still used the wrong thresholds. Masked DeepSeek reached IR on the
frame task and failed its oracle. It also used `u32` bindings in shift
counts where Segel expects `usize`. The prompt makes the local behavioral
obligation explicit. This reduces context and shifts work to writing the
specification. These two examples do not establish a graph advantage at
equal information or a small-model advantage over Rust.

Use `--fragment-context scoped` and compare `--fragment-format json` with
`--fragment-format json-uint`. [Qwen scoped](results/qwen25-3b-fragment-scoped.json).
[Qwen masked](results/qwen25-3b-fragment-uint.json).
[DeepSeek scoped](results/deepseek-13b-fragment-scoped.json).
[DeepSeek masked](results/deepseek-13b-fragment-uint.json).

### Cost within a checked revision

Seventeen edits per size alternate a constant return and compare each
first and repeated IR test with the independent reference evaluator.
The first IR test lowers the entire closed revision. Repeated tests
reuse the interpreter. Timings include the JSON line exchange.

| Graph functions | First IR batch (µs) | Repeat IR batch (µs) | Reference probe (µs) |
| ---: | ---: | ---: | ---: |
| 1 | 102 | 95 | 80 |
| 100 | 548 | 110 | 318 |
| 1,000 | 3,801 | 145 | 2,150 |
| 8,000 | 23,945 | 286 | 13,771 |

These medians are from a shared host with other inference active. At the
larger sizes, the second test at the same revision recovers the initial
IR setup penalty relative to two uncached reference probes. A repair that
tests only once per revision still pays that penalty. The synthetic graph
contains one edited function and unrelated declarations.
[Raw samples](results/interpreter-2eb2d66.json).

### Refreshing an interpreter after a body edit

The next revision rechecks and lowers changed functions into initialized
engines when the graph stays closed and the interfaces stay fixed. A
31-edit replay on the same synthetic fixture pinned both compilers to CPU
0. Every sample compared with the independent reference evaluator. The
first edit in each process still initialized the engine from the full
workspace.

| Graph functions | Median edit + first batch, rebuild (µs) | With refresh (µs) | Process RSS, rebuild / refresh (KiB) |
| ---: | ---: | ---: | ---: |
| 1 | 47 | 47 | 4,984 / 5,116 |
| 100 | 195 | 47 | 5,316 / 5,516 |
| 1,000 | 1,383 | 65 | 8,728 / 9,796 |
| 8,000 | 8,095 | 195 | 33,648 / 42,872 |

The 8,000-declaration replay reduced median edit-plus-test time by 41× and
used about 9 MiB more resident memory after the measurements. The retained
checked module and indexes allow revision-local refresh. A graph that opens
a hole or changes an interface pays full initialization when it closes.
Reproduce with `interpreter.py --segel <compiler> --compiler-revision
<revision> --samples 31 --output /tmp/graph-ir.json`.
[Rebuild control](results/interpreter-control-7a46dfd.json).
[Refresh samples](results/interpreter-f951eb3.json).

## Native parity on a sustained kernel

A deterministic agent constructed a 12-million-iteration ordered fold with a typed update hole. A Python oracle checked the reference digest before timing. Both optimized executables were 4,872 bytes and byte-identical. Unoptimized artifacts were both 5,016 bytes and had distinct hashes due in part to trap-site provenance. All timed invocations validated the reference digest.

| Mode | Source build median (ms) | Graph build median (ms) | Source runtime median (ms) | Graph runtime median (ms) |
| --- | ---: | ---: | ---: | ---: |
| Speed | 7.727 | 7.748 | 19.968 | 19.926 |
| No optimization | 7.750 | 7.624 | 20.067 | 20.226 |

Sixteen interleaved blocks followed one warm-up block, pinned to Linux CPU 0 under the `powersave` governor. Builds start a fresh process and include object emission and linking with a warmed page cache. Both lanes use the existing native instruction pipeline and emit freestanding executables. The executable medians differ within this sample despite byte identity in speed mode. Process tracing measured a median executable `VmHWM` of 12 KiB for all four lanes. Compiler-process medians at speed were 6,792 KiB for source and 6,988 KiB for graph. Three deliberately untimed RSS observations per lane measured the compiler process and the final executable separately. The RSS helper does not trace linker descendants and the Python harness's `wait4` results hit a higher measurement floor. These are observations for one freestanding scalar kernel, without a conclusion about larger runtime memory, parallelism, SIMD, or application compilation. [Raw samples and digests](results/native-pilot.json), [six-language scalar benchmark](../scalar/README.md).

## Reproduction

Run the compiler and scripts from the repository root on x86-64 Linux. The deterministic mechanism experiment uses local vocabularies named `o200k_base.tiktoken` and `cl100k_base.tiktoken` distributed with the official encoders, the pinned Qwen3-4B tokenizer with SHA-256 `aeb13307a71acd8fe81861d94ad54ab689df773318809eed3cbe794b4492dae4`, and the above Python package versions. The model experiment needs Bubblewrap, a local Ollama endpoint and the toolchains in its flags. Store outputs in an existing directory.

```sh
cargo build --release --locked -p segel

python3 benchmarks/construction/mechanisms.py --segel target/release/segel \
  --qwen-tokenizer /path/to/tokenizer.json --vocab-directory /path/to/vocab \
  --output /tmp/construction-mechanisms.json

cc -std=c23 -O2 -Wall -Wextra benchmarks/tools/peak-rss.c -o /tmp/segel-peak-rss
python3 benchmarks/construction/native.py --segel target/release/segel \
  --peak-rss /tmp/segel-peak-rss --output /tmp/construction-native.json

python3 benchmarks/construction/run.py --segel target/release/segel \
  --rust /path/to/rust/toolchain --goose /path/to/goose --zig /path/to/zig \
  --output /tmp/construction-model.json --build-timeout 60 --build-cpu 50
```

Use the initial construction compiler at `9a1f7ac` to reproduce the full-function experiment binary. The expression and fold experiments require the subsequent compiler changes. Add `--controls-only` for native validation without a model, `--fragment-pair` for the matched expression trial, and `--fragment-format json` for the schema ablation. Use `--query-baseline` with a compiler built before indexing to repeat the old and new context timings in the same process harness. The RSS helper requires a kernel that allows tracing a child process. [Tokenizer provenance](../../design/experiments/tokenizer-study.md), [benchmark protocol](../../design/benchmarking.md).
