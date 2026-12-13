# CHIP-8 in Segel

This project has an SDL3 application and a freestanding headless runner
that share the same Segel CPU, ROM loader, and timer code.
The interactive manifest configures a 64×32 framebuffer, a physical
keyboard mapping, monotonic pacing, and mono PCM.

## Run

Build Segel on x86-64 Linux with a C toolchain. The interactive profile
also requires SDL3 development files and `pkg-config`.

```sh
cargo build --release -p segel
python3 examples/chip8/verify.py target/release/segel --demo-rom /tmp/segel-demo.ch8
target/release/segel build examples/chip8/interactive.sgproject -o /tmp/segel-chip8
/tmp/segel-chip8 < /tmp/segel-demo.ch8
```

Press **X** to draw the demo sprite and trigger the sound timer. Press
**Escape** or close the window to exit. To use another ROM, redirect it
into stdin.

| Physical keys | Guest keys |
| --- | --- |
| `1 2 3 4` | `1 2 3 C` |
| `Q W E R` | `4 5 6 D` |
| `A S D F` | `7 8 9 E` |
| `Z X C V` | `A 0 B F` |

## Compatibility

This profile implements classic CHIP-8 with 4 KiB of RAM, 16 registers,
a 16-entry return stack, 60 Hz timers, and ROMs loaded at `0x200`. It
uses `Vy` as the shift operand, clears `VF` on logic instructions,
increments `I` on register transfers, and adds `V0` for `Bnnn`.
Sprites wrap their starting coordinates and clip at the edges. A
key wait accepts a held key and picks the lowest guest key if several
are held. A fixed PRNG seed makes headless runs reproducible.

`CYCLES_PER_FRAME` in [layout.sg](layout.sg) controls instruction pacing and defaults to
12 instructions per 60 Hz frame. Display updates occur at the next
host presentation. The profile excludes COSMAC machine-code calls,
the original display-wait timing quirk, and SUPER-CHIP or XO-CHIP
extensions. [CHIP-8 compatibility reference](https://chip-8.github.io/extensions/)

## Validate

The verifier runs independent state and framebuffer cases, checks
scripted keyboard input and PCM on both interpreter profiles, and
exercises partial stream transfers with the reference evaluator.

```sh
cargo build --release -p segel --features llvm
python3 examples/chip8/verify.py target/release/segel --llvm
```

To validate against the IBM, Corax+, and Flags ROMs, add
`--test-suite /path/to/chip8-test-suite/bin` using the v4.2 release.
The verifier pins the ROM hashes and compares all 2,048 pixels with
the published expected images. [Timendus CHIP-8 test suite v4.2](https://github.com/Timendus/chip8-test-suite/releases/tag/v4.2)

For a single deterministic run:

```sh
target/release/segel build --shared-ir examples/chip8/headless.sgproject -o /tmp/segel-chip8-headless
/tmp/segel-chip8-headless < /tmp/segel-demo.ch8 > /tmp/segel-state.bin
```

The headless runner executes up to 120 frames with no keys held. It
writes the little-endian program counter and index, one byte each for
stack depth, delay, sound and guest error, and the little-endian PRNG
state. The 16 registers and 2,048 row-major pixel bytes follow.
