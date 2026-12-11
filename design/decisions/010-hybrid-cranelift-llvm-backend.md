# 010. Hybrid Cranelift+LLVM backend (planned)

Status: proposed (interface reserved, not implemented)

## Goal

Reduce total LLM-driven development cost and native runtime cost by using:
- **Cranelift** as the default fast path (low compile latency, no LLVM init/dependency on the common path).
- **LLVM** as an optional selective backend for optimization islands / hot functions when the extra compile cost pays off.

This must not regress correctness, trap behavior, ABI/layout, or runtime semantics.

## Constraints / invariants

- Same observable program behavior for a given checked `Program` regardless of backend selection (except compile-time/resource differences).
- Same ABI/layout/trap/runtime symbol contracts:
  - entry symbol: `segel_entry`
  - internal functions: `segel_fn_{index}` (stable by function index)
  - imports: `__segel_trap(i32,i32,i32) -> noreturn trap`, `malloc(i64)->i64`, `free(i64)`, optional `__segel_read`/`__segel_write`
  - struct passing/return follows existing rule: packed scalar-only <=8-byte structs in register (`I64` carry); others by hidden pointer / memory layout from `segel-core`.
  - trap kinds/spans and checked arithmetic/memory rules remain authoritative (`segel-core` semantics).
- Cranelift fast path must not require LLVM libraries to be present or initialized.
- Backend selection must be explicit/reproducible in CLI/options and recorded in benchmark provenance.

## Minimal interface (current reservation)

`segel-native` exposes:
- `Backend::{Cranelift, Llvm}` (Llvm reserved/rejected for now)
- `Optimization::{None, Speed}`
- `BuildOptions { optimization, backend, function_optimization }`
- `optimization_for(function_name)` as the selection hook
- `object_with_options` / `executable_with_options`

Planned extension (not implemented):
- `Backend::Hybrid` or per-function backend override (`function_backend`)
- optional feature-gated LLVM codegen (`llvm` cargo feature) so default builds have no LLVM dependency
- `objects_with_options()` returning multiple object artifacts when islands use different backends/opt configs, linked by existing `cc` link step

## Selection model

Default: all functions Cranelift + `Speed` (or `None` with `--no-opt`).

Selective optimization islands (planned):
- per-function opt override (e.g. `--opt-fn=name:speed|none`) compiled as separate object module(s), linked together.
- requires identical signature/import/layout decisions across modules (shared decision logic in `segel-native`, not duplicated per backend).

Selective hybrid backend (planned):
- per-function backend override for hot functions (`--backend-fn=name:llvm`), default Cranelift.
- auto policy inputs (future): profile counters / call-loop heuristics / size thresholds; must record decision provenance.

## Implementation stages

1. **Plumbing (done partially):** options/API/CLI reservation; no behavior change.
2. **Opt islands (Cranelift-only):** emit per-opt-level modules with shared function IDs/signatures/imports; link multiple objects. Validate with differential tests and benchmark.
3. **LLVM backend (feature-gated):** lower same checked/core program to LLVM IR/object with identical ABI/trap/runtime calls and layout. No LLVM on default build.
4. **Hybrid selection:** per-function backend choice, then profile-guided heuristics. Benchmarks must include compile+run+total cost.

## Evidence required before enabling by default

- Differential/model equivalence for existing tests and benchmark programs.
- Benchmark provenance: compiler SHA, backend/opt map, target, CPU governor/freq, tool versions, commands.
- Report compile-time delta, runtime delta, and total task cost delta; include failures/uncertainty.


## Measured implementation

The shared route lowers checked functions once, groups them by backend and
optimization level, and links objects with one symbol convention. Slices of
scalars and structs use a pointer followed by an element count on
x86-64 Linux. Packed scalar-field structs cross calls in one integer register
while array and slice operations use their declared byte stride.
Inline enums pass the payload word and discriminant word as separate
64-bit machine arguments and return the same pair. Giving the words
separate argument positions keeps this convention consistent when a value
straddles the call's register and stack arguments.
Each object declares the functions it defines and the external functions
its instructions call directly. Further dependencies compile in their
own groups and resolve at link time.
Unpacked structs use the checked byte layout in stack storage. A call
passes a read-only pointer to the argument's immutable snapshot. An
unpacked result uses a caller-owned writable slot at the first argument
position. The callee writes it before returning, so no pointer to a
callee frame escapes. Packed structs retain the one-word convention.
The verifier checks value definitions, dominating operands, widths, call
signatures and read/write permissions. Stream operations carry a typed
capability and byte view. Capability parameters disappear from the
machine signature after verification. Both backends call the same
runtime stream functions. The established Cranelift route covers owned
storage.

The scalar and fixed-frame pilot found no runtime benefit from LLVM.
The mixed packed-record kernel was 25% faster and took approximately 20 ms
longer to build than shared Cranelift, for a break-even near 15 executions
of that workload. Selection remains explicit while measurements span too
few kernels to justify a policy.
[Benchmark protocol and samples](../../benchmarks/hybrid/README.md).
