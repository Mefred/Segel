# ADR 012 · Semantic construction as a gated authoring experiment

Status **Selected for experimental implementation.**

Establish a versioned authoring representation with stable declaration identities, typed holes and atomic edits checked at the requested revision. A closed snapshot enters the existing checked native pipeline. This revises the canonical-text assumption in ADR 001 for the experimental lane. The supported source compiler and editor remain a baseline. Repository-wide canonical storage and wire projection are still empirical decisions.

Compare source-first retrieval, hybrid fragment text, semantic-first snapshots, typed transactions and bounded synthesis. Check a structured adapter through the Rust frontend instead of granting unchecked core construction authority to the client. A declaration signature stays immutable within a construction session. This permits reuse for body-only edits and permits typed calls to a declared but unfinished implementation. Final closure still checks the whole program from persisted inputs. Ship no graph-only runtime.

Keep development validity, release closure and independent task validation separate. Deny native lowering while any hole remains, including a hole in an unused function. Return scope and typed candidates within a local budget. Preserve predictable trap order and evaluate any derived operand exactly once. An intent operation must have defined behavior and an ordinary low-level equivalent.

Measure graph/reply envelopes, tokenizer families, first-attempt and final validated success, repairs and cost including failed work. Revisit wire syntax if it dominates model context or retries. Revisit identity and storage if text projection or merges lose intent, if cloning dominates cold or incremental cost, or if targeted text achieves the same task savings. Require matched trials before project-wide promotion. [Research and alternatives](../llm-native-reassessment.md).

## Evidence update

Keep the semantic construction lane for typed partial validation, scoped transactions and compilation. Use ordinary expression fragments as an additional authoring projection and treat the prefix codec and raw JSON as experimental transport choices. The full-function trial and both scaffolded trials yielded zero validated model candidates. JSON envelopes improved format compliance, while the graph context increased model prompt costs on the matched scaffolded tasks. An 8,000-function synthetic edit demonstrates effective check reuse, and an indexed context query preserves the same bounded response. The native scalar kernel has byte-identical optimized executables under the two Segel frontends. Current evidence supports the mechanisms and their trade-offs. Canonical semantic storage and the inference-cost claim remain behind the promotion gate. [Measurements and reproduction](../../benchmarks/construction/README.md).
