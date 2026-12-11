# Scalar checksum

The workload performs 12 million dependent `u32` updates using shifts,
XOR, and wrapping addition. Every native executable checks the final checksum
against an independent Python oracle. The kernel primarily measures scalar
arithmetic with little memory traffic.

| Segel route | Median build (ms) | Median runtime (ms) |
| --- | ---: | ---: |
| Established Cranelift | 9.14 | 19.00 |
| Shared Cranelift | 8.85 | 19.09 |
| LLVM | 28.48 | 20.89 |
| LLVM kernel with Cranelift entry | 26.83 | 20.81 |

Build time includes linking. The Segel lanes in this report run the same mixed
arithmetic kernel, pinned to CPU 0 on an Intel Core Ultra 5 125H.
[Raw backend samples](../hybrid/padded-copy-controls.json)

## Run the benchmark

For the backend comparison, build with the `llvm` feature and put
`clang` on `PATH`.

```sh
cargo build --release --locked -p segel --features llvm
python3 benchmarks/hybrid/run.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse --short HEAD)" --workload scalar \
  --samples 12 --output /tmp/segel-scalar-backends.json
```

The [cross-language harness](run.py) also supports Rust, C, C++, Goose,
Zig, and handwritten LLVM IR and QBE. Use the [cross-language run record](results-02d16d5f.json)
for its toolchain versions, safety modes, and peak-memory samples. The
handwritten IR lanes have a different frontend and linking setup. The
[process RSS helper](../tools/peak-rss.c) measures the target process.
