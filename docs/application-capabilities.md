# Application capabilities

A format 1 `.sgproject` can grant a manual application host through its
optional `capabilities` object. Keep standard-input and standard-output
grants in the existing `streams` list. A project can use both in the same
entry point.

```json
{
  "format": 1,
  "root": "app",
  "modules": [{"name": "app", "path": "main.sg"}],
  "capabilities": {
    "window": {"title": "Segel", "width": 640, "height": 320, "resizable": true},
    "graphics": {"width": 64, "height": 32, "vsync": false},
    "timing": {"monotonic": true, "sleep": true}
  }
}
```

The root returns `i32`, declares `effects(io)`, and takes the standard
stream parameters corresponding to its stream grants. The compiler makes
the operations below available directly under `host::`. Each operation
requires its grant and `effects(io)` on the enclosing function. The
platform owns the singleton window and presentation state. Segel code
owns the pixels and passes a shared byte slice for the duration of each
presentation call.

| Grant | Operation | Behavior |
| --- | --- | --- |
| `window` | `host::poll() -> bool` | Drain pending window events and report whether the window remains open. A close request latches until exit. |
| `graphics` | `host::present(&[u8]) -> bool` | Upload and show one tightly packed RGBA8 frame in row order. Returns false on a closed window, an incorrect byte count, or a presentation failure. |
| `timing.monotonic` | `host::monotonic_ms() -> u64` | Read elapsed monotonic milliseconds from host initialization. A clock failure returns the maximum `u64`. |
| `timing.sleep` | `host::sleep_ms(u32) -> bool` | Sleep for at least the requested interval when successful. Each request is limited to 1,000 ms. Larger requests and host errors return false. |

Window dimensions range from 1 to 8,192. Framebuffer dimensions range
from 1 to 1,024 and require a window. Entries are validated before
lowering. Native SDL3 presentation uses nearest-neighbor letterboxing
and one reusable texture. Enabling `vsync` requests synchronized
presentation. If SDL cannot enable it, startup fails explicitly.

## Build and run

On x86-64 Linux, install SDL3 development files (3.2 or later) and
`pkg-config` for windowed builds. SDL3 is resolved only for a window
grant. Timing-only applications link the system C runtime. A project
with only standard-stream or pure computation requirements keeps the
freestanding linker and startup code.

```sh
cargo build --release -p segel
target/release/segel build examples/framebuffer/framebuffer.sgproject -o /tmp/segel-framebuffer
/tmp/segel-framebuffer
```

The [example](../examples/framebuffer/main.sg) draws a moving two-color
checkerboard. The native startup creates and owns the resources. The
runtime destroys them on return and on Segel traps. Application code
controls polling, presentation, and sleeping. The graphical linker
uses shared IR with Cranelift by default. Builds with the `llvm`
feature can also choose LLVM and mixed partitions.

## Validate headlessly

`test-ir` and the persistent project session's `test_ir` command accept
an `application` fixture inside a case's `host`. The fixture starts at
virtual time zero. `open_polls` specifies how many polls return true.
Each poll advances time by `poll_ms`. Sleeping advances virtual time
without a wall-clock delay. `fail_present` can inject a presentation
error. Successful presents are recorded as 64-bit FNV-1a checksums of
the RGBA bytes. A case can assert them with `expect_frames`. Capture is
bounded to 256 successful presents, and transferring a frame consumes
fuel proportional to its byte count.

```sh
target/release/segel test-ir examples/framebuffer/framebuffer.sgproject <<'JSON'
{"function":"app::main","cases":[{"host":{"application":{"open_polls":2,"poll_ms":4}},"expect_frames":["db196fda29181325","1d24a4a3e3497b25"]}]}
JSON
```

The shared IR interpreter requires a simulator provider for application
operations. The independent reference evaluator covers computation and
standard streams. Its application operations fail explicitly.
