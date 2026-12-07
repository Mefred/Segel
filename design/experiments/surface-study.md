# Whole-program surface study

Four hand-authored, self-contained applications per language exercise native systems tasks from entry to observable result. The Segel pair uses the same workloads with expanded core notation and the revised surface. The benchmark counts raw complete UTF-8 files including imports, helper declarations, call boundaries, capability and failure handling, test assertions and entry points. The reusable toolchain/platform implementation is excluded on all rows. Any adapter used inside an application source is included. No model generated the sources, and no live generation success, compilation latency, or execution-performance comparison follows from these counts.

## Workloads and validation

| Fixture | Matched contract exercised by the programs |
| --- | --- |
| [Mask and sum](surface-programs/mask-sum/) | Transform four U32 words in place with shift, mask and XOR. Check each element and the ordered checked sum of 584. Includes one exclusive view and an in-place indexed kernel. |
| [Frame decoding](surface-programs/frame-decode/) | A three-byte little-endian tagged record. A tag of 7 with bytes 52 and 18 decodes to 4660. Empty and tag-only inputs report truncation, and an invalid tag takes precedence over a missing payload. All take and check their own bounds. |
| [Borrow update](surface-programs/borrow-update/) | Read a counter through a shared view, then update using unique access after the view's last use. A delta of two reaches the limit of ten and a second request of one fails without mutation. |
| [Capability relay](surface-programs/capability-relay/) | Pass a stdout authority handle through a by-value application boundary and forwarded references. Send two chunks without silent retries. Success emits ABCD and exits 0. A write to a read-only file descriptor exits 3. An injected first short write emits only A and exits 3. Segel obtains the affine Writer through its trusted Host grant. |

All 20 comparator programs built and passed their fixture cases, including all three relay outcomes in each language. The extra Goose non-local propagation variant also passed the frame tests. At this compiler revision the mask-and-sum Segel core, revised-surface and indexed variants and the frame-decode core program check and evaluate to the expected results; the frame-decode revised surface, borrow-update and capability-relay Segel variants still use temporary array-literal borrows, parenthesized nullary constructors, general reference parameters or a capability handle that the current slice does not implement, so they remain spec-reviewed drafts without an execution result. Optimization mode, memory guarantees, raw pointer/FFI preconditions, and capability enforcement differ across baselines. C/C++ explicitly guard the arithmetic operations modeled as checked. The Goose build enables debug checks. Rust enables overflow checks and uses a narrow unsafe POSIX write declaration in the relay. Zig uses ReleaseSafe and a POSIX write binding. For the relay, Rust transfers a non-copyable standard-library lock, C++ a move-only wrapper, C and Zig explicitly invalidate the source descriptor by convention, and Goose copies a descriptor into a by-value wrapper. These are different guarantees despite matching observations on the test domain. The descriptor in a peer application is not an unforgeable capability provided by its language. A Segel launcher can withhold a grant before any write, which is separate from the OS-denial test. The relay's short-write interposer is a validation-only fixture excluded for every language.

## Tokenizer measurements

Each cell contains o200k_base / cl100k_base / Qwen3-4B ordinary source tokens. Totals are sums of separately encoded files. Sources retain the final LF and have no model messages, chat templates, docs or special tokens in the accounting.

| Rendering or language | Mask and sum | Frame | Borrow | Relay | Total |
| --- | ---: | ---: | ---: | ---: | ---: |
| Segel core | 207 / 206 / 230 | 492 / 492 / 519 | 190 / 190 / 198 | 329 / 329 / 334 | **1218 / 1217 / 1281** |
| Segel surface | 172 / 172 / 196 | 262 / 262 / 286 | 167 / 167 / 175 | 207 / 207 / 212 | **808 / 808 / 869** |
| Rust | 132 / 132 / 153 | 252 / 248 / 271 | 162 / 162 / 169 | 268 / 267 / 267 | 814 / 809 / 860 |
| Goose | 148 / 148 / 171 | 354 / 354 / 377 | 153 / 153 / 160 | 149 / 149 / 153 | 804 / 804 / 861 |
| C | 210 / 210 / 235 | 384 / 384 / 408 | 199 / 199 / 206 | 170 / 168 / 168 | 963 / 961 / 1017 |
| C++ | 197 / 196 / 220 | 346 / 345 / 366 | 191 / 190 / 197 | 171 / 169 / 169 | 905 / 900 / 952 |
| Zig | 167 / 167 / 190 | 245 / 245 / 267 | 172 / 172 / 179 | 206 / 204 / 204 | 790 / 788 / 840 |
| Goose frame with non-local return | — | 289 / 289 / 312 | — | — | — |

