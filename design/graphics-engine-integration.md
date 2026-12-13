# Standalone graphics engine boundary

This is a proposed integration boundary for a standalone renderer and UI
engine. Segel's [SDL3 application profile](../docs/application-capabilities.md)
continues to provide the current framebuffer, input, timing, and PCM API.

## ABI and ownership

Use a versioned C ABI with fixed-width fields and explicitly sized
descriptors. Negotiate a version and supported capabilities before
creating a context. Compile checked operations against a Segel adapter
over that ABI. Keep the ABI independent of the internal Segel calling
convention and the host engine's Rust and GPU types.

Represent contexts, surfaces, buffers, textures, and text resources as
distinct opaque handle types. An owning handle may move but cannot be
copied. A borrow stays within the operation that receives it. Validate
handle kind, owning context, and generation inside the adapter so a
recycled resource cannot satisfy an old handle. Define explicit status
values for failed operations and a deterministic order for shutdown.
Operations with observable close failures need an explicit checked
close path in addition to automatic reclamation.

## Bulk data and events

Borrow Segel slices for synchronous uploads and batched rendering commands.
For asynchronous use, require engine-owned storage or a checked ownership
handoff with an explicit completion point. Specify sizes, alignments, row
strides, pixel formats, and bounds at the ABI. Make copies and allocation
boundaries visible. Batch operations so a frame can submit many draws
without a separate host call per draw.

Process window and input events on the owning thread. The first interface
should deliver events through bounded polling into caller-provided storage.
Define overflow, ordering, reentry, and main-thread restrictions before
adding callbacks. Keep device-specific capabilities out of the ordinary
compute path and grant them through the project manifest.

## Validation and distribution

Provide a headless engine adapter with scripted lifecycle events and
virtual time. Observe submitted commands, resource lifetimes, initialized
uploads, and deterministic reference frames. Use a real backend for
presentation and portability checks. Preserve separate tests for the SDL3
runtime and CHIP-8.

Link the engine only when selected by an enabled capability. Key cached
adapter and runtime artifacts by ABI version, backend, grants, target,
native toolchain, source identity, and engine version. Check selected
dependencies and verify unchanged output on freestanding controls. Keep
platform dispatch inside the adapter so alternate renderers can satisfy the
same checked contract.

The first integration gate is a small frame with a batched submission,
scripted input, and explicit buffer cleanup. Compare the simulated command
stream against an independent expected result, then run the same application
on a native window. A full renderer, text engine, and IDE are separate
projects.
