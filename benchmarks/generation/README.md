# Local decoder generation

The harness asks a local Ollama model for one packed-record decoder in
Segel, Rust, C, C++, Zig, and Goose. Each language starts with a trusted
control. The native oracle checks 160 cases for the decoded value and the
ordered length, tag, and checksum failures. A generated candidate can receive
one repair attempt from compiler or test feedback.

The [recorded Qwen2.5-Coder 1.5B experiment](qwen-coder-pilot/results.json)
validated all six controls and zero generated candidates under its two-attempt
budget. That result describes this task, model, and prompt. See
[matched development workflows](../llm-devcost/README.md) for broader tasks
and hosted comparisons.

## Run the harness

Use Linux with Bubblewrap, GCC and G++, and the toolchains listed below.
Pass the Rust toolchain directory containing `bin/rustc`. Pass the Segel executable and the directories containing the Goose and Zig
executables.

```sh
cargo build --release --locked -p segel
python3 benchmarks/generation/pilot.py \
  --segel target/release/segel \
  --rust "$(dirname "$(dirname "$(rustup which rustc)")")" \
  --goose "$(dirname "$(realpath "$(command -v goose)")")" \
  --zig "$(dirname "$(realpath "$(command -v zig)")")" \
  --output /tmp/segel-generation-controls --controls-only
```

For generation, drop `--controls-only` and supply a locally provisioned
`--model`. The harness defaults to `http://127.0.0.1:11439`. Set
`--url http://127.0.0.1:11434` for a server on Ollama's usual port.
The output retains the controls, candidate requests and responses,
validation records, and toolchain metadata. Candidate builds and execution
use a network-isolated Bubblewrap environment with resource limits.
