# Segel generation failure audit

## Hosted application follow-up

The main record format comparison produced six Segel edits. Counts in this
table refer to that trajectory unless a separate trial is named.

| Friction | Observed failure | Disposition |
| --- | --- | --- |
| Unconditional iteration | Three edits stopped at `loop`. The eventually accepted recursion exhausted a 512 KiB stack. | A direct checked loop shares existing loop cleanup and lowering. Two fresh model-written versions passed sustained validation. |
| Condition delimiters | A bare `if` stopped the fourth edit after the model moved the recurrence to a function. | Bare conditions now parse with braces delimiting the branch and ordinary type checking. |
| Same-scope binding and widening | Removing the syntax barriers exposed one duplicate binding and four implicit widenings in the unchanged edits. | Duplicate bindings remain a diagnosed error. The checker supplies the lossless `as` cast at an integer expression mismatch. |
| Function result | The first edit in the later low-effort run ended with a bare `0` and stopped at the missing terminator. | Final expressions use the regular return path. Replaying that entire edit still found an arithmetic mismatch. |
| Magnitude and repeated range work | The later edit returned the signed distance. Tagged-counter output also rechecked documented byte bounds. | The tested repair used checked magnitude. Binary feedback now reports the first decoded difference. Byte-width declarations and contract retrieval remain distinct experiments. |

The full record includes trusted controls, timeouts, and independent native
checks for the accepted outputs. [Application evidence](end-to-end.md#model-written-signed-center-applications)

## Local scalar trajectory

The December 10 five-task experiment contains 40 Segel attempts, 20 per
lane. All stopped at the lexer or parser. There are six distinct extracted
full-function candidates and nine distinct extracted body candidates.
Eight of ten body trials and all ten full-function trials repeated their
first candidate byte for byte on the second attempt. The counts below
include repetitions. [Raw five-task experiment](results/qwen25-coder-3b-five-tasks.json).

| First diagnostic | Whole function | Body edit | What the candidate actually wrote |
| --- | ---: | ---: | --- |
| Expected semicolon | 8 | 4 | Dot-call syntax such as `x.clamp(...)` or `Math.max(...)` |
| Expected identifier | 8 | 4 | Rust `let mut`, or `let` in a JavaScript-style loop header |
| Expected opening parenthesis | 4 | 0 | Rust-style unparenthesized conditions |
| Expected scalar expression | 0 | 8 | JavaScript `===` or `!==` |
| Invalid source character | 0 | 4 | An ordinary single-quoted string literal |

The semicolon diagnostics were triggered by dot calls. Later code in several
full-function candidates also used unterminated Rust tail expressions in
places where Segel requires an explicit return. The identifier diagnostics
pointed at keywords used in transferred syntax. The audit found no evidence
of an intended user variable name accidentally colliding with a Segel-only
reserved keyword.

Several candidates assumed methods or constructors for converting an
integer to a string. The parser stopped before it could check their types.
The tasks supplied no ownership, borrowing or nominal construction cases.
Assignments to immutable JavaScript-style `let` bindings are visible in the
text, but the preceding syntax errors prevented Segel from checking them.
The recorded transaction and native build requests reached the intended
validation stage. The raw runs contain no stale-revision or wrong-interface
failure. Filtering out parse errors alone would leave semantic failure
unmeasured.

The incorrect calculations are inspectable without guessing a repair.
Both clamped-sum lanes clamp each operand separately and then add. The
centered-distance candidates return a multiple of `y` where the task asks
for a distance. The full-function interval candidate chooses incorrect
endpoints and omits the inclusive endpoint adjustment. These are visible
algorithm errors in invalid candidates. Their behavior was never executed.

The focused reference named parentheses, terminators and `var`, but the
example demonstrated only a conditional return. It omitted mutation and
loop headers. The full-function signature looks like Rust and the braced
body alone admitted JavaScript patterns. The trial identifies a combined
model, prompt and syntax effect. It provides no comparison of language
design variants or evidence about pretraining in isolation.

## Experiments selected

- A verified unrelated example demonstrates binding, mutation, a range
  loop and a return. An envelope-only control and the same prompt with
  Ollama JSON Schema measure envelope compliance separately from Segel
  validity. The decoder sees a string field and the frontend checks that
  string. [Ollama structured outputs](https://docs.ollama.com/capabilities/structured-outputs).
- A llama.cpp pair holds the prompt, weights and validator fixed and
  changes whether a scalar statement grammar masks tokens. The subset
  excludes calls, member access, Rust tail expressions and JavaScript
  loop headers. Scope, type checking and algorithmic checks still run.
  [llama.cpp GBNF](https://github.com/ggml-org/llama.cpp/blob/master/grammars/README.md).
- The matched scaffold benchmark supplies a typed expression obligation.
  It can now test development cases through shared IR before running
  hidden native tests. The scaffold supplies part of the implementation,
  which limits comparison with full-body tasks.

PICARD demonstrated incremental parser rejection during SQL decoding.
A Segel integration would have to maintain parser state at tokenizer
boundaries and account for rejection and masking overhead. An inexpensive
intermediate comparison is a fixed syntax grammar with the ordinary
frontend providing all context-sensitive checks. [PICARD paper](https://aclanthology.org/2021.emnlp-main.779/).

Parentheses, tail expressions and the absence of common scalar math
helpers are testable design hypotheses. Changing punctuation alone would
leave errors in the recorded clamped-sum, distance and interval candidates.
An implicit prelude or familiar conditional expression should be tested
with matched prompts and equivalent semantics before changing the syntax.
