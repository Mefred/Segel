<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/segel-logo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/segel-logo-light.svg">
    <img alt="" src="assets/segel-logo-light.svg" width="116">
  </picture>
  <h1>Segel</h1>
  <p>A systems programming language designed for development with language models.</p>
  <p>
    <a href="https://github.com/Mefred/Segel/actions/workflows/ci.yml"><img alt="Compiler CI status" src="https://github.com/Mefred/Segel/actions/workflows/ci.yml/badge.svg?branch=main"></a>
    <a href="LICENSE"><img alt="License Apache 2.0" src="https://img.shields.io/badge/license-Apache%202.0-168e95"></a>
  </p>
</div>

Segel is a research language and native compiler for x86-64 Linux. It is
designed to reduce the total cost of developing correct software, including
model context, generation, edits, retries, validation, compilation, and
execution. A developer or agent can query a checked project by function name,
submit a revision-checked edit, and test the changed code in a persistent
interpreter before paying for a native build.

Segel uses a familiar, statically typed source language. Its checker enforces
integer, memory, ownership, and effect rules. Separate authoring interfaces can
express a function-body edit or fill a typed hole with the compiler supplying
the surrounding context. The independent reference evaluator and native
backends give those changes multiple ways to be validated.

## Quick start

Install Rust 1.97 or later. Native compilation requires x86-64 Linux and a
system C toolchain with `cc` for assembling runtime support and linking.
Source checking and reference evaluation use the Segel binary alone.

```sh
git clone https://github.com/Mefred/Segel.git
cd Segel
cargo build --release --locked -p segel

target/release/segel eval examples/sum.sg
# 115

target/release/segel build examples/stream-project/project.sgproject -o /tmp/segel-uppercase
printf 'Segel\n' | /tmp/segel-uppercase
# SEGEL
```

To install the CLI on your Cargo binary path, run
`cargo install --path crates/segel-cli --locked`.
Use `segel check --json file.sg` for structured source diagnostics.

To verify a checkout, run `scripts/check-foundations target/release/segel`
with Python 3.10 or newer. It checks thirteen programs in the evaluator, both
IR modes and native builds, then compares the text normalizer and
coordinate transforms with Python oracles.
For LLVM and mixed builds, put `clang` on `PATH` and run

```sh
cargo build --release --locked -p segel --features llvm
scripts/check-foundations target/release/segel --llvm
```

