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
    "input": {"keyboard": true, "bindings": {"left": ["KeyA", "ArrowLeft"]}},
    "timing": {"monotonic": true, "sleep": true},
    "audio": {"sample_rate": 48000, "channels": 1, "queue_frames": 2400}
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
| `input` | `host::held(.left) -> bool` | Query the current state of a declared keyboard action. |
| `input` | `host::pressed(.left) -> bool`, `host::released(.left) -> bool` | Query transitions accumulated by the latest poll. A tap within one poll can set both flags. |
| `input.groups` | `host::held_mask(.movement) -> u32` | Read a group's held actions as bits in the order declared in its manifest array, starting at bit 0. |
| `audio` | `host::submit_pcm(&[u8]) -> bool` | Queue complete frames of interleaved signed 16-bit little-endian PCM. Returns false for a partial sample frame, a full queue, or a backend error. Submission is all-or-nothing. |
| `audio` | `host::queued_pcm_frames() -> u32` | Report pending input frames, excluding device-side latency. A backend error returns the maximum `u32`. |

Window dimensions range from 1 to 8,192. Framebuffer dimensions range
from 1 to 1,024 and require a window. Entries are validated before
lowering. Native SDL3 presentation uses nearest-neighbor letterboxing
and one reusable texture. Enabling `vsync` requests synchronized
presentation. If SDL cannot enable it, startup fails explicitly.

Keyboard actions require a window. Each has up to eight physical keys.
Key aliases use OR semantics. Repeats do not produce new edges. Losing
focus releases held keys. Available keys are `KeyA`–`KeyZ`,
`Digit0`–`Digit9`, the four `Arrow` directions, `Space`, `Escape`,
`Enter`, `Tab`, `Backspace`, `ShiftLeft`, and `ShiftRight`.

Add `"groups": {"movement": ["left", "right"]}` inside `input` to read
multiple actions in one call. A group accepts up to 32 distinct
declared actions. For example, the CHIP-8 project declares its guest
keypad order in the manifest and reads it directly as a bitmask.

Audio supports 8,000–96,000 Hz mono or stereo. Choose a queue capacity
up to one second. The SDL playback device drains the queue independently.
An underrun produces silence. Exiting discards pending samples.

## Build and run

On x86-64 Linux, install SDL3 development files (3.2 or later) and
`pkg-config` for windowing or audio. Timing-only applications link the
system C runtime. A project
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

Script input with a sorted `keys` array such as
`[{"poll":1,"change":{"down":"KeyA"}},{"poll":2,"change":"focus_lost"}]`.
Polls are numbered from one. The script supports both `down` and `up`
events. Virtual audio drains according to elapsed virtual milliseconds.
`expect_pcm` checks up to 256 checksums of accepted nonempty PCM
submissions. Set `fail_audio` to inject backend failures.

```sh
target/release/segel test-ir examples/framebuffer/framebuffer.sgproject <<'JSON'
{"function":"app::main","cases":[{"host":{"application":{"open_polls":2,"poll_ms":4}},"expect_frames":["db196fda29181325","1d24a4a3e3497b25"]}]}
JSON
```

The shared IR interpreter requires a simulator provider for application
operations. The independent reference evaluator covers computation and
standard streams. Its application operations fail explicitly.

## Native display and audio smoke test

Run `scripts/check-sdl target/release/segel` from a local graphical Linux
session with SDL3 development files, pkg-config, a C compiler and an
audio device. Two windows open briefly. The script loads a test-only
[probe](../scripts/sdl-probe.c) into each newly built demo. It forwards
presentation calls, checks for changing 64×32 textures, sends X press and
release events through SDL, and requests a clean exit after 32 polls.
CHIP-8 must submit two PCM blocks containing nonzero samples. The probe
mutes its own audio stream. This verifies submission to the driver.
Physical key input, display appearance and audible playback still need a
manual check. No test hooks are linked into distributed applications.
