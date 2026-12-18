# Segel implementation log

## December 18, 2026 · December 25 continuation checkpoint

The compiler is an experimental x86-64 Linux build at core format 34.
Use the [quick start](README.md#quick-start) and
[language reference](docs/llm-reference.md). The published Tree-sitter
grammar at `839d618` matches the Zed pin. Its 86 valid sources include
the library, and eight malformed sources, nine queries and six Zed copies
pass. A storage field named `utf8` exposed an editor-only parse failure
and now has a regression case.

### Verified here

- 299 tests with default features and 326 with all features. This includes
  negative checking, malformed IR, ownership, allocation failures,
  incremental rechecks and backend differential execution. Formatting,
  strict Clippy and 12 Python benchmark tooling tests passed.
- A locked Cargo install from an exported tree with an empty target and
  cached dependencies succeeded offline. The old lock selected three
  yanked Serde 1.0.229 packages. Upgrading just those to 1.0.230 removed
  the warnings. Reinstalled after the packed assignment fix using that
  target cache. All 25 standalone examples checked and evaluated.
- [Foundations](scripts/check-foundations) cover 13 examples in the
  evaluator, both IR modes, shared Cranelift with and without optimization,
  LLVM and mixed builds. Normalizer and coordinate cases use independent
  oracles. The separate UTF-8 validator passed 25 cases per IR mode and
  12 per native route. CHIP-8 passed 54 cases per native route plus
  reference and simulated application checks.
- [Native SDL check](scripts/check-sdl) on SDL 3.4.22, Wayland and
  PipeWire presented 31 framebuffer frames with 30 changes and two
  CHIP-8 frames with one change after synthetic input. The muted driver
  accepted 3,200 PCM bytes. An initial probe timed out because it counted
  redraws while the ROM waited for input. The checked-in probe injects
  events by poll count. Manual visual inspection, physical keyboard
  input and audible playback remain open.

### Next implementation gates

1. Start from [field exchange](design/decisions/027-field-exchange.md)
   and [history](stdlib/history.sgproject). A bounded optional slot
   can own a vector or string. Dynamic vectors still require copyable
   elements. Model a live prefix and capacity in allocation state before
   extending heap element types. Require verifier rejection of double
   moves, loads beyond the prefix and growth during a loan. Test exact
   budgets, partial construction, propagation, loops and mixed calls.
2. Filesystem grants and owned file handles are absent. Specify the
   manifest and capability representation alongside the interpreter
   fixture host. Test relative paths, denial, symlinks, short transfers,
   exhaustion and close errors before enabling native access. Require
   race-safe confinement under the granted directory. Reuse the lifecycle
   requirements of the [engine adapter](design/graphics-engine-integration.md).
3. Track concrete generic applications and layout dependencies during
   recheck. Compare edits with clean diagnostics, objects and execution
   while retaining ordinary body-edit speed. Generic construction and
   semantic editing remain incomplete.
4. Build the filesystem-backed document application and matched controls.
   The normalizer and transform workloads cover only parts of that goal.
   Run fresh held-out authoring trials after that integration. This pass
   made no new model calls for research and claims no LLM cost advantage.
5. Keep the current Cranelift route while investigating the remaining
   [transform throughput gap](benchmarks/application/README.md#removing-redundant-nan-checks).
   The math module focuses on binary32. General trigonometry, exponential
   functions, wider library coverage and Unicode grapheme handling remain
   open. Repeat the full verification above before an experimental tag.

## December 18, 2026 · Assignment order after field exchange

A packed pair initialized to (10, 12) produced 34 natively and 42 in the
evaluator after `p.x += core::replace_field(p.y, 20)` and summing the fields.
Lowering retained a stale snapshot of both fields. Capture the original
target for the arithmetic, evaluate the right operand, then reload the
record for the final write. Regression coverage includes assignment,
compound assignment, nested writes to the same field and mixed calls.

## December 18, 2026 · Native floating intermediates

[ADR 029](design/decisions/029-nan-observations.md) preserves canonical
NaNs at every bit-sensitive use. The [second transform run](benchmarks/application/README.md#removing-redundant-nan-checks)
reduced median LLVM wall time from 10.24 to 5.29 ms and shared Cranelift
from 18.88 to 16.36 ms. Rust measured 3.21 ms. Results are workload-specific.
Both workspace configurations passed (298 default and 325 all-feature
tests), as did Clippy, the 13 foundation cases and application oracles.

## December 18, 2026 · Binary32 application baseline

The [math library](stdlib/math.sg) supplies constants, classification,
rounding, clamping, interpolation and generic 2D storage with binary32
arithmetic. The [transform benchmark](benchmarks/application/README.md#binary32-coordinate-transforms)
verified full results and measured a substantial throughput gap versus
Rust. This is a reason to investigate generated code before changing
floating semantics. The [oracle](stdlib/examples/verify_transform.py)
passed ten reference and IR cases and eleven per native route.

A fresh offline Cargo install from the 7eadf48 implementation with LLVM
passed the foundations, all 25 standalone examples and the CHIP-8 and
UTF-8 oracles. One debug foundation invocation selected a default-only
binary after the test matrix. Rebuilding with the LLVM feature passed.
The new foundation script also runs the math and transform cases.

## December 18, 2026 · Aggregate numeric equality

[Core 34](design/decisions/028-aggregate-equality.md) compares floating
leaves by IEEE rules even inside generic payloads and fixed arrays.
The evaluator keeps the earlier bit comparison for older core versions.
The first unoptimized LLVM trial failed on a duplicate local named
`variant_eq78`. Wide projections now have their own name prefix.
After the fix, 297 default and 323 all-feature tests passed along with
Clippy and grammar checks. The [comparison exercise](examples/float-equality.sg)
is in the foundation matrix. Direct record equality remains future work.

## December 18, 2026 · Bounded owning storage

[Core 33](design/decisions/027-field-exchange.md) exchanges one initialized
field and preserves owning siblings. The [history exercise](stdlib/history.sgproject)
stores owned strings, vectors and integers, checks failed allocation and
recovers storage after forgetting a version. Dynamic vectors retain their
copy bound. The differential test exercises early propagation during
two field transfers at an exact 16-byte limit. Initial test fixtures
shadowed a parameter and used Option propagation and a nonexhaustive
error arm. Corrected them to isolate the loan diagnostic and Result
cleanup. The malformed IR cases reject a bad field, a repeated transfer
and exchange during a live loan.

The workspace passed 295 default and 321 all-feature tests. Clippy, the
12 benchmark tooling tests and grammar checks passed. Tree-sitter parsed
82 valid sources. The frontend Symbol flag for native routing is now
`requires_shared_ir`, covering floating point and field exchange.

## December 18, 2026 · Borrowed UTF-8

[Core 32](design/decisions/026-borrowed-text.md) distinguishes a loan of
a sealed string from arbitrary bytes. The [49-byte exercise](stdlib/borrowed-text.sgproject)
covers zero-copy slicing, iteration, comparison, search, edits, failed
growth and signed decimal limits. Exhaustive StringError matches now
need Range and Boundary arms. The normalizer consumes a nominal loan.

All 291 default and 317 all-feature tests passed, including direct probe
rejection, malformed IR and subrange traps. Release foundations passed
with LLVM, as did Clippy and the UTF-8, normalizer and CHIP-8 oracles.
Tree-sitter now checks 80 valid sources including the library, eight
invalid sources, nine queries and six Zed copies. Zed pins f8514d6.

## December 18, 2026 · Collection access

[Sealed vectors](design/decisions/025-prefix-views.md) now support checked
shared and exclusive iteration, queries, replacement, reserve, insertion,
removal, pop, truncation, clearing, bulk append and range replacement.
The [collection exercise](stdlib/collection.sgproject) runs under 64 bytes
and checks overflow, allocation failure, both shift directions and reuse.
Strings transfer their buffer to the public vector API on append. Existing
external code should change `&v.data` to `&v` and use `v.capacity` for
storage size. The semantic context fixture now checks the new grant and
capacity field. All 314 all-feature tests passed after updating its old
declaration expectation. The [normalizer comparison](benchmarks/application/README.md#sealed-vector-comparison)
records the build and size regressions. Elements still require `copy`.

## December 18, 2026 · Single-owner transfer

The foundation checks passed on 56a1f4f and the distributed grammar
matches its Zed pin. Core 31 adds [consuming field extraction](design/decisions/024-consuming-field.md)
for sealed wrappers. Frontend rejection, malformed IR and exact-budget
differential tests passed, including an interrupted argument transfer.
The first malformed IR test incorrectly assumed extraction was the final
instruction and then expected the later affine diagnostic. It now targets
the extraction directly and checks the first ownership diagnostic.

## December 18, 2026 · Floating point

Checked core 30 adds [deterministic floating point](design/decisions/023-floating-point.md).
The [geometry example](examples/float-geometry.sg) returns 42 through the
model, both IR modes, Cranelift, LLVM and mixed calls. The default workspace
passed 283 tests and the all-feature build passed 309. Debug and release
compilers passed the foundation checks with LLVM enabled. Tests cover
signed zero, subnormals, NaN bits, rounding, probe inputs, malformed IR
and checked integer conversions including the first trap site.

On a Core Ultra 5 125H running x86-64 Linux with Rust 1.100.1 and Clang
23.1.7, geometry build and link times were as follows.

| Release compiler build flag | Median ms | Range ms | ELF bytes |
| --- | ---: | ---: | ---: |
| `--shared-ir` | 23.35 | 21.85–24.70 | 5,976 |
| `--backend=llvm` | 51.69 | 47.14–58.94 | 5,112 |
| `--backend-fn=scaled:llvm` | 53.22 | 51.17–54.74 | 9,224 |

Build with `cargo build --release --locked -p segel --features llvm`.
Time a fresh `target/release/segel build FLAG examples/float-geometry.sg -o FILE`
process per sample with a new output path and captured pipes. Rotate the
first route each round, warm once per route and measure nine rounds with
warm filesystem caches. Run each executable outside the timer and require
exit 42 with empty output. All passed without retries or timeouts. An
initial timing run showed subprocess polling intervals of 32 and 64 ms
and was discarded. LLVM saved 864 bytes at a median cost of 28.34 ms
on this small example. Keep Cranelift as the default. Runtime throughput,
peak memory and model authoring costs remain unmeasured for this workload.

## December 17, 2026 · Stabilization checkpoint

The feature baseline is `fb53b77` with checked core format 29. For a
fresh checkout follow the [quick start](README.md#quick-start).
[The foundation checks](scripts/check-foundations) exercise the public
CLI, including mixed calls across specialized function boundaries.
Both release and debug compilers passed with LLVM enabled. The default
workspace passed 277 tests and the all-feature workspace passed 303.
All 23 standalone examples checked and evaluated. The CHIP-8 oracle
passed 54 native cases per optimization mode and its interpreter checks.
The framebuffer executable built. Interactive display testing remains open.

For December 25, keep the vector, string, normalizer and CHIP-8 demos
reproducible. Reserve the final stabilization pass for clean installation,
negative cases, allocation limits, interpreter and native agreement,
and an interactive display and audio check on an SDL3 host. The remaining
[roadmap](design/roadmap.md#practical-systems-increments) gates are open.

* Define filesystem grants and path handling alongside a deterministic
  fixture host. Cover denial, partial transfers and close on early exit.
  Coordinate handle lifetimes and callback ownership with the
  [engine boundary](design/graphics-engine-integration.md).
* A validated string prefix still borrows as `&[u8]`. A distinct borrowed
  text type needs scalar-boundary checks. Vectors require copyable elements.
  Owning elements need verified cleanup of partially initialized storage.
* Generic changes can still force a full project check. Compare specialized
  invalidation with clean rebuilds and extend typed construction to generic
  applications. Keep new held-out model trials separate from the
  [vector replay](benchmarks/llm-devcost/README.md#replaying-the-vector-submissions).
  The [first fresh sample](benchmarks/llm-devcost/README.md#fresh-borrowed-slice-tasks-at-ebe166d)
  passed 2/4 for Segel and 1/4 for Rust. Both Segel failures assumed
  unsupported collection reads. The sample cannot establish a general advantage.

## Sealed records and owned text

[Sealed records](design/decisions/022-sealed-strings.md) reserve construction,
field writes and exclusive field loans for the declaring module. The
[string example](stdlib/string.sgproject) validates UTF-8, appends bytes
and scalars, and recovers from allocation failure. The normalizer moves
its vector into validated storage and skips a leading BOM with a shared
slice. Its expanded Python oracle passes 20 reference cases, 40 per IR
mode and 22 per native route. The borrowed prefix has ordinary byte-slice
type. See the [paired results](benchmarks/application/README.md#owned-string-comparison).

## Core 29 · Nested owning variants

The [packet example](examples/nested-ownership.sg) carries two allocations
on success or an owned optional allocation on failure. The model and IR
interpreter independently destroy active payloads. Both native backends
use the verified layout. [ADR 021](design/decisions/021-nested-enum-ownership.md)
records limits, tests and size controls. The event application now starts
with `try_vector` and handles failure before the first append.

## Updating methods

A [matched model trial](benchmarks/llm-devcost/README.md#matched-vector-maintenance-at-d926fad)
revealed discarded vector owners in four Segel submissions. Explicit
[`mut self`](design/decisions/020-updating-methods.md) declarations
now lower standalone method calls to checked assignment. The same four
submissions pass in replay. The original failures are retained.

## Generic records, enums and vectors

[Nominal applications](design/decisions/019-generic-types.md) share the
bounded function specialization queue. The [event collection](stdlib/vector.sgproject)
grows a vector of tagged records and checks the failed growth path.
The [normalizer](stdlib/normalize-text.sgproject) now uses that same
implementation for bytes. Its Python oracle checks split scalars,
malformed input, I/O faults and live allocation failure across the
model, both IR modes and native execution.

## Explicit function specialization

Every generic body is checked with opaque type parameters. Only concrete
instances reach the checked program and shared IR. Ordinary independent
bodies remain incrementally editable. Changes affecting specialized
calls trigger a full atomic check. The [storage example](stdlib/generic-storage.sgproject)
uses two element types and forces an allocation failure and retry.
[ADR 018](design/decisions/018-generic-functions.md) records semantics,
limits and matched manual expansion measurements.

## Receiver calls and pending ownership

Declare a method with a typed first function parameter. Receiver syntax
uses normal lexical lookup and lowers to the same checked call. Chained
owners and struct initializer expressions now transfer without naming
each intermediate. The model and shared IR clean up completed operands
when a later argument or field propagates an error. See the
[decision and measurements](design/decisions/017-receiver-calls.md).

## Eliminating empty cleanup in shared IR

The speed pass propagates possible ownership across branches and loops
before eliminating empty slot drops. The verifier still requires cleanup
on every normal return. In the normalizer this removes six drops from
`app::main`, six from `owned_bytes::append` and three from the unused
`reserve` function. See the [paired measurements](benchmarks/application/README.md#empty-slot-cleanup).

## Type context and repair measurements

Session `context` resolves qualified types, including imports, alongside
functions and constants. Diagnostics now spell out nested box and
prelude arguments. In one release session against the normalizer, the
append body reply occupied 1,233 bytes and its header with the imported
buffer declaration occupied 419 bytes. Median JSON Lines round trips
were 22.44 and 16.30 µs over 100 requests each after one warmup, in
that order. These replies serve different editing needs. No model token
or accuracy improvement follows from the byte counts alone.

The [paired local model screen](benchmarks/llm-devcost/README.md#record-body-screen)
recorded zero solved tasks for both languages under strict body transport.
The named-body harness now builds the exact source accepted by the session.

## Disjoint box field loans and fallible byte append

Core 28 supports shared and exclusive loans through named field paths.
The [normalizer](stdlib/examples/normalize-text.sg) uses an owning
`Buffer` and a fallible append. A failed append preserves the original
prefix and capacity, so a smaller retry can succeed. Differential tests
include overlapping loan rejection, forged IR paths and a one-byte budget
shortfall. The session test checks successful body refresh and rejection
without mutation. See the [comparison with Rust](benchmarks/application/README.md#buffer-comparison).

## Nested owning structs

Core 27 supports whole moves, replacement and reverse-order destruction
of structs containing boxes, inline owning enums and other owning structs.
The differential test cycles two 20-byte states under a 40-byte budget
through the model, both IR modes, Cranelift, LLVM and a mixed call.
Both workspace configurations passed. Session native builds now select
Cranelift when compiled without LLVM.

[Paired controls](benchmarks/application/owning-struct-headless.json)
using `measure_headless.py` with the previous normalizer compiler and
the new release build (LLVM enabled, default backend) produced identical
executables. Median fresh-process builds over 30 pairs were 14.94 to
14.44 ms for scalar and 14.12 to 13.99 ms for stdio. Neither workload
uses the new ownership path. These are regression checks only.

## Growable owned text workload

The [UTF-8 normalizer](stdlib/normalize-text.sgproject) reads a bounded
document from stdin. It grows its owned byte buffer, validates and edits
UTF-8, and writes the result through bounded windows. The source library
reserve helper copies the used prefix and returns the old allocation on
failure. A new match-arm binding now starts initialized on each loop
iteration, including when the previous iteration moved its payload.

The [independent oracle](stdlib/examples/verify_normalize_text.py) passed
13 reference cases, 26 cases per IR mode, and 15 cases per native route.
The [application measurements](benchmarks/application/README.md#growable-text-application)
record cold build, startup-inclusive execution and executable sizes.

## Owning enum payloads

Inline enum variants can carry a direct box payload. `Option`, `Result`,
matches and `?` transfer its ownership. Replacement, ignored variants
and scope exit drop the active owner. The
[fallible reserve example](examples/owned-buffer.sg) signals failure with
`.Err(original)`, preserving the original buffer and contents.

The workspace suite passed with 110 native differential tests. The
[paired headless controls](benchmarks/application/owned-enum-headless.json)
produced byte-identical executables. Median cold builds were 14.74 to
14.70 ms for the scalar and 16.10 to 16.18 ms for the hosted stream.

## Transferable runtime-sized buffers

`Box<[T]>` moves an initialized runtime-sized allocation between functions.
Lexical shared and exclusive loans carry the actual length. The
[reserve example](examples/owned-buffer.sg) grows a byte buffer with an
allocate, copy and move and keeps the old owner on failure. The heap
budget includes the eight-byte length header.

The [paired ownership workload](benchmarks/application/README.md#transferable-heap-buffers)
ran in 3.96 ms with scoped storage and 3.86 ms with owned storage on
shared Cranelift. The LLVM medians were 6.40 and 6.39 ms. The suite
also verifies recovery from real native allocation failure and
heap-budget exhaustion.

## Boxed aggregate storage

`Box<T>` can own an initialized copyable struct or enum, including wide
variants and nested records. The allocation uses the same checked layout
as scoped typed storage, and ownership transfer keeps the one-word ABI.
Differential tests verify that mutating the original value cannot change
the stored copy, that loans can replace the active variant, and that a
40-byte wide variant charges and releases exactly 40 bytes.

The [30 paired headless controls](benchmarks/application/box-aggregate-headless.json)
produced byte-identical scalar and hosted stream executables. Median cold
builds were 16.05 to 15.76 ms and 15.43 to 15.20 ms, respectively. These
controls do not exercise aggregate allocation.

## Lexical loans from boxes

Shared and exclusive lexical loans expose a live box as a length-one
slice. Owners can move again when the loan ends. The shared verifier
tracks derived addresses and rejects stale access, conflicting loans,
and destruction while a loan is live. The project session test verifies
rollback of a conflicting edit, refresh of a valid body, and a native
build from the accepted revision.

The [30 paired headless controls](benchmarks/application/box-loans-headless.json)
produced byte-identical executables. Median cold builds were 8.81 ms
for both scalar lanes and 13.00 to 12.91 ms for hosted streams. CHIP-8
and UTF-8 passed their reference, interpreter and native controls.

## Transferable typed heap ownership

`Box<T>` owns one initialized integer or boolean. It can move across
blocks and calls, return by value, replace another owner, or be destroyed
early. Ordinary exits release unmoved owners and restore the project heap
budget. Opening a box consumes it and transfers its storage into a
lexical mutable slice. Workspace tests verify both optimized and
unoptimized shared IR, independent reference execution, Cranelift, LLVM,
and mixed calls. A native test also forces allocator failure under a
Linux address-space limit, then verifies that allocation succeeds again
after unwinding the live owners through ordinary returns.

The [30 paired headless controls](benchmarks/application/box-headless.json)
produced byte-identical scalar and hosted stream executables compared
with `5a85703`. Median cold build time was 9.63 to 9.58 ms for the
scalar and 13.40 to 13.58 ms for the stream fixture. Startup medians
were 169 to 171 µs and 176 to 177 µs, respectively. These are controls
for programs without boxes.

## Named lexical slice bindings

`let window = &data[start..]` and `let window = &mut data[start..]` bind a
slice until the enclosing block exits. They elaborate to the same checked
scopes as `with`. Tests cover bounds, parent permissions, nested loans,
escape rejection, and mutation through the original storage. The
[paired headless controls](benchmarks/application/named-slice-headless.json)
emitted byte-identical executables.

## Length calls and tail-position scopes

Arrays and slices accept `.len()` as another spelling of `.len`. A final
`with` can return a value through its shared, exclusive, split, allocation,
or allocation-failure body. The existing lowering still performs scope
cleanup. Both unchanged Segel suffix-sum declarations validated after these
changes in the [local replay](benchmarks/llm-devcost/end-to-end.md#scoped-slice-authoring-screen).
The [paired headless controls](benchmarks/application/slice-learnability-headless.json)
emitted byte-identical executables.

## Affine moves in the reference evaluator

The evaluator consumes a moved affine local and rejects subsequent reads
until the slot is initialized again. Copyable field projections preserve
the enclosing local. A hand-built core fixture tests both paths independently
of frontend and IR move checking.

## Lexically scoped slice views

`with &mut buffer[start..] as window` checks and binds a view once for
the block. A shared borrow can use the same syntax with `&`. The checker
enforces the parent loan, and the model releases the view on all block exits.
Tests cover nested loans, forbidden aliasing and escape, loop exits, result
propagation, and trap precedence on native and interpreter routes.
The [paired headless controls](benchmarks/application/scoped-slice-headless.json)
emitted byte-identical executables.

## Heap limits in semantic context

Project discovery and focused signature queries return the configured
live heap budget and per-allocation byte limit. The same checked revision
supplies those limits to validation and native linking.

## UTF-8 scalar encoding and backward cursors

The UTF-8 module can encode a scalar into caller storage and decode the
scalar ending at a byte offset. The cursor inspects up to four bytes,
and a failed encoding leaves the buffer unchanged. Differential tests
compare the emitted bytes with Rust's `char::encode_utf8`. The standalone
stream validator emitted byte-identical executables on all four tested
native profiles and passed its sustained and malformed-input controls.

## Byte literals as shared slice arguments

A byte string can directly supply a shared `&[u8]` argument. The frontend
uses read-only fixed storage initialized on function entry, charged against
the same limit as named arrays. The [text buffer example](stdlib/examples/text-buffer.sg)
now uses 106 fewer source bytes. Its executable size stayed the same on
all four tested native profiles, and each printed the same UTF-8 output
under a 512 KiB stack limit. The [paired headless controls](benchmarks/application/byte-literal-headless.json)
emitted byte-identical executables.

## Open-ended slice borrows

Slice borrows may omit either bound. The frontend supplies zero and the
length of the named array or view. Existing checked borrows preserve
evaluation order, trap attribution, and loan rules. Two [archived edits](benchmarks/llm-devcost/results/project-open-slice-replay.json)
now reach type checking and still fail on signed indices.

## Reachable native functions

Shared builds emit functions reachable from the entry through verified
direct calls. All functions remain available for checking and semantic
sessions. The [paired comparison](benchmarks/application/README.md#shared-executable-reachability)
lowered median build time from 44.00 to 10.36 ms on a synthetic program
with 1,000 unused library functions. The scalar control was byte-identical.

## UTF-8 text buffer edits

`text::replace` inserts, deletes, and replaces UTF-8 in caller-owned storage.
It validates both byte sequences, scalar boundaries, and capacity before
writing. A `String::replace_range` oracle covers 108 successful edits, and
eight rejected edits preserve every byte. The [three-module text buffer](stdlib/text-buffer.sgproject)
passes on the native routes and under one-byte interpreter writes. Separating
the editing library from `utf8` keeps the standalone validator byte-identical.

## Explicit allocation initializers

`with core::alloc<T>(count, initial)` fills scoped storage with a copyable
value. The initializer runs once on the successful allocation path.
The existing checked loop and scope cleanup handle filling and early
propagation, with no new runtime entry point. The [paired headless controls](benchmarks/application/allocation-initializer-headless.json)
emitted byte-identical executables.

## Scoped enum storage

Typed scratch buffers accept copyable enums and copyable structs containing
enums. Zero-initialization selects each enum's first variant and recursively
initializes its payload. Differential tests cover inline and wide layouts,
by-value snapshots during mutation, and borrowed access across a mixed
Cranelift and LLVM call. The [paired headless controls](benchmarks/application/scoped-enum-storage-headless.json)
emitted byte-identical executables.

## Project heap budgets

The optional `.sgproject` `heap_budget` limits simultaneous live
allocation bytes across calls. Allocation failure takes the existing
fallback or trap path. Differential tests exercise exact limits,
zero-sized requests, early release, and release during propagation.
Project sessions preserve the budget across body edits. In 30
[paired headless trials](benchmarks/application/heap-budget-headless.json)
against `4615361`, the scalar and hosted stdio controls emitted
byte-identical executables with the budget omitted.

## Lossless integer comparisons

Integer comparisons can widen the narrower operand when its entire range
fits the other operand's type. Both operands retain their original
evaluation width and trap order. The [isolated nibble comparison replay](benchmarks/llm-devcost/results/typed-scratch-comparison-replay.json)
now passes checking and native validation. The complete model responses
remain failed trials. The [paired controls](benchmarks/application/comparison-headless.json)
emitted byte-identical executables.

## UTF-8 prefix scanning

`complete_prefix` validates a stream window and reports the consumed
bytes and scalar count. It preserves incomplete suffixes for the caller.
The [paired native comparison](benchmarks/streams/README.md#streaming-utf-8-validation)
measured shared Cranelift medians of 1.69 ms for ASCII and 11.84 ms for
mixed text, down from 17.92 and 19.82 ms. The Rust control remained
faster at 1.01 and 3.10 ms.

## UTF-8 text processing

The [UTF-8 library](stdlib/utf8.sg) decodes scalar values and counts
them on borrowed bytes. The streaming example validates stdin with a
1,024-byte buffer and reports malformed and incomplete input separately.
Differential tests compare the decoder with Rust's standard UTF-8
validator. The [streaming verifier](stdlib/examples/verify_utf8.py)
checks partial reads in both interpreter modes and every Unicode scalar
value on four native routes under a 512 KiB stack limit.

## Wide enum destination construction

The shared native adapters build a returned variant directly in
caller-owned storage. A wide call can write to its destination local
after its arguments have been captured. The interpreter also uses the
local destination. On the [wide-variant workload](benchmarks/hybrid/README.md#wide-enum-return-storage),
shared Cranelift median runtime changed from 44.50 to 32.15 ms over
16 measured blocks per compiler. Whole-program LLVM remained at 1.56 ms.

## Unified struct and enum layout

Structs can contain enum fields with inline or wide payloads. Checking
and IR verification use one layout evaluator for both types. It
derives offsets, alignment, padding, copyability, and nesting bounds,
including for graphs that alternate between structs and enums.
Differential tests cover field replacement, snapshots, and mixed calls.
The [paired headless controls](benchmarks/application/aggregate-layout-headless.json)
against `15230a4` produced byte-identical executables.

## Copyable variants in arrays and slices

Fixed arrays and slice arguments accept copyable enum values.
Interpreter batches can supply variant objects and inspect mutations.
Differential tests cover inline and wide layouts, array equality,
mutable reborrows, and capturing an element before a later argument
changes the array. The [paired headless controls](benchmarks/application/enum-array-headless.json)
against `88acc4c` emitted byte-identical executables.

## Affine variant payloads

`Option`, `Result`, and nominal enums inherit move-only behavior from
their payloads. Matching and propagation transfer affine payloads after
checking the active tag. Differential tests cover both register and
wide aggregate forms, scoped release during propagation, and mixed
Cranelift and LLVM calls. The [paired headless comparison](benchmarks/application/affine-enum-headless.json)
against `b058885` includes the affine field and variant changes. The
control executables were byte-identical, with build medians of
8.89 versus 8.84 ms for scalar and 13.23 versus 13.34 ms for stdio.

## Affine fields in structs

A struct inherits move-only behavior from any affine field. Construction,
field replacement, and whole-value transfers preserve that behavior in
shared IR. Copyable descendants can be projected through a local or
temporary. The compiler rejects extracting an affine field by itself.
The mixed-backend test transfers a padded nested struct across both call
directions. The [paired control](benchmarks/application/nested-affine-headless.json)
against `b058885` emitted byte-identical headless executables.

## Verified affine transfers

Shared IR represents a consuming local read explicitly. The verifier
rejects a second transfer through a local or register, including moves
separated by calls or control-flow joins. Direct field projections keep
the local available, and interpreter failure reports omit moved locals.
The [paired headless comparison](benchmarks/application/affine-ir-headless.json)
against `e8dac84` emitted byte-identical controls. Median build times
were 8.75 and 12.33 ms at baseline and 8.98 and 12.64 ms with the IR change.

## Affine local availability

Non-copyable locals have path-sensitive move checking. A move in one arm
does not affect a mutually exclusive arm. At joins and loop backedges, a
use requires an available owner on every incoming normal path. A whole
assignment can reinitialize a moved local. Copyable field reads leave
their owner available. Non-copyable elements in arrays and slices and
non-copyable struct fields are rejected pending partial-move semantics.

## Recoverable scoped allocation

A scoped allocation can use `else` to handle a failed request.
The shared IR verifier makes the owner available only on the successful
edge, so failure paths can recover without accessing or releasing a live
buffer. The native differential suite covers configured limits, genuine
allocator failure under a 12,000 KiB process memory limit, mixed-backend
calls, and traps that occur while evaluating the count.

The [headless comparison](benchmarks/application/allocation-recovery-headless.json)
measured the typed-allocation and recovery changes together against
`bd79d6d`. Both control executables were byte-identical. Median build
times changed from 16.76 to 17.19 ms for the scalar control and from
18.47 to 18.30 ms for the stdio control.

## Typed scoped storage

`with core::alloc<T>(count)` allocates zero-initialized typed scratch
storage for scalars and copyable structs. Bounds and reborrows use elements.
Allocation, release, and quota checks use bytes, including struct padding.
The [scratch example](examples/typed-scratch.sg) checks split mutable
views, aggregate snapshots, and early release in the reference evaluator,
both interpreter modes, Cranelift, and LLVM.

The cleanup control uses 128 KiB buffers under a 140,000-byte interpreter
limit and a 12,000 KiB native virtual-memory limit. It covers breaks,
continues, returns, and explicit release with byte and typed buffers.
The [paired headless control](benchmarks/application/typed-allocation-headless.json)
emitted identical scalar and stdio executables against `bd79d6d`.
Median build times changed from 16.28 to 15.99 ms and from 16.66 to
16.88 ms respectively. The scoped interface traps on allocation failure.

## Wide copyable enum values

Wide variants use verified fixed-size storage through the shared interpreter,
Cranelift, and LLVM. Nested `Result` and `Option` values, aggregate error
propagation, and mixed-backend calls match the independent evaluator.
Closed generic delimiters can be adjacent in source. Small enums retain
their existing register ABI.

The paired [headless control](benchmarks/application/wide-enum-headless.json)
compared release builds against `87f8a99` using the [application benchmark
runner](benchmarks/application/measure_headless.py). The scalar and hosted
stdio executables were byte-identical across revisions at 5,928 and 9,296
bytes. Median build times were 15.10 and 18.01 ms at the baseline and 15.16
and 17.69 ms with the enum change. CHIP-8 passed 54 directed cases per native
profile, three pixel-exact ROM checks per profile, and the scripted
interpreter and reference evaluator controls.

## Hosted stream vector stores

The uppercase kernel now writes its selected value once per byte.
The prior LLVM code performed packed comparisons followed by individual
conditional byte stores. After the change, LLVM stores whole vectors.
The four-form store and arithmetic ablation reduced median LLVM runtime
from 14.86 ms to 3.85 ms on the hosted stream fixture, while shared
Cranelift remained near 47 ms. The benchmark checked the full output
and the partial-write behavior.
[Stream ablation](benchmarks/streams/README.md#use-a-whole-vector-store-for-uppercase-conversion).

## Native object reuse and bounded discovery

The persistent project session can compile and link its accepted revision
at a launcher-configured path, reusing an exact LLVM object when the
emitted partition and compiler identity match. At 4,100 generated
functions, an outside-island edit rebuilt in 106.46 ms and an inside edit
in 135.64 ms. A prefix lookup in the 100,000-function session took
25.6 µs after the initial index and 17 checked body edits.
[Native cache measurements](benchmarks/structs/README.md#process-local-llvm-object-reuse) ·
[Function discovery](benchmarks/session/README.md#bounded-function-discovery).

## Persistent project MCP

The project server exposes named context, atomic cross-module edits,
first-failure IR suites, and native compilation of the accepted
revision. The isolated control verifies rejection, rollback, publication,
and held-out execution. In the third GLM-5.3-Flash attempt, four tool
calls repaired two binary-decoder bodies and produced an executable
that passed 51 independent hidden records. The earlier trials exposed
an import mistake and a build subprocess limit failure.
[Project setup](docs/opencode-project.md) ·
[Raw hosted results](benchmarks/llm-devcost/opencode.md#binary-decoder-project-maintenance).

## Checked record windows

Verified IR uses a checked record-end comparison to prove subsequent
constant-offset byte and word accesses within the same view. The ordered
arithmetic guards remain in IR. In eighteen paired binary-parser runs,
shared Cranelift improved from 9.93 to 4.84 ms, with established
Cranelift at 8.60 ms. Both versions emitted identical shared Cranelift
executables for the hosted stream control.
[Measurements and reproduction](benchmarks/binary/shared-window-proof.json).

## Integrated LLVM islands

The native compiler selects a bounded LLVM island directly from verified IR.
It starts at an explicit root, considers immediate callees and a unique
caller, and respects explicit backend and optimization choices. Twelve
paired measurements at each scale verified the packet-table oracle and
produced identical executables for the integrated and externally designated
islands. At 4,099 generated declarations, the integrated build took
180.41 ms versus 196.48 ms for whole LLVM, and both ran in about 3 ms.
[Measurements and reproduction](benchmarks/structs/README.md#integrated-adjacent-llvm-island).

## OpenCode and aggregate consolidation

OpenCode 2.5.1 ran tool-denied generation and separate constrained agent
pilots. GLM-5.3-Flash validated all five scalar tasks in each source and
named-body lane and passed the VM maintenance task in all three matched
workflows. Prefix construction passed four of five. A bounded
conditional-value elaboration recovered the fifth candidate and a fresh
trial passed. An MCP agent completed one typed obligation by querying
context, filling the hole, and testing it before an independent native
holdout. The single-repetition controls still favored Rust on reported
tokens and wall time. [OpenCode results](benchmarks/llm-devcost/opencode.md).

Field-boundary copies moved shared Cranelift ahead of established
Cranelift on the padded packet-table case, with 4.61 ms versus 5.42 ms.
The bounded island prototype added the loop's unique caller and matched
whole-LLVM runtime while reducing LLVM input from 114,356 to 10,634
bytes. Its build remained slower. [Native results](benchmarks/structs/README.md).

## December 11 generation and shared IR validation

The audit began at clean local and remote `98d2c2a`. All 174 baseline
workspace tests passed with all features enabled. The expanded differential
suite also ran the established fixtures through both shared interpreter
modes, shared Cranelift and LLVM. All 72 native differential tests passed.
The reference evaluator handles unpacked enum payloads. Both native routes
refuse that layout safely. [Compiler audit](design/compiler-architecture.md#optimization-and-validation).

The 40-response failure audit found transfer from Rust and JavaScript
behind every first parse failure. The verified example and JSON Schema
pilot each produced two checked bodies on 20 attempts. None passed its
interpreter tests. A matched llama.cpp grammar pair improved checked
bodies from 7 to 8 out of 12 attempts, with two timeouts and no validated
task. Scoped typed holes let Qwen complete the frame expression on both
source and graph routes. The corresponding saturation expression still
failed, and DeepSeek completed neither task.
[Failure audit](benchmarks/llm-devcost/failure-audit.md).
[Paired local trials](benchmarks/llm-devcost/README.md).
[Typed fragment trials](benchmarks/construction/results/qwen25-3b-fragment-uint.json).

Source and project sessions accept a whole-body transaction by checked
function name and revision. Construction sessions execute shared IR and
refresh changed functions after a closed body edit. The 8,000-function
synthetic graph reduced median edit-plus-IR-test latency from 8.09 to
0.195 ms with roughly 9 MiB additional resident memory. IR batches can
return only the first failure and skip later cases.
[Graph refresh](benchmarks/construction/README.md#refreshing-an-interpreter-after-a-body-edit).
[Session measurements](benchmarks/session/README.md#compact-failure-feedback).

Shared native adapters now construct an immediately returned wide
aggregate in the caller's result slot. On the packet-table fixture,
shared Cranelift fell from 40.68 to 33.28 ms and remained slower than the
established 19.29 ms route. The default stays on established Cranelift.
The remaining wide-aggregate copies and cross-function optimization
boundary are candidates for the next performance experiment.
[Packet-table measurements](benchmarks/structs/packet-backend-replicate-2810909.json).

The first original-VM maintenance task adds a byte-splice instruction.
Trusted Segel and Rust implementations passed the guest program and
memory-state oracle. Qwen completed none of the 12 paired trials,
including an ablation with a disjoint I/O example. A 13-record corpus seed
separates training and evaluation records and verifies accepted programs,
corrected diagnostics, and construction traces against executable oracles.
[VM trials](benchmarks/llm-devcost/opencode.md#controlled-generation).
[Verified corpus](benchmarks/llm-devcost/corpus/README.md).

## December 10 compiler audit

The active baseline was `3545cc2`. Its default workspace tests passed.
The all-feature run passed with 13 tests ignored. The divergent history at
`7495d42` is preserved on `audit/recovered-shared-ir`. A clean all-feature
build of that revision reproduced 32 failures in the native differential
suite after the shared path became the default. The work-in-progress stash
remains available.

Shared IR now uses typed dense values, explicit ordered checks and verified
control flow. The scalar and fixed-array profile runs through Cranelift,
LLVM, and a direct interpreter. Mixed builds lower once and use a common
scalar ABI. The CLI passes through backend overrides, accepts direct LLVM
selection in feature-enabled builds, and exposes text/JSON IR inspection and
versioned function testing in sessions. CI exercises those routes.

The differential suite compares 10,000 deterministic scalar inputs with the
reference evaluator and both interpreter modes, then checks accumulated results
through both native backends and both directions of mixed calls. Targeted cases
check exact trap bytes, bounds before right-hand effects, short-circuiting,
signed widths, saturation, and postconditions. The established Cranelift path
remains the default while shared IR coverage expands.

The audit reproduced and repaired an allocation defect in the default
path. Core format 13 preserves the checked body of `with core::alloc`.
Allocation checks the requested size and starts with zero-filled bytes.
The frontend rejects invalid releases and possibly freed paths. The
established native path releases buffers on normal exit, early free,
return, propagation, break, and continue. A differential regression
exercises these paths under a 12 MiB process address-space limit.
[Baseline methodology and results](benchmarks/local/compiler-audit.md).

Shared IR now allocates zeroed scoped byte buffers through both native
backends and the interpreter. It represents cleanup on each outgoing
control-flow path explicitly. The verifier checks that allocation-derived
views and addresses remain live at each use and that returns release
all owners. The 12 MiB native cleanup regression runs through shared
Cranelift, LLVM and mixed builds. Both interpreter modes run the same
fixture with a 140,000-byte memory budget. Hosted tests also transfer
binary data through allocated memory with simulated and actual streams.


Scalar source and project sessions now check only touched function bodies
when a transaction preserves source offsets and existing interfaces. The
session retains its function index and replaces only changed IR functions in
already initialized interpreters. The dependency-graph pilot validated the
published result after a leaf edit in 1,000-, 10,000-, and 100,000-function
projects. The 100,000-function case went from a 305.0 ms median edit to
0.021 ms across seven edits, including an 18.3 ms first edit to prepare the
function index. These figures apply to same-width scalar-body transactions.
Edits which can affect global interfaces, nominal types or source offsets
used the full checker in that pilot. [Session measurements](benchmarks/session/README.md).


Shared IR now supports read-only and mutable scalar slices, including ranged
reborrows, word accesses and disjoint splits. Both native backends pass pointer
and length as consecutive ABI arguments. Mixed calls exercise a view split
across register and stack positions. Direct interpreter batches accept typed
JSON array inputs or hex-encoded byte inputs and can validate mutable memory
even after a trap. Array fills and comparisons cover LLVM's freestanding
memory calls. The initial scalar and fixed-frame pilot found no runtime
benefit from LLVM or hybrid selection. [Backend measurements](benchmarks/hybrid/README.md).


The native aggregate audit found that small packed structs used full
eight-byte array accesses even when elements occupied fewer bytes. A packed
struct stored as a nested field could also be mistaken for a pointer.
The established backend now uses the same layout decision for ABI and exact
memory reads and writes. The reference evaluator preserves structured enum
payloads at matches and propagation. Native builds diagnose unpacked struct
payload declarations until a return-safe inline enum layout is implemented.
The baseline executable incorrectly returned 42 after retaining an earlier
payload whose value should have been 21.


Shared IR explicit initializers now write arrays at their declared stride
after evaluating their elements in source order. Verification checks definite
initialization of locals and arrays along reachable paths before a backend
can read or borrow them. The legacy frontend also indexes move state by
scalar slot, including contract result and synthetic loop slots.


Shared IR now supports packed scalar-field structs in function arguments and
results, fixed arrays and slices. Calls carry one 64-bit word. Array and slice
memory use the exact declared layout size. Differential tests cover packed
values across both mixed-backend call directions, two-byte array elements,
mutable slice updates, source-order field initialization and bounds traps.
The CLI accepts named fields for packed interpreter inputs and returns named
fields in result values and mutable slice snapshots.

Shared IR now handles enum construction, equality, pattern matching and
`?` propagation with scalar, packed struct and tag-only enum payloads.
Native calls pass separate payload and tag words. The recursive mixed
test puts those words on opposite sides of the integer register limit and
verifies propagation into a different result type. The interpreter batch
API accepts named variants and typed structured replies. The two inherited
LLVM enum tests now run and assert observable results.

The packed-record benchmark measured a 25% reduction in runtime with a
mixed build and an approximately 20 ms increase in build time compared
with shared Cranelift. The measured workload pays back after about 15
executions at those medians.
[Packed workload and raw results](benchmarks/hybrid/README.md#packed-records).

The shared optimizer tracks conservative upper bounds on integer bit
patterns. It removes fixed-array address checks when the entire access
fits, including multi-byte word accesses and masked dynamic indices.
The verifier recomputes each proof before an adapter can use it. Bounds
tests cover branch-local assignments, signed widening, and a word access
that crosses the end of a byte buffer.

Interpreter batches now optionally report a bounded trace, per-case
block coverage, and initialized IR locals in the failing frame. The CLI
and persistent sessions return the same observations for the same checked
revision and optimization mode. Batches can lower fuel, frame-depth,
and memory ceilings per call while reusing the validated interpreter.

Division, remainder and shifts now use checked IR operations. The verifier
rejects partial operations in the total binary opcode and requires a full
`usize` shift count. The interpreter and both native adapters use the same
ordered checks for zero divisors, signed overflow, and out-of-range shifts.
Alongside the 10,000 scalar cases, 2,048 deterministic aggregate cases now
compare the reference, both interpreter modes, Cranelift, LLVM, and mixed
builds. They combine packed records, enum payloads, signed saturation,
mutable reborrows, and unchanged records adjacent to the borrowed range.

The shared path now passes and returns nested, padded structs by value,
including elements of fixed arrays and slices. Cranelift and LLVM use a
caller-owned result slot and read-only argument snapshots for layouts
that need more than the packed representation. The verifier checks field
offsets, alignment, size, and recursive layout dependencies. The final
inherited ignored LLVM test now runs, and mixed tests cover recursive
wide returns, nested mutation, and neighboring slice elements.
Field reads and writes on memory-backed structs now use one verified path
to the selected field. A compound update reads the old field before
evaluating its right-hand side, and writing one field leaves the other
bytes alone. A read of a nested struct still captures a value snapshot.
Assignments from wide struct calls now use the destination local as the
return slot. Arguments still finish evaluation and capture any required
snapshots before the call. Mixed calls and self-assignment exercise the
same ABI, and the verifier checks the destination layout.

Scalar body edits in a session can now grow or shrink without rechecking
untouched functions. The transaction checks changed bodies before publishing
the revision and updates source positions in shifted declarations. Cached IR
keeps its instructions and receives the new span offsets. Tests compare
division trap locations with a fresh check in the model, persistent
interpreter, and both native backends.

Body-only transactions now reuse the checked name scopes and type
layouts in nominal and hosted projects. An existing prelude enum
application keeps its ID during the transaction. A newly used application
or an interface edit triggers a full project check. Tests cover atomic
changes to an imported struct-producing function and a hosted caller
with both interpreter variants already initialized.

Manifest-granted streams now lower to a typed shared IR transfer. A
capability operand must come from the function's declared grants.
Native calls erase capability operands and use the same read/write ABI.
Interpreter tests can supply partial transfers and closed output and
compare stdout. Differential tests cover interruptions, reborrowed write
suffixes, bounds traps before I/O, and empty transfers without a host call.

The shared optimizer also carries a checked `index < view.len` fact
along the branch where it holds. A write to the index invalidates it.
The proof applies to single-element addresses in the same view. The
verifier recomputes it and rejects annotations for wider word accesses,
other views, and indices modified after the check.

Shared native builds now plan imports and exports in one pass over direct
calls across backend and optimization groups. Both adapters keep functions
local to their object unless another group calls them or the function is
the program entry. LLVM can discard a private helper after inlining it.

## Historical snapshot at 02d16d5f

This research prototype accepts one `.sg` module or a closed local project. It supports fixed-width integers, booleans, unit, checked arithmetic, bit operations, integer conversions, explicit function signatures, contracts, and ordinary control flow. Fixed arrays, byte strings, slice parameters and ranged argument borrows support caller-owned buffers and endian word access. Copyable nested structs support by-value calls, field mutation, arrays and slice parameters. Nominal enums support scalar and payloadless-enum payloads, exhaustive matches, the prelude `Option` and `Result`, and `?` propagation. The reference evaluator and the Cranelift x86-64 backend use the same checked core.

The current slice does **not** implement external packages, stored or returned references, general lifetimes or generics, Unicode text strings, general host capabilities or effects beyond manifest-granted standard streams, concurrency, user FFI, or user-defined destructors. Fallible owned byte buffers (`core::alloc`/`free`), non-copyable aggregates (`struct noncopy`), and aggregate enum payloads are implemented. The design documents describe the larger target v0; see the [roadmap](design/roadmap.md) and [language specification](design/language-specification.md).

The workspace tests, formatting check and clippy check pass. The scalar checksum, packet-table, binary-parser, hosted-stream, byte-initializer, session and deterministic construction pilots were rerun at compiler `02d16d5f`; their current numbers are in the [benchmark directories](benchmarks) and supersede earlier pilots where the compiler changed. The authoring and whole-program token counts reproduced with the pinned vocabularies. The first local-model generation pilot ran six language lanes and produced no validated model candidate for its record-decoding task in two attempts. [Historical pilot](benchmarks/generation/README.md).

## Semantic construction

The experimental `segel construct` session accepts typed incomplete snapshots and validated edits to named entities. `segel build-graph` reopens a closed snapshot and compiles it through the existing native backend. The profile supports scalar computations, calls, conditional branches, ordered range folds, checked contracts and bitfield extraction. A model can fill a typed hole with an ordinary scalar expression, and a bounded reference probe can report concrete mismatches and runtime traps. Indexed result-type queries and body-local checking have paired measurements. The sustained native kernel produces the same optimized ELF as the source lane. [Construction benchmarks](benchmarks/construction/README.md). [Construction specification](design/construction-specification.md), [architecture reassessment](design/llm-native-reassessment.md).

## Design baseline

The initial research and the surface revision are recorded in [the design review](design/review.md). The checked-in historical corpus retains its original contents and tokenizer counts. Its Segel sources now use `.sg` consistently.

## Executable reference model

The Rust workspace separates shared core data types from their independent evaluator. Initial coverage includes scalar arithmetic, calls, short-circuiting, and loop control. The exhaustive byte tests compare 655,360 operations against Rust’s integer primitives, and five core fixture tests pass. The model consumes versioned core fixtures directly, without the eventual parser, type checker, optimizer or native code generator. See [core fixtures](fixtures/core/README.md) for the format and current scope.

## Scalar source frontend

The compiler accepts one `.sg` module or a closed local project in the scalar profile. It checks fixed-width integers, booleans and unit, explicit signatures, recursive calls, typed local inference, casts, checked and wrapping arithmetic, lexical visibility, mutability and return paths. It elaborates expression bodies, grouped locals, compound assignments and range loops to the reference core. The CLI exposes checking and reference execution, including source-ranged JSON check diagnostics.

Thirty-five frontend integration tests cover positive programs, a 13-case stable-rejection table, trap attribution, contracts, arrays, slices, guards, view iteration, range inference, enums, matching, propagation and a bounded-depth regression. The full M1 and M2 gates remain open for packages, non-copyable aggregates, general ownership, effects, host capabilities and broader conformance.

## Native scalar path

`segel build file.sg -o program` produces a static x86-64 Linux ELF through Cranelift 0.138.1 and the system C compiler driver as assembler/linker. `--no-opt` selects the control backend profile. Both profiles are checked before code generation and preserve trap kind and source byte span. The native adapter is private to this profile and a failed build leaves an existing destination in place.

Validated both profiles against the reference model for scalar control flow, calls, first-trap behavior and 1,200 deterministic arithmetic cases. The example ELF has no dynamic section, an NX stack, and exits with status 115. This is a vertical slice of M3a. The 10,000-program gate and aggregate, ownership and package work are still open.

## Scalar contracts and resource limits

The checker accepts total scalar `requires` and `ensures` clauses. It evaluates preconditions on entry and postconditions on explicit and implicit normal returns. The model and optimized and unoptimized binaries agree on clause trap sites. Combined expression and function recursion in the bounded model now yields a resource diagnostic instead of consuming unbounded Rust stack.

## Fixed local arrays

The source frontend, reference evaluator and native backend support fixed local arrays of scalar elements, including empty arrays, checked indexing, statically known lengths and compound element assignment. The native backend bounds-checks before address calculation and before evaluating the right-hand side of a write. Array slots are stack-resident in native code, with a checked 64 KiB per-function array storage limit. Differential tests exercise empty bounds, overflowing updates and trap precedence. [Histogram example](examples/histogram.sg).

## Single-transfer guards

The parser accepts one unbraced `return`, `continue`, or `break` after a parenthesized `if` condition and uses the existing checked branch representation. Braces are required for conditional `else` branches and other bodies. Reference and native differential tests cover early returns, skipped traps, loop latches and the invalid structural forms. Two complete authored examples saved two source tokens per guard across each measured tokenizer.

## Scalar benchmark pilot

An independent checksum oracle verified Segel, Rust, Goose, C, C++ and Zig executables plus handwritten LLVM and QBE controls. The first pilot at revision `3a7d351` measured a Segel build median of 8.46 ms and an executable median of 19.72 ms. A rerun at `60bf7d3a` measured 9.70 ms and 19.13 ms. The refreshed run at `02d16d5f` measured 8.77 ms and 19.27 ms, with a 6.91 MiB compiler peak and a 12 KiB executable peak. The linked binary exposed a redundant overflow guard on the range induction latch. The [pilot measurements](benchmarks/scalar/README.md) retain current and initial raw samples, commands, toolchains, CPU state and comparison limits.

## Expanded native workloads

The packet-table pilot exercises checked nested structs and exclusive slice updates. At `02d16d5f` the optimized Segel program built in 8.69 ms, ran in 5.42 ms and produced a 5,888-byte executable, against a 1.98–3.19 ms runtime range for Goose, Rust and C. The two-module binary parser exercises endian loads, rotations, wrapping addition and cross-module struct returns; it built in 9.24 ms, ran in 5.94 ms and produced a 6,200-byte executable, with the single-file control within 0.03 ms. The hosted stream filter moved 8 MiB through 16 KiB transfers and ran in 36.77 ms with a 32 KiB peak, exposing the absence of vectorized bulk transformation. The fixed-byte initializer pilot showed the 4,097-byte byte-string table building in 7.73 ms and 13,032 bytes, against 16.36 ms and 37,376 bytes for element-wise initialization. Each pilot uses an independent oracle and retained raw samples. [Benchmark index](benchmarks/README.md).

## Range latch proof

A counted-loop latch increments only when its immutable index is below the cached, representable bound. The frontend now emits the equivalent nontrapping increment for that internal operation. Signed and unsigned endpoint fixtures match the model in both native modes. The checksum benchmark's entry function shrank from 132 to 88 bytes. Paired execution medians were effectively unchanged. [Range proof measurements](benchmarks/scalar/range-proof-results.json).

## Checked slice parameters

Shared and mutable slice parameters now borrow fixed local arrays, with typed forwarding and explicit reborrows. The checker rejects incompatible temporary loans throughout the enclosing expression and checks both operand order and indexed destination reservations. Native calls pass a base and a length and check dynamic indices before constructing addresses. The original core-form mask-and-sum corpus program now passes the independent model and both native profiles. Stored or returned references, split views and host capabilities remain outside this implementation slice.

## Bounded view iteration

The frontend lowers copy iteration and exclusive per-element iteration over slice parameters to cached-length counted loops. An exclusive loop suspends the original view, and a shared loop disallows extending mutation authority through the source. An iteration reference cannot escape its body. Both the original core and surface mask-and-sum corpus programs now pass the reference and both native profiles.

## Versioned compiler session

`segel session` provides validated in-memory edit transactions, structured diagnostics and function symbols with UTF-8 byte ranges. It rejects stale revisions and malformed or mismatched ranges without changing the document. Hot checks reuse the validated snapshot. On the current 1,001-function pilot, fresh checks took 1.729 ms median and cached checks took 0.025 ms median. Checked edits still rechecked the whole document and took 0.860 ms median; the initial open took 1.716 ms in the representative run, and the session process peaked at 7,704 KiB. These numbers supersede the earlier `60bf7d3a` run (2.93/0.054/1.45/3.18 ms) and the earlier smaller-checker pilot (1.515/0.027/0.742 ms). [Session protocol](design/llm-integration.md#implemented-local-session-protocol), [raw measurements](benchmarks/session/README.md).

## Fixed array authoring

Local fixed arrays accept inferred lengths, repeat initializers and typed integer literals. Direct fixed-array iteration holds shared or exclusive permissions according to the loop form, and same-shape arrays of scalar elements support structural equality. Native repeat initialization evaluates its operand once and fills using a bounded loop. The paired histogram saves 21.1–22.2% of authored tokens on three vocabularies. [Authoring measurements](benchmarks/authoring/README.md).

## Contextual range inference

Free integer bounds infer an induction type from compatible uses, including typed calls, arithmetic contexts and array indices. Typed bounds retain priority. Conflicts diagnose the competing types, and the checker preserves explicit checked conversions between concrete integers. The sum example now passes its range index to `square` directly. [Authoring measurements](benchmarks/authoring/README.md).

## Contextual enums

Nominal enums and concrete prelude Option and Result applications can carry one scalar or payloadless enum. Context drives nested dotted constructors such as `.Err(.BadTag)`. Nullary constructors may omit parentheses. The interpreter and native profiles check the same frame program with both qualified and contextual spellings. The contextual form saves 17 tokens in each measured vocabulary. [Layout decision](design/decisions/011-nominal-enum-slice.md).

## Nominal pattern matching

Statement and value matches select one exhaustive enum arm and bind its scalar or payloadless-enum payload. The checker rejects duplicates, missing cases, incorrect payload shapes and qualifications for another enum. The native and reference tests cover nested error matches and confirm that only the selected arm runs.

## Result propagation

Postfix `?` unwraps a prelude `Result` on success and returns its error when the enclosing function has the same error type. Errors skip subsequent operands and go through the ordinary postcondition path. The [frame decoder](examples/frame.sg) passes the reference evaluator and both native profiles and uses 27.0–28.1% fewer source tokens than its explicit-match counterpart. The checked interchange advances to version 2 and the evaluator continues to read the original version 1 fixtures. [Implementation decision](design/decisions/011-nominal-enum-slice.md).

## Snapshot verification

- `cargo test --workspace --locked` passes 91 tests: 35 frontend, 31 native differential, 3 native stdio, 5 core-fixture, 2 model unit, 11 construction and 4 CLI tests.
- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings` pass.
- The scalar pilot was rerun at `02d16d5f` against GCC 16.2.1, Clang 23.1.3, Rust 1.99.0, Goose v2026.5, Zig 0.17.1 and QBE 1.3. The current table is in [benchmarks/scalar](benchmarks/scalar/README.md); the paired range-latch result is retained as a historical experiment.
- The packet-table, two-module binary-parser, hosted-stream and byte-initializer pilots were rerun at `02d16d5f` with their independent oracles. Current raw files and commands are in [structs](benchmarks/structs/README.md), [binary](benchmarks/binary/README.md), [streams](benchmarks/streams/README.md) and [bytes](benchmarks/bytes/README.md).
- The session pilot was rerun at `02d16d5f`; the representative raw run is in [benchmarks/session/results-02d16d5f.json](benchmarks/session/results-02d16d5f.json), and the earlier run is retained alongside it.
- The deterministic construction mechanisms, scale profiles and tokenizer counts were rerun at `02d16d5f`; the refreshed raw file is [mechanisms-02d16d5f.json](benchmarks/construction/results/mechanisms-02d16d5f.json). The earlier model records remain historical.
- The authoring and whole-program token counts reproduced the checked-in CSV files with tiktoken 0.12.0, tokenizers 0.22.1 and the pinned Qwen3-4B vocabulary.
- The twenty comparator programs for the four whole-program fixtures build and pass their test cases. At this revision the mask-and-sum core, surface and indexed Segel variants and the frame-decode core program check and evaluate; the remaining Segel drafts use constructs outside the implemented slice.
- The local-model generation pilot subsequently ran all six language lanes. All trusted controls passed the 160-case oracle. No generated candidate passed within two attempts. The raw records capture model tokens, compiler diagnostics, time and test outcomes. [Generation pilot](benchmarks/generation/README.md).

## Editor and conformance baseline

The supporting branch added binary search and bit manipulation examples, C and Rust references, an agent programming reference, and Zed and Tree-sitter integration. The merged grammar tests verify valid and invalid source files, compile all queries, and check outline and runnable captures. CI reproduces the C parser and verifies that Zed pins the exact canonical grammar tree published on `segel-grammar`. [Editor workflow](editors/zed/README.md).

## Binary literal and branch authoring

Decimal and hexadecimal integer tokens accept separators between digits and share the same checked representability rules. Unsuffixed forms also work for array lengths. Chained `else if` uses the existing branch representation and requires braces on each arm. The [packed frame decoder](examples/frame-word.sg) exercises both features, and differential tests cover overflow, malformed literals, skipped conditions, and trap order.


## Binary operations and word-addressed VM

Source and semantic fragments share checked bit extraction and insertion, wrapping and saturating arithmetic, full-width rotations and population count. The word-addressed VM has 16 registers, caller-owned RAM, typed failures and a bounded instruction budget. It exercises fetched instruction decoding, register and memory mutation, taken and untaken branches, and typed propagation across function calls. The native binary and reference evaluator agree on its success and error fixtures. [VM example](examples/vm.sg), [operation semantics](design/surface-specification.md#bit-operations-and-saturation).

## Copyable structs and packet table

The source compiler, independent reference evaluator and native backend support named nested structs with field projection, assignment, by-value calls and returns. Fixed arrays and slices over structs reuse the existing borrow rules. Native code lays out fields directly in stack storage and copies initialized fields at value boundaries. The packet-table example exercises struct-valued decode, checked table indexing, updates through an exclusive slice and a checksum over copied rows. The semantic interface can declare and inspect the same struct types, fill typed struct holes with ordinary source fragments and compile a closed graph. [Packet-table example](examples/packet-table.sg), [construction specification](design/construction-specification.md#struct-declarations-and-fragments).

## Local projects and visibility

The CLI accepts a versioned local manifest through `check`, `eval` and `build`. Projects resolve public functions, structs and enums before checking bodies. Types stay nominal across module boundaries and identical concrete prelude enum applications share an identity. The packet-table project exercises imported struct returns and checked slice updates. The compiler workflow builds and executes the project in both native modes. [Project example](examples/packet-project/project.sgproject), [manifest rules](design/language-specification.md#local-project-manifests).

## Endian byte buffers

Source and semantic construction support checked, unaligned little- and big-endian word access. The native backend uses one word-sized memory operation and byte-swaps big-endian values. The reference evaluator implements byte ordering independently. Differential tests cover unaligned access, exact boundaries, maximal offsets, and store bounds failure before value evaluation. Graph holes can inspect local byte buffers and fill a load with an ordinary source fragment. [Byte buffer example](examples/byte-buffer.sg), [construction protocol](design/construction-specification.md#byte-buffers-and-word-access).

## Ranged argument borrows

Callers can lend a checked half-open window of a fixed array or parameter view. Native calls reuse the existing pointer and length pair with no buffer copy. The reference evaluator tracks bounds relative to the shared backing storage. Existing whole-root loan checks govern every subrange. The native tests exercise nested byte windows, aggregate-field mutation, bounds and trap order. General view parameters remain a source feature. [Buffer-window example](examples/buffer-window.sg), [ranged arguments](design/surface-specification.md#ranged-argument-borrows).

## Fixed byte strings

Byte-string literals initialize fixed-size local arrays. Small literals use immediate native stores. Large literals lower through immutable data and a bounded word-copy loop with an exact byte tail. The construction protocol accepts byte-array initializers and checks their lengths through the source checker. Tests cover escapes, embedded zeros, high bytes, empty literals and long odd-size inputs. [Initializer pilot](benchmarks/bytes/README.md), [fixed byte strings](design/surface-specification.md#fixed-byte-strings).

## Fallible owned byte buffers

`with core::alloc(size) as buffer { ... }` allocates a mutable heap buffer of `size` bytes and binds it as an exclusive `u8` view inside the block. The buffer is freed on every block exit. `free(buffer)` releases it early. A size beyond the configured heap limit traps with `IoError::Other`. Borrows can access a live buffer, and allocated memory cannot escape its scope. [Example](examples/alloc-demo.sg), [allocated memory](design/surface-specification.md#fallible-scoped-buffers).

## Non-copyable aggregates

`struct noncopy Name { ... }` declares a struct that cannot be implicitly copied. Non-copyable structs can only be moved: assignment, argument passing, and return transfer ownership. The frontend statically tracks moved state and rejects use-after-move with diagnostic `S0115`. Copyable structs (the default) continue to support implicit copy. The `copyable` flag on `StructType` is part of core format 12. [Example](examples/noncopy.sg), [Ownership and core format 12](design/language-specification.md#4-storage-references-and-ownership).

## Aggregate enum payloads

Enum variants can now carry struct payloads in addition to scalar or payloadless-enum payloads. Variant payload types are resolved from the enum definition, and pattern matching binds the payload to a local variable. The `Value::Enum.payload` representation changed from `u64` to `Option<Box<Value>>` in core format 13 to accommodate struct payloads. [Aggregate enum payloads](design/language-specification.md#4-storage-references-and-ownership).

## Explicit integer conversions

Truncating and bit-preserving casts join checked numeric casts. The compiler validates widths and lowers the two representation casts to integer reduction or an unchanged machine value. Semantic fragments and structured snapshots carry the same conversion mode. Tests cover signed extrema, narrowing low bits, invalid widths and earlier operand traps. [Conversion semantics](design/surface-specification.md#explicit-integer-conversions).

## Hosted standard streams

Local manifests can grant stdin and stdout. Hosted functions pass opaque stream references and declare `effects(io)`. The stream filter uses a bounded stack buffer, a separate transformation module, and checked subranges for partial writes. Reference tests script interruptions and short replies. Native tests cover closed pipes, invalid bounds and exact binary output. Owned file handles and allocation remain open. [Stream project](examples/stream-project/project.sgproject), [stream pilot](benchmarks/streams/README.md).

## Checked project sessions

`segel session project.sgproject` loads a project with its stream authority, serves batched function context from a revision-local index, and validates atomic edits across modules. Project diagnostics and context use module-local offsets. Tests cover a rejected provider-only rename, the accepted provider-and-callers rename, and stale revision rejection. Each edit still rechecks the whole project. [Session protocol](design/llm-integration.md#implemented-local-session-protocol).

A hosted project revision can run in a bounded reference probe. A probe supplies bytes as input, captures output, and can restrict each transfer to exercise partial reads and writes. It uses the same checked capabilities and effect rules as native compilation.

## Bounds checks in collection loops

The native speed profile reuses the continuing iteration guard for loads and stores over the same fixed array or borrowed view. Branches retain the proof only across valid continuing edges. Tests cover index mutation, different views and loop exits. The hosted stream pilot measured a median paired decrease of 0.889 ms over 25 builds and runs. [Paired bounds results](benchmarks/streams/loop-bounds.json).

Single-byte literals such as `b'A'` and `b'\xFF'` produce ordinary `u8` values in source and semantic fragments. The shared lexer validates escapes and exactly one decoded byte. [Byte literal semantics](design/surface-specification.md#fixed-byte-strings).

## Hosted authoring and project measurements

The paired model pilot compared focused source replacements with checked project transactions and reference probes. Two local model families solved three of four tasks per lane with the final expression prompt. Both lanes used the same model token counts. The initial whole-body runs completed zero tasks. At `02d16d5f` a 201-module synthetic project returned two function bodies in 284 response bytes, checked a one-literal edit in 11.406 ms median, and queried the reset context index in a median 1.614 ms. [Model trials](benchmarks/streams/authoring/README.md), [project measurements](benchmarks/session/project-results-02d16d5f.json).
