# Segel

Segel is a research programming language and compiler for LLM-generated native systems software. Its objective is to minimize the total compute and elapsed time from a model receiving a programming task to producing a correct, optimized native executable. That budget includes generation, editing, type and ownership checking, compilation, linking, validation, retries, and the runtime and memory cost of the resulting program.

The repository contains the language design, a Rust implementation of an initial checked subset, an independent reference evaluator, a native x86-64 backend, and reproducible benchmarks. Segel source files use the `.sg` extension.

**Project status:** early research prototype, not production-ready. The compiler implements a checked subset spanning scalars, fixed arrays and slices, copyable nested structs, nominal enums, closed local projects, manifest-granted standard streams, and fallible owned byte buffers on x86-64 Linux. External packages, owned heap types beyond `core::alloc`/`free`, concurrency, floats, Unicode strings and several other specified features are not implemented yet. No end-to-end LLM-generation advantage has been measured. The [implementation log](PROGRESS.md) is the authoritative list of what works.

The experimental construction interface lets a client declare and inspect typed holes, apply atomic semantic edits, and build a closed snapshot with `segel build-graph`. Ordinary Segel expressions can fill a hole directly. The research track compares that workflow with strong source controls before changing canonical project storage. [Protocol](design/construction-specification.md), [reassessment](design/llm-native-reassessment.md), [executable experiments](benchmarks/construction/README.md).

## Design in brief

Segel separates a concise authoring surface from an explicit semantic core:

- **A small, familiar surface.** Braces, semicolons, explicit signatures, local type inference, expression bodies, checked arithmetic and structured pattern matching. The syntax aims to be predictable for both people and models rather than maximally compressed.
- **One checked semantic representation.** The frontend elaborates surface forms into core operations with source spans, types, ownership facts, contracts and explicit trap sites. The reference evaluator and the native backend consume that same checked program; diagnostics are anchored to the same source spans.
- **Correctness before optimization.** Checked arithmetic traps instead of silently wrapping. Array and slice indexing is bounds-checked. Contracts are checked. The evaluator is an independent implementation of the core and is used for differential testing.
- **Measured claims only.** Design studies state their assumptions. Benchmark files record commands, toolchains, hardware, raw samples and limitations. A result on one kernel is not presented as a general language ranking.

## Projects

```sh
target/release/segel check examples/packet-project/project.sgproject
target/release/segel build examples/packet-project/project.sgproject -o /tmp/segel-packet-project
/tmp/segel-packet-project
```

