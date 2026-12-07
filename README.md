# Segel

Segel is a research programming language and compiler for LLM-generated native systems software. Its objective is to minimize the total compute and elapsed time from a model receiving a programming task to producing a correct, optimized native executable. That budget includes generation, editing, type and ownership checking, compilation, linking, validation, retries, and the runtime and memory cost of the resulting program.

The repository contains the language design, a Rust implementation of an initial checked subset, an independent reference evaluator, a native x86-64 backend, and reproducible benchmarks. Segel source files use the `.sg` extension.

**Project status:** early research prototype, not production-ready. The compiler implements a scalar and copyable-struct subset of the v0 design on x86-64 Linux. External packages, host capabilities, concurrency and several other specified features are not implemented yet. No end-to-end LLM-generation advantage has been measured. The [implementation log](PROGRESS.md) is the authoritative list of what works.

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
| Types | Fixed-width integers, `bool`, unit, fixed arrays with byte-string literals, slice references, nominal enums, prelude `Option`/`Result`, copyable nested structs | Floats, Unicode text strings, owned heap types, general generics, owned references |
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

These measurements are descriptive pilots, not a general ranking. Each benchmark directory records raw samples, commands, toolchains and limitations.

### Scalar checksum pilot

The program performs 12 million dependent `u32` updates using shifts, XOR and wrapping addition. An independent Python oracle computes the expected checksum before any timing, and each executable checks it. Twelve interleaved blocks follow one provisioning block; build time includes linking, and run time is the uninstrumented executable wall time. The machine was an Intel Core Ultra 5 125H running Linux 7.2.11 on CPU 0 under the `powersave` governor.

| Lane | Build median (ms) | Run median (ms) | Build peak RSS median (MiB) | Executable bytes |
| --- | ---: | ---: | ---: | ---: |
| Segel, Cranelift speed | 9.70 | 19.13 | 21.29 | 4,872 |
| Segel, Cranelift unoptimized | 9.81 | 19.32 | 21.29 | 5,016 |
| Rust 1.99.0 (`-O`, overflow checks) | 46.24 | 21.30 | 113.89 | 4,529,184 |
| Goose v2026.5 | 53.49 | 19.49 | 47.44 | 80,400 |
| C, GCC 16.2.1 (`-O2`, explicit checks) | 18.91 | 19.08 | 39.56 | 9,152 |
| C++, GCC 16.2.1 (`-O2`, explicit checks) | 20.02 | 19.30 | 43.99 | 9,160 |
| Zig 0.17.1 (`ReleaseSafe`) | 12,181.37 | 26.57 | 358.11 | 3,738,608 |
| Handwritten LLVM IR, Clang 23.1.3 | 22.42 | 21.09 | 88.13 | 4,904 |
| Handwritten QBE 1.3 IR | 4.39 | 19.07 | 21.29 | 8,896 |

The LLVM and QBE lanes start from equivalent handwritten IR, so they measure backend and link cost, not frontend cost. The Zig build includes its CLI and cache setup and is not a compiler-wide ranking. The C and C++ sources spell out the checks that Segel performs by default. The Rust lane enables overflow checks. All execution RSS values hit the same 21.29 MiB harness floor and do not resolve memory differences for this kernel, so only build-phase RSS is informative for the compiler lanes. Absolute latencies vary with CPU frequency and governor state; the recorded run ended at about 4.50 GHz under `powersave`.

Raw current results: [`benchmarks/scalar/current-results.json`](benchmarks/scalar/current-results.json). The earlier pilot at revision `3a7d351` is retained as [`initial-results.json`](benchmarks/scalar/initial-results.json), and the separate range-latch experiment is in [`range-proof-results.json`](benchmarks/scalar/range-proof-results.json).

### Session check pilot

A generated 33,811-byte module with 1,001 functions is opened once and then checked repeatedly. Fresh mode starts a new process and reads the file for every trial. Edit mode changes one two-byte integer literal through the session and rechecks the whole module. Cached mode returns the stored successful check.