The Segel surface cuts 32.2–33.7% of source tokens relative to the core. It is close to Rust and the basic Goose lane in aggregate, slightly longer than Zig for all three encodings and shorter than C and C++. Goose's more expressive frame variant brings its total to 739 / 739 / 796. Relative advantages vary sharply by task. Segel still spends more than Rust, Goose and Zig in the mask kernel even with a scoped mutable-element loop. Relay authority acquisition, fallible boundaries and the affine transfer are visible app code in Segel. The C++ and Zig library interfaces and Rust test helpers differ, and implementation choices and fixture mix can change rankings. These four fixtures are a controlled pilot, not a representative population of systems programs.

### Reduction shorthand and runtime work

The [two-pass library alternative](surface-programs/mask-sum/surface-two-pass.sg) consumes 161 / 161 / 185 tokens versus 176 / 176 / 200 for the fused surface kernel. The selected scoped mutable-element form uses 172 / 172 / 196 tokens and stays fused. The two-pass version meets the four-word task's bounded arithmetic and output contract by design. At larger sizes it rereads the transformed array and can change where an overflow is observed. Treat it as a token control, not as a general trace-equivalent rewrite or a runtime win. Keeping named reductions alongside fused loops lets an author express either without forcing a storage policy.

### Borrowing ablation

The same complete counter program keeps all other selected surface features fixed. Four source tokens separate lexical and last-use rules for the named view. The explicit forwarding variant uses five additional tokens. Eliminating the alias entirely saves another eight versus the last-use variant. The last-use rule's stronger benefit is that it accepts changes that introduce useful named views without forcing new scopes or renaming surrounding code. That benefit is a hypothesis for edit and generation trials.

| Counter variant | o200k_base | cl100k_base | Qwen3-4B |
| --- | ---: | ---: | ---: |
| Explicit forwarding plus lexical block | 176 | 176 | 184 |
| Inferred forwarding plus lexical block | 171 | 171 | 179 |
| Inferred forwarding plus local last use | 167 | 167 | 175 |
| Inferred forwarding and direct call with no local | 159 | 159 | 167 |

Direct forwarding already solves this small program, as shown by the last row. In the full task trials include views used on multiple branches, indexed edit loops, repair after adding a final use, and parent loans with live descendants. Compare viable lexical refactors as well as initial rejection.

## Reproduction

Use Python 3.14.8, tiktoken 0.12.0 and tokenizers 0.22.1. Use the pinned Qwen vocabulary from the [earlier tokenizer experiment](tokenizer-study.md). The count script verifies the Qwen file hash and tiktoken verifies its OpenAI vocabularies. On Linux x86-64 the optional verifier compiles in an ephemeral directory and checks all five languages' reference executables. The validated toolchains were Rust 1.99.0 (b940084d7), Goose v2026.5 (runtime e5a0f153665a), GCC and G++ 16.2.1, and Zig 0.17.1 on Linux 7.2.11. Goose and Zig executables are release distributions, with source/archive provenance below. Version changes can change source acceptance and should be logged separately.

```sh
PYTHONDONTWRITEBYTECODE=1 python3 design/experiments/surface_programs.py /tmp/segel-qwen3-4b-tokenizer.json
PYTHONDONTWRITEBYTECODE=1 python3 design/experiments/surface_programs.py /tmp/segel-qwen3-4b-tokenizer.json --verify --goose /path/to/goose --zig /path/to/zig
```

Goose release archive SHA-256 is `2a35f7bc94b9c1d43c3afd1c411b72dfa40449a9ae5e1d24d9c89eb21a99f9f6`. Zig archive SHA-256 is `3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a`. [Goose release](https://github.com/aardappel/goose/releases/tag/v2026.5), [Zig release index](https://ziglang.org/download/index.json), [raw counts and source digests](surface_token_counts.csv), [script](surface_programs.py).
