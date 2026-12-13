# Runtime and standard library

Keep the native runtime small and make memory and host effects traceable through ordinary calls. Put common safe operations in the standard library so generated applications reuse reviewed bounds checks, parsers, and allocation policies. Separate the mandatory executable ABI from opt-in library code.

## Runtime alternatives

| Design | Benefits | Risks and disposition |
| --- | --- | --- |
| Freestanding allocation-free core, narrowly scoped host modules | One bounds, arithmetic and trap policy across native binaries and restricted targets. Applications can bring their own startup or host grants. Ordinary core functions bring few transitive dependencies. | More platform support lives in adapters and service contracts. Start with one target, a small core, and one hosted adapter. |
| A single runtime with ambient allocator, I/O and scheduler | Convenient familiar idioms and mature implementation lessons from managed ecosystems. Implicit escape placement can remove some allocations. | Collector and scheduler are part of startup, footprint, and program behavior. Authority and allocation can be difficult to discover. Keep this as a comparator where idiomatic competitors use it. [Go GC guide](https://go.dev/doc/gc-guide) |
| Universal data stacks and built-in growable values | Goose can make append and aggregate construction cheap when static lifetime and placement restrictions hold. A language with one allocation model can optimize common operations uniformly. | Couples runtime reservation, pointer stability, interleaving rules, backend layout, and platform support. Test grow-in-place and scoped placement independently, including retained memory between phases. [Goose specification](https://github.com/aardappel/goose/blob/master/docs/goose_spec.md) |
| Linker-selected capability and memory providers | A specialized device can compile a previously verified subset with different startup and adapters. Adapters can be selected at build time with no per-call indirect dispatch when the binding is known. | Require an exact provider ABI and conformance suite. Provider choice enters artifact cache provenance and tests. Avoid arbitrary replacement of trusted providers in the generated-safe profile. |

Zig documents a convention of passing allocator functionality explicitly. Rust shows feasibility of a separate core plus fallible reserve APIs. Segel additionally separates ordinary allocation-free operations from growable storage and grants access to host resources through explicit capabilities. Use WASI's descriptor-relative resource APIs as a reference model for a native host boundary while keeping the intended native ABI. [Zig memory documentation](https://ziglang.org/documentation/0.15.2/#Memory) · [Rust core](https://doc.rust-lang.org/core/) · [Rust Vec fallible reservation](https://doc.rust-lang.org/alloc/vec/struct.Vec.html#method.try_reserve_exact) · [WASI filesystem proposal](https://github.com/WebAssembly/WASI/blob/main/proposals/filesystem/README.md)

## Components and dependencies

The [stream module](../stdlib/stream.sg) is a source library for hosted
projects. Add it to the project manifest as `stream`. Its
`read_up_to(input, &mut buffer)` fills caller storage or returns the
number of bytes read at EOF. The count distinguishes clean EOF from a
truncated fixed-size record. `write_all(output, &buffer)` completes
partial writes. Both retry interruptions, propagate other errors, and
skip empty buffers. Buffer contents and transferred output reflect any
completed progress on error. These helpers take explicit stream
capabilities, declare `effects(io)`, and allocate no heap storage.
Rust's `Read::read_exact` reports a short read as `UnexpectedEof`,
and `Write::write_all` reports a non-empty zero-byte write as
`WriteZero`. Segel's host maps the latter to `WouldBlock`.
[Rust Read](https://doc.rust-lang.org/std/io/trait.Read.html#method.read_exact) ·
[Rust Write](https://doc.rust-lang.org/std/io/trait.Write.html#method.write_all)

The [records module](../stdlib/records.sg) batches fixed-width records
into caller-owned storage. `read_records` requires a positive record
width and room for at least one record. It retries interrupted reads,
stops at EOF or the next other error, and leaves the bytes already read
in the buffer. The result gives a count of complete records and a
trailing-byte count. `record_stop` exposes whether the aligned prefix
filled, EOF arrived, or the host returned an error. Consumers can drain
the complete prefix before handling either terminal case. Reads never
touch the unused suffix past the aligned capacity. A full batch can be
followed by a zero-record EOF batch. Callers opt into filling the batch
and choose when to publish the transformed output.
`write_records` checks the complete encoded prefix against the
caller-owned output buffer before it calls `write_all`.
`record_boundary` projects the framing outcome, including a distinct
`.Truncated` variant for EOF after a partial record. It preserves the host
error and lets the caller consume completed records first.

- **Core.** Fixed-size layout values, arrays, bounded views, checked integer operations and explicit wrapping intrinsics, tagged results, pure parsing and byte algorithms, and operations that write into caller-provided storage. Provide a tiny reviewed target ABI for traps and compiler-required low-level helpers. Inspect linked imports and relocations for unexpected dependencies, math helpers, initialization code, or allocator or scheduler symbols.
- **Hosted adapter.** Trusted startup handles process entry and supplies only the resources configured for that program. Thin target-specific wrappers implement operations on explicit authority handles, translate partial I/O and stable error classes, and prevent raw handles from crossing into safe code. Ordinary core code stays independent of process environment, clocks, filesystem, randomness and networking. Expose those services selectively in future milestones. A trap terminates without unwinding. Recoverable failures return tagged results. Final I/O such as delivering buffered output or recording a close error belongs to an explicit fallible operation.
- **Storage extension.** Start with caller buffers, then add fixed-capacity containers and fallible owned buffers with visible capacity, allocation, and growth. Choose trustworthy deallocation metadata that lives with owned storage and cannot grant general allocation authority. Require checks for allocation size, alignment, initialization, and overflow before calling the provider. A failed reserve leaves the original buffer intact. Calls that can reallocate take exclusive access to the owner. Preserve visible failures and budget charges when optimizing a reserve. Delay arenas requiring reference storage or returned borrows until type-system support or safe bounded-handle APIs exist. See [memory design](memory-efficiency.md).
- **Library policy.** Keep array and checked-slice operations, explicit capacity and failure, UTF-8 validation, integer parsing, and formatting to caller buffers as canonical recipes. Keep allocation-backed convenience, networking, scheduling, and platform policy outside the core. Review each added library API for dependency fan-out, link footprint, common-case capacity, and first-attempt success in generated use. Prefer a small API with named semantics over many interchangeable wrappers.

Design modules in a dependency order with the target-independent core at the bottom. Emit functions and their constant data into individually discardable sections when the linker supports it. Packaging and cache keys record target ABI and host provider version. A build check should enumerate linked sections, imports, retained standard-library code, and capability providers. A freestanding fixture should build with only the selected entry, trap, and required memory helpers.

## Fallible hosted storage milestone

Start with affine, opaque `Alloc` and `ByteBuf` types. The provider transfers a configured allocation permit at most once from `Host`. `new_buf(&mut Alloc, min_capacity)` and `reserve(&mut Alloc, &mut ByteBuf, min_capacity)` request a minimum capacity and return a `Result`. A reserve at or below current capacity is a no-op. `push(&mut ByteBuf, byte)` appends one initialized byte or reports insufficient capacity. Indexed get and set trap on `index >= len`. Length is the initialized prefix, capacity is a separate observable bound, and initial length is zero. The first implementation can reserve the exact requested capacity or use a documented deterministic growth policy. The API exposes the granted capacity. General owning boxes and custom allocator contexts can follow the byte-buffer trials.

Each buffer holds private release metadata for a process-lifetime provider and a quota identity. Creating or growing storage requires a permit for that identity. A request under a different authority fails without mutation. A no-op reserve still requires a matching permit. Use checked size arithmetic and report overflow, denial, quota failure or allocator failure with a typed result. Successful reserve preserves the initialized prefix. All failure paths preserve the previous contents, capacity and logical charge. A quota tracks the functional capacity of live buffers. For a reserve from C to D, atomically validate the logical change D − C, and separately measure physical peak which can approach C + D while copying. Normal owner release restores its logical charge without a general allocation privilege or source borrow of the allocator. Preserve charge and failure even when a compiler replaces the physical allocation. A trapping process leaves external resource reclamation to its isolation boundary.

The initial hosted stream API and the I/O grant identity are defined by the [language specification](language-specification.md). The storage API is designed here and admitted after its versioned contract and conformance suite land at M3b.

## Expected operation costs

| Operation | Theoretical or specified cost | Validation |
| --- | --- | --- |
| Borrowed slice of an existing allocation | Constant-size base and length descriptor, zero allocation. A 64-bit pointer plus 64-bit length occupies 16 bytes before surrounding padding in the proposed native representation. Range creation checks boundaries. | Inspect object layout and optimized view formation. Test invalid ranges and arithmetic overflow before offset calculation. |
| Indexed load from an initialized view | One bounds decision and a data load in the abstract operation. Code may subsume the check under a validated loop bound. | Compare emitted checks against boundary tests. Report cycles and instructions on short and streaming views. |
| Format an integer or copy bytes into caller storage | Zero allocations. Writing `n` bytes costs `O(n)`; small integers need little temporary state of fixed maximum size. Return capacity failure or progress as the particular API specifies. | Trace allocator calls, output length and remaining capacity. Verify small and full buffers. |
| Append to a growable buffer | Existing capacity gives constant-time element placement. A growth policy of doubling gives amortized constant movement for fixed-size elements, with a worst-case linear relocation. With separate old and new buffers, a growth from capacity `C` to `2C` can temporarily require `3C × sizeof(T)` payload bytes. Reserved memory, allocator metadata and still-live element cleanup cost add to this estimate. | Count total copies and peak live bytes for geometric growth and pre-reserve. Test failure, release and unchanged contents at every allocation boundary. |
| Host write of a borrowed buffer | No language-level output allocation. Host calls can write fewer bytes, block, or fail. Number of syscall retries depends on the chosen operation's contract and host behavior. | Observe byte count, syscall count, and complete failure outcomes. Compare one write and explicitly buffered variants under identical host conditions. |

**Plan for resolution of a common conflict.** An allocating convenience routine can save generation tokens while hiding recurring allocation, larger peak memory, or an undesirable failure boundary. Provide the same algorithm with caller-buffer and allocating entry points if demand warrants both. Document which call can allocate and ensure effect declarations agree. Compare tokens and retries across the task, along with allocation traffic and steady-state cost. Use a premeasurement model such as `T_total = T_task + N_runs × T_run` for a representative deployment horizon `N_runs`. Keep task-to-executable latency and application run-time objectives separately visible. Advance a convenience wrapper only when the measured developer and runtime trade-off is acceptable for named workloads and it preserves safety.

## Ordered reductions and bulk array operations

Use a callable library surface with explicit view mutability. Start with these allocation-free kernels, each with an empty external effect set and a checked scalar reference.

| Proposed library operation | Scalar contract and optimization conditions |
| --- | --- |
| `core::sum_u32_checked(values: &[u32]) -> u32` | Start at zero and add in index order. Stop on the first overflow according to the scalar reference, with the call as the public trap site. Prefix and range proofs can enable vector operations. No host operations or allocation. |
| `core::fill_bytes(dst: &mut [u8], value: u8) -> ()` | Write each byte in increasing index order under one exclusive loan, including a no-op for empty input. Traces have no partial host writes. Lower to a memory routine or vector stores only when their bounds and platform requirements are proved. |
| `core::copy_exact_bytes(dst: &mut [u8], src: &[u8]) -> Result<(), CopyError>` | Require simultaneous disjoint mutable/shared views. A length mismatch returns the sole `LengthMismatch` variant before any destination write. Equal lengths copy every byte in increasing index order. Use memcpy only under its exact non-overlap, length and alignment contract. |

The implementation can start with ordinary core loops. Recognize kernels from trusted identities rather than from user function names. Never insert extra buffers or change expected `Result` and trap behavior. A dedicated bulk expression would pay off if it expresses fusion or a memory access contract which these APIs and ordinary loops cannot convey. Evaluate that after using fused serial mask/sum, explicit separate passes, contiguous copy/fill and larger bounded inputs. Forming a fully general reducer would add callback, effect and relationship inference. Start with named numeric contracts and preserve associative wrapping arithmetic as a separate operation from checked arithmetic.

## Isolated ELF link experiment

**Measured on x86-64 Linux with GCC 16.2.1 and GNU ld.bfd 2.47.** Compile and link the following two test files. The cold function stands in for an unused adapter. Each executable returns zero. The linker switch is the only difference between the two links.

```c
/* main.c */
unsigned core(unsigned);
int main(void) { return core(20) != 42; }

/* adapter.c */
unsigned core(unsigned x) { return 2u*x + 2u; }
static const unsigned char table[8192] = {7, 91, 5};
unsigned cold_host(unsigned i) { return table[i % 8192u]; }
```

```sh
cc -O2 -ffunction-sections -fdata-sections -fno-lto -c main.c adapter.c
cc -fno-lto -fuse-ld=bfd -Wl,--no-gc-sections main.o adapter.o -o retained
cc -fno-lto -fuse-ld=bfd -Wl,--gc-sections main.o adapter.o -o granular
./retained
./granular
size -A retained granular
nm retained granular
wc -c retained granular
```

| Link | File bytes | .text bytes | .rodata bytes | `cold_host` |
| --- | ---: | ---: | ---: | --- |
| Retained | 24,096 | 322 | 8,224 | Present |
| Granular | 15,664 | 293 | Absent | Absent |

This confirms unused-function and constant elimination for this object layout, linker and input. The 8,192-byte table makes the effect visible. Measure Segel outputs with realistic adapters once the native emitter exists. Test registration roots and required trap helpers alongside elimination, since intended entry points can be lost when section reachability is wrong. Native code size, linked imports and link latency remain distinct metrics. [ELF section retention in lld](https://lld.llvm.org/ELF/start-stop-gc.html)

## Runtime acceptance

Validate the core against integer and slice edge cases, invalid UTF-8, insufficient capacity, formattable extremes, and deterministic normal cleanup. Compare a full-library link with the leaf fixture to locate unwanted dependencies. For hosted code, validate permissions, resource limits, deterministic fixtures, partial operations, and errors before testing performance. Record startup time, file and mapped bytes, retained runtime code, total allocations and high-water RSS, plus source tokens and correctness attempts under equivalent checks. Stage richer providers, placement optimizations, and concurrency behind the [implementation roadmap](roadmap.md).