| Operation | Wall median |
| --- | ---: |
| Fresh process check | 2.93 ms |
| Checked edit in session | 1.45 ms |
| Cached check in session | 0.054 ms |
| Initial open | 3.18 ms |

Three runs produced fresh-check medians of 2.88–2.93 ms, edit medians of 1.45–1.48 ms, cached medians of 0.053–0.054 ms, and initial opens of 2.26–3.65 ms. The current compiler checks more language features than the compiler used for the earlier, lower session numbers. The hot path includes the Python client and pipe. Edits still recheck the whole module; declaration-granular invalidation is not implemented. See [`benchmarks/session`](benchmarks/session).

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

The revised Segel surface uses 32.2–33.7% fewer source tokens than its core form and is close to Rust, Goose and Zig in aggregate on these four hand-authored programs. It is not uniformly smaller: it spends more than those languages on the mask-and-sum kernel. The four Segel programs are spec-reviewed drafts, not executable under the current slice; the twenty Rust, Goose, C, C++, and Zig comparator programs do build and pass their fixture cases. These counts do not measure model success, repair cost or runtime performance.

### Not yet measured

- End-to-end generation or editing success and total task cost with an LLM.
- Runtime and memory on allocation-heavy, SIMD, multi-file or concurrency workloads.
- Package-level cold and incremental builds, dependency invalidation or persistent caches.
- A feature-complete cross-language comparison of the unimplemented v0 surface.

The local-model generation tooling is retained in [`benchmarks/generation`](benchmarks/generation), but its model lane has not been run. Its trusted-control lane builds and validates all six language controls under a sandbox.

## Limitations and safety scope

- **Research prototype.** The implementation is a vertical slice. It has not been mechanically proved correct, and it has not been validated on production workloads.
- **One native target.** Local projects build for x86-64 Linux and require a system C toolchain for linking.
- **Execution profiles.** Fixed buffers and byte strings work in both profiles. Hosted console transfers require manifest grants and `effects(io)`. File open, an allocation service and Unicode strings remain open. `eval` supports the freestanding entry.
- **Call-scoped ownership.** Current slice loans cover a named array or an incoming view. Stored references, returned references, disjoint simultaneous writers and user-defined destructors remain open.
- **Stream authority.** The implemented effect is `io` and the only program-held capabilities are exclusive borrows of granted standard streams. General owned capabilities, concurrency and FFI remain open.
- **Benchmark scope.** The pilots cover scalar work, packet tables, hosted streams, synthetic project edits and a small set of model repair tasks. Results document their workloads and guarantee differences. An end-to-end inference advantage remains unestablished.

## Development

```sh
cargo build --release --locked -p segel
cargo test --workspace --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

Benchmarks:

```sh
# Scalar checksum pilot (requires GCC/Clang, Rust, Goose, Zig and QBE paths)
python3 benchmarks/scalar/run.py --segel target/release/segel \
  --goose /path/to/goose --zig /path/to/zig --qbe /path/to/qbe

# Session check pilot
python3 benchmarks/session/run.py target/release/segel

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
- [Benchmark methodology](design/benchmarking.md), [scalar pilot](benchmarks/scalar/README.md), [session pilot](benchmarks/session/README.md), [authoring pairs](benchmarks/authoring/README.md) and [whole-program surface study](design/experiments/surface-study.md).
- [LLM integration](design/llm-integration.md) and the [implemented session protocol](design/llm-integration.md#implemented-local-session-protocol).

## Repository layout

```text
crates/        Rust implementation (core, frontend, model, native, CLI)
examples/      Small runnable Segel programs
fixtures/      Versioned core conformance fixtures
benchmarks/    Scalar, session, authoring and generation pilots
design/        Architecture, specifications, studies, decisions and roadmap
```

## Editor and agent tooling

- [Zed extension and grammar distribution](editors/zed/README.md)
- [Segel programming reference for agents](docs/llm-reference.md)