A `.sgproject` manifest lists local modules and the root module. A module imports a public declaration with `use module::name;` at the start of its source. Imports resolve before body checking. Only the root module supplies the executable entry. [Project format](design/language-specification.md#local-project-manifests), [packet project](examples/packet-project/project.sgproject).

Hosted projects can declare explicit stdin and stdout grants. The stream example uppercases ASCII bytes and preserves every other byte, using a caller-owned buffer and handling partial transfers.

```sh
target/release/segel build examples/stream-project/project.sgproject -o /tmp/segel-uppercase
printf 'Segel\n' | /tmp/segel-uppercase
```

[Application](examples/stream-project/main.sg) · [Stream semantics](design/language-specification.md#hosted-standard-streams)

## Quick start

Requirements:

- Rust 1.97 or newer (the workspace uses edition 2024).
- For native builds: x86-64 Linux and a system C toolchain (`cc`) to assemble and link the generated object.
- `check` and `eval` do not require the native toolchain.

Build and run the examples:

```sh
cargo build --release --locked -p segel
# optional: install the binary into Cargo's bin directory
# cargo install --path crates/segel-cli --locked

target/release/segel check examples/sum.sg
target/release/segel eval examples/sum.sg
# 115

target/release/segel build examples/sum.sg -o /tmp/segel-sum
/tmp/segel-sum
echo $?
# 115
```

`check` validates parsing, types, ownership, contracts and control flow. `eval` runs the checked core in the reference interpreter. `build` emits a static ELF through Cranelift and the system linker. Add `--no-opt` to build with the unoptimized control profile. Use `check --json` for a structured diagnostic:

```sh
target/release/segel check --json examples/frame.sg
```

For editor or agent integration, `segel session` serves JSON Lines requests over standard input and output. It caches validation and publishes changes only after checking:

```sh
printf '%s\n' \
  '{"protocol":1,"op":"open","source":"pub fn main() -> i32 = 42;"}' \
  '{"protocol":1,"op":"check","version":1}' |
  target/release/segel session
```

The protocol is documented in [the LLM integration study](design/llm-integration.md#implemented-local-session-protocol).

Pass a manifest to load a project and retrieve only the function context a task needs. Project edits can change several modules in one checked revision.

```sh
printf '%s\n' '{"protocol":1,"op":"context","version":1,"names":["app::filter"],"bodies":true}' \
  | target/release/segel session examples/stream-project/project.sgproject
```

Use `replace_body` with the current `version`, the qualified `function` name
from that reply, and the replacement `body` to change a single function. The
session resolves the source range and can run `test_ir` on the new revision.
For repair loops, set `first_failure` to `true` in an IR batch. The reply
reports how many cases ran and returns only the first failing case, with a
zero-based index into the request.

Owned byte buffers use `with core::alloc(size) as buffer { ... }`.
They start zero-filled and are released when control leaves the scope or
when `free(buffer)` executes. The default per-buffer limit is 1 MiB.
The hosted hex dump example reads binary stdin and writes hex and printable
ASCII rows. [Hosted example](examples/hex-dump/project.sgproject).

## Shared IR builds and tests

`segel build --shared-ir` uses the shared IR Cranelift route for scalars,
nested structs, fixed arrays and slices of those values, enums with
payloads that fit in one word, scoped owned byte buffers, and
manifest-granted streams. Build Segel with
`cargo build --release -p segel --features llvm` to enable
`--backend=llvm` and per-function selection such as `--backend-fn=helper:llvm`.
LLVM requires `clang` on PATH. Both adapters use the same verified IR in mixed
builds. `--no-opt` and `--opt-fn=helper:speed` control optimization per group.
`--llvm-island=helper` selects an explicit root for LLVM and can include
small direct callees and a unique direct caller under a fixed budget.
The established Cranelift route remains the default.

`segel emit-ir --opt --function=helper example.sg` prints one function and its
folding counts. Add `--json` for a versioned representation. The IR interpreter
uses the same instructions and supports batches of scalar, nested struct,
enum, and slice calls with independent resource limits and mutable argument
snapshots. Use `segel test-ir example.sg` with a JSON
request on stdin or send `test_ir` to `segel session` with the current
protocol and revision. Set `observe` to request a bounded execution trace,
block coverage, or initialized locals at a failure.
[IR commands and input format](docs/llm-reference.md#shared-ir-testing).

OpenCode can use a local Segel MCP server to retrieve function bodies, edit
multiple modules in one checked revision, run targeted IR tests, and build
the accepted project. [Project setup and demonstration](docs/opencode-project.md).

## Language tour

An executable uses `fn main() -> i32` in its root module. Use `pub` when another module needs to import a declaration.

### Scalars, functions and loops

```segel
fn square(value: i32) -> i32 = value * value;

pub fn main() -> i32 {
    var sum = 0;
    for (value in 0..10) {
        if (value == 5) continue;
        if (value == 8) break;
        sum += square(value);
    }
    return sum;
}
```

The example returns `115`. Integers are fixed-width (`i8`–`i64`, `isize`, `u8`–`u64`, `usize`); arithmetic is checked unless a wrapping intrinsic is requested. `let` is immutable, `var` is mutable, and local types can be inferred. A function body may be a block or `= expression;`.

### Fixed arrays and slice parameters

```segel
pub fn main() -> i32 {
    let samples: [usize; _] = [0, 3, 1, 1, 0, 2];
    var counts = [0u32; 4];
    for (sample in samples) {
        counts[sample] += 1;
    }
    let expected = [2u32, 2, 1, 1];
    assert(counts == expected);
    return 0;
}
```

Fixed local arrays live on the stack and may occupy at most 64 KiB per function. Array literals, repeat initializers such as `[0; 4]`, inferred lengths (`[u8; _]`), structural equality, checked indexing and compound element assignment are supported. Functions can take shared or exclusive slice parameters (`&[T]`, `&mut [T]`); call sites borrow named local arrays explicitly (`&data`, `&mut data`) or forward an existing slice reference.

### Enums, matching and `Result` propagation

```segel
enum DecodeError { Truncated, BadTag }

fn read(bytes: &[u8], index: usize) -> Result<u32, DecodeError> {
    if (index >= bytes.len) return .Err(.Truncated);
    return .Ok(bytes[index] as u32);
}

fn decode(bytes: &[u8]) -> Result<u32, DecodeError> {
    if (read(bytes, 0)? != 7) return .Err(.BadTag);
    let low = read(bytes, 1)?, high = read(bytes, 2)?;
    return .Ok(low | (high << 8));
}

fn classify(bytes: &[u8]) -> u32 = match (decode(bytes)) {
    .Ok(value) => value,
    .Err(error) => match (error) {
        .Truncated => 65536,
        .BadTag => 65537,
    },
};
```

`?` unwraps a prelude `Result` value and returns its error when the enclosing function has the same error type. Enums are nominal; variants may carry one scalar or one payloadless enum. `Option` and `Result` are built in. A leading-dot constructor (`.Ok`, `.BadTag`) uses the expected enum type, and nullary variants may omit `()`. A `match` must cover every variant. `if`/`else`, `while` and statement-form `match` use the same checked control-flow and scoping rules.

### Contracts

```segel
fn clamp(a: i8) -> i8 requires(a >= -10) ensures(result >= a) = a + 1;
```

`requires` and `ensures` use a restricted total expression fragment over scalar parameters, literals, comparisons and the successful return value `result`. A false clause is a language trap. Contracts run in the checked core and in native code.

## Implemented, experimental and planned

| Area | Implemented in this snapshot | Specified target or planned |
| --- | --- | --- |
| Source module | Standalone `.sg` or local `.sgproject`, explicit public imports, `fn main() -> i32` | External packages, grouped imports |
| Types | Fixed-width integers, `bool`, unit, fixed arrays with byte-string literals, slice references, nominal enums, prelude `Option`/`Result`, copyable nested structs, fallible owned byte buffers, non-copyable aggregates | Floats, Unicode text strings, general generics, owned references |
| Arithmetic and casts | Checked `+ - * / %`, unary `-`, `!`, `~`, bitwise operators, shifts, `as` checked casts, `core::wrapping_*` intrinsics | SIMD, bulk operations, broader numeric library |
| Control flow | `if`/`else`, `while`, range `for`, shared and exclusive view iteration, `break`, `continue`, `match`, `assert`, single-transfer guards | General iterators, labels, effects |
| Arrays and slices | Fixed local arrays up to 64 KiB/function, repeat literals, inferred lengths, equality, element mutation, slice parameters and checked ranged reborrows | Dynamic arrays, simultaneous disjoint mutable views, returned/stored references, temporary array-literal borrows |
| Contracts | Scalar `requires`/`ensures`, `result` | Full effect and capability contracts |
| Enums and errors | Nominal enums, scalar or payloadless-enum payloads, exhaustive statement/value matching, contextual constructors, `?` propagation | General payload aggregates, error conversion |
| Tooling | `check`, `check --json`, `eval`, `build`, `build --no-opt`, JSON Lines session | Formatter, language server, package manager |
| Platform | x86-64 Linux static ELF via Cranelift 0.138.1 and `cc -nostdlib -static`, manifest-granted stdin and stdout | Other targets, owned file capabilities, concurrency, user FFI |

The normative [surface specification](design/surface-specification.md) and [semantic core](design/language-specification.md) describe the full target v0. They are broader than this implementation; the [implementation log](PROGRESS.md) records the exact subset and its limits.

## Architecture

| Crate | Role |
| --- | --- |
| `crates/segel-core` | Versioned checked core representation: types, expressions, statements, values, traps and ownership-related structures |
| `crates/segel-frontend` | Lexer, parser, name/type/ownership/contract checks, surface elaboration and structured diagnostics |
| `crates/segel-model` | Independent tree-walking reference evaluator with fuel and call-depth limits |
| `crates/segel-native` | Cranelift object generation, freestanding startup/trap assembly and static ELF linking through `cc` |
| `crates/segel-cli` | Command-line entry points and the versioned session server |

The pipeline is:

```text
source.sg
  -> lex and parse
  -> check and elaborate to the typed core
  -> reference evaluator (eval, tests)
  -> or Cranelift object + startup + cc link (build)
  -> x86-64 Linux ELF
```

Native builds are deterministic for the checked input: the object and link inputs use stable ordering, `--build-id=none`, and a small freestanding startup. A language trap writes a 16-byte record containing the trap kind and source byte span to standard error and exits with status 125. The reference evaluator reports the same trap kind and source site independently.

## Validation

The workspace test suite is the first correctness gate:

```sh
cargo test --workspace --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

The differential suite compares the reference evaluator with both native profiles for scalar control flow, calls, first-trap behavior, contracts, structs, arrays, ranged slices, endian access, enums, pattern matching, `?` propagation and deterministic ELF output. The frontend suite includes stable rejection codes, trap attribution and a 5,000-operation expression-depth regression. CLI tests cover semantic transactions and legacy snapshot compatibility.

The checked core format is versioned. The evaluator continues to read the original version 1 fixtures while the current interchange format is version 2. Core fixtures under [`fixtures/core`](fixtures/core) cover calls, short-circuiting, ordered traps, recursion and resource exhaustion.

## Measured results

These measurements are descriptive pilots, not a general ranking. Each benchmark directory records raw samples, commands, toolchains, hardware and limitations.

The refreshed native pilots use release compiler SHA-256 `02d16d5f…88f346` on an Intel Core Ultra 5 125H running Linux 7.2.11 and glibc 2.44, pinned to CPU 0 under the `powersave` governor. Absolute times move with the power state. Compiler and executable peak memory comes from a separate `VmHWM` sample of the target process. Linux `wait4` high-water values include a floor inherited from the Python launcher and are not used for the small freestanding executables.

### Native scalar checksum

The program performs 12 million dependent `u32` updates using shifts, XOR and wrapping addition. An independent Python oracle computes the expected checksum before any timing, and each executable checks it. Twelve interleaved blocks follow one provisioning block; build time includes linking, and run time is the uninstrumented executable wall time.

| Lane | Build median (ms) | Run median (ms) | Compiler peak (MiB) | Executable peak (KiB) | Executable bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Segel, Cranelift speed | 8.77 | 19.27 | 6.91 | 12 | 4,872 |
| Segel, Cranelift unoptimized | 9.60 | 19.28 | 6.54 | 12 | 5,016 |
| Rust 1.99.0 (`-O`, overflow checks) | 44.22 | 21.60 | 116.73 | 2,336 | 4,529,184 |
| Goose v2026.5 | 51.61 | 19.62 | 9.48 | 2,324 | 80,400 |
| C, GCC 16.2.1 (`-O2`, explicit checks) | 17.61 | 19.26 | 3.61 | 12 | 9,152 |
| C++, GCC 16.2.1 (`-O2`, explicit checks) | 19.75 | 19.24 | 3.61 | 12 | 9,160 |
| Zig 0.17.1 (`ReleaseSafe`) | 11,848.91 | 26.94 | 357.93 | 492 | 3,738,696 |
| Zig 0.17.1 (`ReleaseSafe`, `-fstrip`) | 2,804.35 | 21.50 | 150.62 | 432 | 300,664 |
| Handwritten LLVM IR, Clang 23.1.3 | 20.91 | 21.16 | 88.08 | 12 | 4,904 |
| Handwritten QBE 1.3 IR | 4.22 | 19.07 | 4.30 | 12 | 8,896 |

The LLVM and QBE lanes start from equivalent handwritten IR, so they measure backend and link cost, not frontend cost. The C, C++ and handwritten-IR lanes link freestanding against the Segel startup object; Rust, Goose and Zig carry their standard runtimes and unwinding machinery. The Zig build includes its CLI and cache setup, and the stock `ReleaseSafe` build spends most of its time producing panic, DWARF and symbolization output for this tiny program. The `-fstrip` lane removes most of that output and is not a different arithmetic mode. The Zig numbers are not a compiler-wide ranking. The C and C++ sources spell out the checks that Segel performs by default, and the Rust lane enables overflow checks.

Runtime medians cluster near 19 ms on this kernel: Segel is within about 0.5 ms of C, Goose and QBE and ahead of the measured Rust and stock Zig lanes. The build-time and memory differences are much larger than the runtime differences. Raw current results are in [`benchmarks/scalar/results-02d16d5f.json`](benchmarks/scalar/results-02d16d5f.json). The earlier pilot at revision `3a7d351` is retained as [`initial-results.json`](benchmarks/scalar/initial-results.json), the previous current run at `60bf7d3a` as [`current-results.json`](benchmarks/scalar/current-results.json), and the separate range-latch experiment in [`range-proof-results.json`](benchmarks/scalar/range-proof-results.json).

### Session and project checks

A generated 33,811-byte module with 1,001 functions is opened once and then checked repeatedly. Fresh mode starts a new process and reads the file for every trial. Edit mode changes one two-byte integer literal through the session and rechecks the whole module. Cached mode returns the stored successful check. The hot path includes the Python client and pipe.

| Operation | Wall median |
| --- | ---: |
| Fresh process check | 1.729 ms |
| Checked edit in session | 0.860 ms |
| Cached check in session | 0.025 ms |
| Initial open | 1.716 ms |

The same session server serves closed projects. The companion benchmark generates projects with 2, 21 and 201 modules, measures the first request including process startup and loading, returns a focused two-function context, and applies one-literal edits followed by a full project check.

| Modules | Functions | Cold open (ms) | Hot context (µs) | Edit median (ms) | Edit p95 (ms) | Focused response bytes | Whole symbol response bytes | Session peak (KiB) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 2 | 51 | 1.683 | 21.0 | 0.072 | 0.175 | 284 | 7,151 | 4,288 |
| 21 | 1,001 | 4.377 | 43.0 | 1.337 | 1.507 | 284 | 144,954 | 7,252 |
| 201 | 10,001 | 22.480 | 175.0 | 11.406 | 11.710 | 284 | 1,487,547 | 37,176 |

The 10,001-function shape returned the focused context in 1.288 ms on its first query and a median 1.614 ms after an edit reset the index. The focused response stays at 284 bytes while the whole symbol response reaches 1.49 MB, so context selection dominates response volume at this scale. Edits still recheck the whole project; declaration-granular invalidation is not implemented. These synthetic functions are small and have little cross-module fan-out, and the measurements include Python and pipe round trips. See [`benchmarks/session`](benchmarks/session).

### Source-token efficiency

The authoring pairs measure complete `.sg` files with three tokenizer vocabularies. Counts include ordinary source text and the final newline; they do not include prompts, chat templates, documentation or generated attempts.

| Fixture | Form | o200k_base | cl100k_base | Qwen3-4B | Reduction |
| --- | --- | ---: | ---: | ---: | ---: |
| Histogram | Explicit indexing and initialization | 126 | 126 | 128 | — |
| Histogram | Direct iteration, repeat literal, inferred length | 98 | 98 | 101 | 21.1–22.2% |
| Range sum | Explicit cast at call | 77 | 77 | 82 | — |
| Range sum | Index type inferred from use | 74 | 74 | 78 | 3.9–4.9% |
| Frame error enum | Explicit qualified constructors | 220 | 220 | 228 | — |
| Frame error enum | Contextual dotted constructors | 203 | 203 | 211 | 7.5–7.7% |
| Error propagation | Explicit `match` | 417 | 417 | 445 | — |
| Error propagation | Postfix `?` | 300 | 300 | 325 | 27.0–28.1% |

The four whole-program fixtures in the [surface study](design/experiments/surface-study.md) give the following totals, in o200k_base / cl100k_base / Qwen3-4B tokens:

| Source | Total tokens |
| --- | ---: |
| Segel core surface | 1,218 / 1,217 / 1,281 |
| Segel revised surface | 808 / 808 / 869 |
| Rust | 814 / 809 / 860 |
| Goose | 804 / 804 / 861 |
| Zig | 790 / 788 / 840 |
| C++ | 905 / 900 / 952 |
| C | 963 / 961 / 1,017 |

The revised Segel surface uses 32.2–33.7% fewer source tokens than its core form and is close to Rust, Goose and Zig in aggregate on these four hand-authored programs. It is not uniformly smaller: it spends more than those languages on the mask-and-sum kernel. The twenty Rust, Goose, C, C++, and Zig comparator programs build and pass their fixture cases. At this compiler revision the mask-and-sum core, revised-surface and indexed Segel variants and the frame-decode core program check and evaluate to their expected results. The frame-decode revised surface, borrow-update and capability-relay Segel variants still use temporary array-literal borrows, parenthesized nullary constructors, general reference parameters or a capability handle that are outside the implemented slice, so they remain spec-reviewed drafts without an execution result. These counts do not measure model success, repair cost or runtime performance.

### Other native workloads

Four additional pilots exercise struct-valued packet tables, a two-module binary parser, hosted streams and fixed byte initializers. They use matched inputs and independently computed oracles and retain per-phase raw samples.

| Workload | Segel runtime | Comparison highlights | Segel build | Segel executable |
| --- | ---: | --- | ---: | ---: |
| Packet table | 5.42 ms | C 3.19, Rust 2.04, Goose 1.98, Zig stripped 1.88 ms | 8.69 ms | 5,888 B |
| Binary parser | 5.94 ms | C 1.32, Rust 1.50, Zig stripped 1.17, Goose 2.83 ms | 9.24 ms | 6,200 B |
| Hosted stream | 36.77 ms | C 15.55, C++ 15.90, Rust 3.34 ms | 13.66 ms | 9,096 B |
| Byte table | — | Byte string builds in 7.73 ms/13,032 B; element-wise form in 16.36 ms/37,376 B | — | — |

The packet-table and binary-parser programs use checked nested structs, slice parameters and endian word access. The binary parser is a two-module project, and its single-file control differs by 0.03 ms, so module separation is not a measurable cost in that sample. The hosted stream peaks at 32 KiB and remains about 2.4× slower than the equivalent C and C++ loops and 11× slower than optimized Rust, which reflects the current scalar traversal and absence of vectorized bulk transformation. The byte-string initializer lowers to constant data and a bounded copy loop; the element-wise initializer emits one store per byte. In every case Segel builds quickly and produces a small freestanding executable, while the runtime gaps identify optimization work rather than a general language ranking. [Packet table](benchmarks/structs/README.md), [binary parser](benchmarks/binary/README.md), [hosted stream](benchmarks/streams/README.md), [byte initializer](benchmarks/bytes/README.md).

### Not yet measured

- End-to-end generation or editing success and total task cost that reaches a validated, correct executable with a qualifying model. The recorded local-model pilots establish cost through failure, not cost per success.
- Runtime and memory on allocation-heavy workloads (beyond fallible `core::alloc`/`free` byte buffers), SIMD, larger multi-file or concurrency workloads beyond the current fixed-buffer, closed-project slice.
- Package-level cold and incremental builds, dependency invalidation or persistent caches.
- A feature-complete cross-language comparison of the unimplemented v0 surface.

The local-model generation tooling in [`benchmarks/generation`](benchmarks/generation) ran six language lanes and produced no validated model candidate within two attempts. The trusted-control lane builds and validates all six language controls under a sandbox. Separately, the [construction](benchmarks/construction/README.md) and [hosted authoring](benchmarks/streams/authoring/README.md) pilots recorded partial model success on narrower scaffolded tasks.

## Limitations and safety scope

- **Research prototype.** The implementation is a vertical slice. It has not been mechanically proved correct, and it has not been validated on production workloads.
- **One native target.** Local projects build for x86-64 Linux and require a system C toolchain for linking.
- **Execution profiles.** Fixed buffers, byte strings, and fallible `core::alloc`/`free` byte buffers work in both profiles. Hosted console transfers require manifest grants and `effects(io)`. File open, regions/arenas, and Unicode strings remain open. `eval` supports the freestanding entry.
- **Call-scoped ownership.** Current slice loans cover a named array or an incoming view. Stored references, returned references, disjoint simultaneous writers and user-defined destructors remain open.
- **Stream authority.** The implemented effect is `io` and the only program-held capabilities are exclusive borrows of granted standard streams. General owned capabilities, concurrency and FFI remain open.
- **Benchmark scope.** The pilots cover scalar work, packet tables, a two-module binary parser, hosted streams, synthetic project edits and a small set of model generation/repair tasks. Results document their workloads and guarantee differences. An end-to-end inference advantage remains unestablished.

## Development

```sh
cargo build --release --locked -p segel
cargo test --workspace --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

Benchmarks:

```sh
# Optional peak-memory helper used by the native pilots
cc -std=c23 -O2 -Wall -Wextra benchmarks/tools/peak-rss.c -o /tmp/segel-peak-rss

# Scalar checksum pilot (requires GCC/Clang, Rust, Goose, Zig and QBE paths)
python3 benchmarks/scalar/run.py --segel target/release/segel \
  --goose /path/to/goose --zig /path/to/zig --qbe /path/to/qbe \
  --peak-rss /tmp/segel-peak-rss

# Struct, binary-parser and stream pilots
python3 benchmarks/structs/run.py --segel target/release/segel \
  --goose /path/to/goose --zig /path/to/zig --peak-rss /tmp/segel-peak-rss \
  --output /tmp/segel-structs.json
python3 benchmarks/binary/run.py --segel target/release/segel \
  --goose /path/to/goose --zig /path/to/zig --peak-rss /tmp/segel-peak-rss \
  --output /tmp/segel-binary.json
python3 benchmarks/streams/run.py --segel target/release/segel \
  --peak-rss /tmp/segel-peak-rss --output /tmp/segel-streams.json

# Session, project and byte-initializer pilots
python3 benchmarks/session/run.py target/release/segel
python3 benchmarks/session/project.py --segel target/release/segel \
  --output /tmp/segel-project-session.json
python3 benchmarks/bytes/run.py --segel target/release/segel \
  --output /tmp/segel-byte-initializers.json

# Authoring token counts (requires the pinned Qwen tokenizer file)
python3 benchmarks/authoring/token_counts.py /tmp/segel-qwen3-4b-tokenizer.json
```

The tokenizer scripts use Python 3, `tiktoken` 0.12.0 and `tokenizers` 0.22.1. The Qwen vocabulary is verified against a pinned SHA-256 in [the experiment script](design/experiments/count_tokens.py).

## Documentation

- [Implementation log](PROGRESS.md) — what is implemented and what has been verified.
- [Integrated architecture](design/architecture.md) — language, compiler, runtime and workflow design.
- [Surface specification](design/surface-specification.md) and [semantic core](design/language-specification.md) — normative target v0.
- [Roadmap](design/roadmap.md) — milestones, dependencies and acceptance gates.
- [Cross-disciplinary review](design/review.md) — trade-offs, unresolved evidence and limitations.
- [Decision records](design/decisions/README.md) — consequential choices and reopening conditions.
- [Benchmark methodology](design/benchmarking.md) and the [benchmark index](benchmarks/README.md).
- Native pilots: [scalar](benchmarks/scalar/README.md), [packet table](benchmarks/structs/README.md), [binary parser](benchmarks/binary/README.md), [hosted stream](benchmarks/streams/README.md) and [byte initializer](benchmarks/bytes/README.md).
- Workflow pilots: [session](benchmarks/session/README.md), [authoring pairs](benchmarks/authoring/README.md), [construction](benchmarks/construction/README.md), [local-model generation](benchmarks/generation/README.md) and the [whole-program surface study](design/experiments/surface-study.md).
- [LLM integration](design/llm-integration.md) and the [implemented session protocol](design/llm-integration.md#implemented-local-session-protocol).

## Repository layout

```text
crates/        Rust implementation (core, frontend, model, native, CLI)
examples/      Small runnable Segel programs
fixtures/      Versioned core conformance fixtures
benchmarks/    Scalar, struct, binary, stream, byte, session, authoring and generation pilots
design/        Architecture, specifications, studies, decisions and roadmap
```

## Editor and agent tooling

- [Zed extension and grammar distribution](editors/zed/README.md)
- [Segel programming reference for agents](docs/llm-reference.md)