With a local SDL3 display and audio device, run
`scripts/check-sdl target/release/segel` for a
[muted interactive smoke test](docs/application-capabilities.md#native-display-and-audio-smoke-test).

The [implementation log](PROGRESS.md) lists current limitations and the
remaining stabilization work.

## The language

A `.sg` file can stand alone. A `.sgproject` manifest defines local modules,
a root, and optional host grants. Public declarations are imported
with `use module::name;`; the root's `main` supplies the executable entry.

```segel
enum FrameError { Truncated, BadTag }

fn decode(bytes: &[u8]) -> Result<u16, FrameError> {
    if (bytes.len < 3) return .Err(.Truncated);
    if (bytes[0] != 0xA7) return .Err(.BadTag);
    return .Ok(core::load_le::<u16>(bytes, 1));
}

pub fn main() -> i32 {
    let frame = b"\xA7\x34\x12";
    return match (decode(&frame)) {
        .Ok(word) => (word as i32) - 0x1234,
        .Err(_) => 1,
    };
}
```

Save the example as `frame.sg` and run `target/release/segel eval frame.sg` to print `0`.
The decoder uses a checked byte slice, a little-endian load, and exhaustive
matching on a contextually constructed `Result`.

- **Values and control flow.** Fixed-width integers, [floating point](examples/float-geometry.sg), checked integer arithmetic and
  casts, explicit wrapping and bit conversions, local type inference, range and
  slice iteration, typed module constants, expression-bodied functions,
  [chained receiver calls](examples/owned-methods.sg), and
  [updating methods](design/surface-specification.md#updating-methods).
- **Data and memory.** Fixed arrays, lexical shared and exclusive slice
  bindings, nested structs and enums, non-copyable values, scoped disjoint
  views, and typed heap buffers with automatic scope cleanup and project budgets.
  [Borrow separate fields](examples/box-fields.sg) or use a
  [generic vector](stdlib/vector.sg) with [checked indexing, insertion, removal and bulk edits](stdlib/examples/collection.sg).
- **Errors and effects.** Nominal enums, `Option`, `Result`, `?` propagation,
  scalar preconditions and postconditions, and manifest-granted stdin and stdout
  through typed capabilities.

[Language reference](docs/llm-reference.md) · [Surface grammar](design/surface-specification.md) ·
[Execution semantics](design/language-specification.md) · [Examples](examples/)

The manifest can also configure a window, RGBA8 framebuffer, keyboard
actions, timing, and PCM audio. The CHIP-8 example runs as an SDL3
application and can validate its frames and audio through the persistent
interpreter. [Application capabilities](docs/application-capabilities.md) ·
[CHIP-8 emulator](examples/chip8/)

## Develop against a checked revision

`segel session` accepts JSON Lines over stdin and stdout. In project mode it
opens the manifest at version 1 and can find names by prefix, fetch selected
headers and bodies, and apply atomic changes across modules. Eligible body
edits recheck the changed declarations and refresh an initialized IR interpreter.
Edits that change interfaces can require a full check.

```sh
printf '%s\n' '{"protocol":1,"op":"context","version":1,"names":["decoder::decode"],"bodies":true}' |
  target/release/segel session examples/packet-project/project.sgproject
```

A client can follow a context query with `replace_body` and `test_ir`.
Batches can stop on the first mismatch and optionally report a bounded trace,
coverage, or initialized locals. The experimental `segel construct` interface
supports typed obligations, atomic semantic edits, and snapshot export.
The OpenCode MCP bridge exposes project context, edits, visible tests, and builds.

[Session protocol](design/llm-integration.md#implemented-local-session-protocol) ·
[IR testing](docs/llm-reference.md#shared-ir-testing) ·
[Construction protocol](design/construction-specification.md) ·
[OpenCode setup](docs/opencode-project.md)

## Check, interpret, and compile

The Rust frontend checks source and closed construction snapshots into the same
typed core. `segel eval` runs that core in an independent reference evaluator.
The shared lowering pipeline produces verified IR with ordered checks,
deterministic optimization passes, a direct interpreter, and adapters for
Cranelift and LLVM. Differential tests compare results and source-level traps
across execution routes.

| Build option | Native route |
| --- | --- |
| `segel build` | Established Cranelift route, the default |
| `--shared-ir` | Cranelift through verified shared IR |
| `--backend=llvm` | LLVM through verified shared IR |
| `--backend-fn=name:llvm` | Select LLVM for an explicit function |
| `--llvm-island=name` | Select an LLVM root and eligible nearby functions within a fixed budget |

Enable LLVM with `cargo build --release --locked -p segel --features llvm` and
put `clang` on `PATH`. Use `--no-opt` for the unoptimized build profile or
`segel emit-ir --opt` to inspect the shared IR. Project sessions can also reuse
an unchanged LLVM partition object across builds. The cache is process-local,
and builds still link the current executable.

[Compiler architecture](design/compiler-architecture.md) · [Native object reuse](benchmarks/structs/README.md#process-local-llvm-object-reuse)

## What the benchmarks show

Each row reports median build and runtime in milliseconds from one matched
experiment. Builds include linking. Workloads have independent result checks
and use the CPU placement and compiler identified in their raw reports.

| Workload | Established Cranelift build / run | Shared Cranelift build / run | LLVM build / run | Evidence |
| --- | ---: | ---: | ---: | --- |
| Scalar checksum | 9.14 / 19.00 | 8.85 / 19.09 | 28.48 / 20.89 | [Method](benchmarks/scalar/README.md) · [Samples](benchmarks/hybrid/padded-copy-controls.json) |
| Two-module binary parser | 15.36 / 8.60 | 15.10 / 4.84 | 60.02 / 2.05 | [Method](benchmarks/binary/README.md) · [Samples](benchmarks/binary/shared-window-proof.json) |
| Scoped allocation | 13.40 / 24.17 | 13.58 / 24.46 | 44.33 / 22.33 | [Method](benchmarks/hybrid/README.md#scoped-allocation-control) · [Samples](benchmarks/hybrid/scoped-arena.json) |
| Hosted ASCII filter | 20.35 / 45.60 | 20.26 / 47.22 | 56.65 / 3.85 | [Method](benchmarks/streams/README.md) · [Samples](benchmarks/streams/whole-byte-store-ablation.json) |

- **Short validation.** A warm IR session checked an eight-iteration checksum
  in 0.061 ms. A fresh shared Cranelift build and run took 13.81 ms, and running
  the existing executable took 1.34 ms. Larger batches favored native code.
  [Crossover measurements](benchmarks/session/README.md#interpreter-and-native-crossover)
- **Selective optimization.** A bounded LLVM island in the 4,099-function
  packet-table fixture built in 180.41 ms and ran in 3.04 ms. Whole-program LLVM
  built in 196.48 ms and ran in 3.01 ms. Whole LLVM built faster on the smaller
  fixture. [Matched island results](benchmarks/structs/README.md#integrated-adjacent-llvm-island)
- **Frozen model-assisted maintenance.** Rust source validated 17 of 20
  tasks at 47.21 s per validated task. Segel source validated 15 of 20 at
  69.28 s. [Controlled comparison](benchmarks/llm-devcost/end-to-end.md)
- **Small graphical application.** With equivalent SDL host APIs, both
  languages validated in two paired runs after one repair per run. Segel
  used 43 reported reasoning tokens across the two runs and Rust used
  258. Segel used more output tokens. [Task, native checks and raw evidence](benchmarks/application/README.md#complete-graphical-application-screen)

Segel is an experimental compiler. Enums and built-in `Result` and `Option`
can carry nested enums and structs. Affine payloads move through matches
and [nested error propagation](examples/nested-ownership.sg).
Heap storage supports fallible scoped buffers and
[transferable boxes](examples/box.sg) of copyable values or
[runtime-sized slices](examples/owned-buffer.sg). The
[UTF-8 normalizer](stdlib/normalize-text.sgproject) grows a byte vector
under an explicit heap budget and validates it into an
[owned UTF-8 string](stdlib/examples/string.sg) without copying the bytes.
The [borrowed text example](stdlib/examples/borrowed-text.sg) slices a
shared `&String` at scalar boundaries, edits it after the loan ends and
round-trips signed integers. Run `segel eval stdlib/borrowed-text.sgproject`
for an expected result of 42. [Generic functions](examples/generic-functions.sg)
can move owners and specialize for copyable elements. Run
`segel eval stdlib/generic-storage.sgproject` to exercise
[fallible storage growth](stdlib/storage.sg) for records and integers.
The expected result is 42. [Generic records and enums](examples/generic-types.sg)
also work together in the [event vector](stdlib/vector.sgproject).
The [undo history](stdlib/examples/history.sg) stores two versions of an
owned string or vector. Dynamic vectors still require copyable elements.
The [binary32 math module](stdlib/math.sg) supplies rounding, interpolation
and 2D affine transforms. The [coordinate workload](stdlib/examples/transform.sg)
processes a vector of points and counts collisions with a moving circle.
[Matched Rust control and measurements](benchmarks/application/README.md#binary32-coordinate-transforms)
cover the full program including I/O.
Concurrency and user FFI remain outside the implemented subset.
Current measurements establish workload-specific trade-offs and leave
general end-to-end development savings unproven.

## Contribute

[Contribution guide](CONTRIBUTING.md) · [Benchmark index](benchmarks/README.md) ·
[Zed extension](editors/zed/README.md) · [Decision records](design/decisions/README.md)

```sh
cargo fmt --all --check
cargo test --workspace --all-features --all-targets --locked
cargo clippy --workspace --all-features --all-targets --locked -- -D warnings
```

Segel is available under the [Apache License 2.0](LICENSE).
