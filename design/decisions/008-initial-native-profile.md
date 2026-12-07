# ADR 008 · Initial native scalar profile

Status: implemented for the initial single-module scalar slice; the implementation has since extended to fixed arrays and slices, copyable structs, nominal enums, closed local projects and manifest-granted standard streams. See the [implementation log](../../PROGRESS.md) for the current scope.

Start with the independently checkable scalar subset in order to measure actual native results early. Use Cranelift 0.138.1 in the Rust workspace, which raises the minimum Rust compiler version to 1.97. The generated ELF contains no hosted capability providers. A small trusted Linux x86-64 entry assembly file maps the I32 result to process status and emits a 16-byte trap record to stderr before exiting with status 125. The record is ASCII `SGL1`, then trap ordinal, starting byte offset, and ending byte offset as little-endian U32s. Environmental stderr and process failures remain subject to the core's external-resource limits.

Cranelift's object emitter avoids an intermediate C translation. Keep optimization-disabled and speed profiles over the same checked semantics. The system C compiler driver performs assembly and linking; the linker input is explicitly freestanding. Link into a staging directory on the output volume and replace the output only after success. The scalar profile is a vertical slice while the full conformance and package gates remain open.

Evaluate LLVM and QBE with matching arithmetic and independent result oracles. Measure cold compile work, pure backend phases where accessible, executable timing, and process memory. Revisit target selection, link method or backend if either limits the task-to-executable budgets. [Compiler architecture](../compiler-architecture.md), [roadmap](../roadmap.md).
