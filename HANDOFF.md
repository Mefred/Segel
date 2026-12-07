# Handoff — Segel supporting development

The notes below describe the original support branch. The verified examples, editor support, and CI were integrated into `main`. For current install and distribution steps, see the [Zed extension guide](editors/zed/README.md). Use [PROGRESS.md](PROGRESS.md) for the compiler baseline.

This document summarizes work completed while the primary compiler development
agent is unavailable. It is the authoritative handoff for resuming core
compiler work. All changes are on branch `support/editor-integration` (pushed
to `origin/support/editor-integration`); `main` remains at `a12b761`.

## Branch and commits

Base: `main` at `a12b761` ("Refresh canonical Segel sources to the current
surface syntax", already pushed).

- `684701c` Add Tree-sitter grammar and Zed extension for Segel
- `e520454` Add verified examples, reference implementations, CI, and LLM docs

Working tree is clean. No unfinished work from another agent was touched.

## 1. Tree-sitter grammar — `tree-sitter-segel/` (complete)

A reusable Tree-sitter grammar tracking the compiler's *implemented* scalar
surface. It matches `crates/segel-frontend/src/{lex,parse}.rs` exactly
(lexical rules, integer suffixes, operator precedence/associativity, depth and
nesting limits) without changing Segel's syntax.

Supported: contextual enum constructors (`.Ok`, `.Err(.BadTag)`),
expression-bodied functions (`= expr;`), grouped declarations,
`requires`/`ensures` contracts, borrowing (`&`, `&mut`, `&*`), deref (`*`),
fixed arrays, slices, inferred array lengths (`[T; _]`), repeat initializers
(`[v; N]`), pattern matching, exhaustive enum arms, postfix `?` propagation,
collection iteration (`for (i in lo..hi)`, `for (value in view)`,
`for (&mut item in view)`), unbraced single-transfer guards, checked casts,
compound assignment.

Files: `grammar.js`, `tree-sitter.json`, `package.json`,
`queries/{highlights,locals,tags,injections}.scm`, generated
`src/{parser.c,grammar.json,node-types.json,tree_sitter/...}`,
`test/corpus/{valid,invalid}/`, `test/run.js`, `README.md`.

Validation:
- `tree-sitter generate` succeeds clean (no warnings).
- All 11 files in `examples/`, `benchmarks/scalar/`, `benchmarks/authoring/`
  parse with zero ERROR nodes.
- 4 invalid fixtures (`use`, `struct`, `effects`, `let` without init) are
  rejected with ERROR nodes.
- `npm test` passes.

Note: Zed grammar reference uses `repository = "file://../tree-sitter-segel"`.
If Zed cannot resolve a relative `file://` URL in a given build, replace it
with an absolute path (documented in `editors/zed/README.md`) or point at the
published npm grammar.

## 2. Zed extension — `editors/zed/` (complete)

Files: `extension.toml`, `languages/segel/{config.toml,highlights.scm,
brackets.scm,indents.scm,outline.scm,textobjects.scm,runnables.scm,
snippets.json}`, `README.md`.

Features: `.sg` recognition, theme-compatible syntax highlighting, automatic
indentation, bracket matching/rainbow brackets, code folding, function and enum
outlines, text objects, runnable detection (`pub fn main`), snippets.

Language servers: a `segel-lsp` entry is declared in `extension.toml` but no
server binary is implemented yet (task 4 — language-server preparation). The
required compiler interface is the existing JSON Lines session
(`segel session`: `open`/`check`/`symbols`/`edit`, protocol 1) plus structured
diagnostics with source byte spans. No compiler internals were modified.

Local install: symlink/copy `editors/zed` into Zed's extensions directory and
restart Zed (see `editors/zed/README.md`).

## 3. Documentation

- `llms.txt` — documentation index for humans and LLM agents.
- `docs/llm-reference.md` — compact, LLM-oriented programming reference using
  the newest implemented surface syntax; includes a "what is NOT implemented"
  section and validation commands.

README.md and PROGRESS.md already cover the quick start, language tour,
implemented-vs-planned table, measured results, and implementation scope. No
syntax or semantics were changed.

## 4. Verified examples (new)

All compile with `segel check`, run under `segel eval`, and build to native
ELFs through both Cranelift profiles:

- `examples/search.sg` — binary search over a sorted slice. Returns `14`
  (index 4 for key 23, length 10 for absent key 99).
- `examples/bits.sg` — population count of a u32 by bit scanning. Returns
  `54` (0+1+8+32+13).

Both use only the implemented scalar subset (no `else if` chaining — `else`
requires a block; shift counts are `usize`; hex literals unsupported — decimal
only; no nested functions or array-by-value parameters).

## 5. Reference implementations (new, `benchmarks/reference/`)

C and Rust oracles for the two examples, producing identical exit codes:

- `search.c` / `search.rs` → 14
- `bits.c` / `bits.rs` → 54

These serve as correctness oracles and performance baselines. Verified locally
with gcc -O2 and rustc -O.

## 6. CI (new, `.github/workflows/`)

- `ci.yml`: builds the compiler, runs `cargo test --workspace --locked`,
  `cargo fmt --all --check`, `cargo clippy -D warnings`, verifies all examples
  check+eval, and cross-checks the C/Rust reference binaries against the Segel
  binaries.
- `segel-support.yml`: grammar parser generation + corpus tests, Zed manifest
  TOML validation, and example syntax sanity checks.

## 7. What remains / recommended next priorities (for the primary agent)

Language/compiler work (owned by the primary agent; do NOT modify):

- Packages/imports, structs, floats, strings/bytes
- Stored/returned references, general lifetimes, generics
- Concurrency, host capabilities/effects, FFI, user destructors
- `else if` chaining, hex literals, nested functions, array-by-value params
  (surface limitations discovered while authoring examples)

Recommended next development priorities:

1. **Language server adapter (task 4):** build an isolated LSP adapter on top
   of the existing `segel session` JSON Lines protocol
   (`open`/`check`/`symbols`/`edit`), prioritizing document sync, diagnostics,
   and symbol discovery. Document required compiler interfaces (incremental
   dependency invalidation, body-level checks, hover/go-to-def) rather than
   modifying compiler internals.

2. **More verified scalar examples (task 6):** within the implemented subset,
   good candidates: fixed-capacity data structures, small FSMs, numerical
   algorithms, CPU-instruction decoder skeletons (bit parsing only). Validate
   each against `segel eval` and both native profiles; document any compiler
   limitation instead of working around it.

3. **Benchmark infrastructure (task 8): completed since this handoff.** The
   tree now includes scalar, packet-table, binary-parser, hosted-stream,
   byte-initializer, session and project pilots, with independent oracles and
   a `VmHWM` helper that resolves small executables below the old `wait4`
   floor. See [`benchmarks/`](benchmarks/README.md).

4. **Testing (task 10):** property-based/regression fixtures for edge cases
   (checked casts, trap ordering, borrow conflicts, range inference conflicts,
   enum match exhaustiveness); keep known-failing cases out of required CI.

5. **LLM generation experiments (task 9): completed since this handoff.** The
   six-lane pilot ran with Qwen2.5-Coder 1.5B and produced no validated
   candidate within two attempts; the trusted controls passed. See
   [`benchmarks/generation`](benchmarks/generation/README.md). New local-model
   runs still require a reachable server and cached model; do not invent
   results or incur paid API costs.

Blockers:
- The current environment has no running local model server or cached model,
  so no new generation run was added in this snapshot. Earlier pilot records
  are retained with their provenance.
- `wasm32-wasip2` Rust target is installed for Zed extension builds, but the
  Zed GUI could not be exercised headless in this environment; the extension
  manifest and queries follow Zed's documented format and TOML validates, but
  a live Zed load test was not possible.
