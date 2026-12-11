# Binary record parsing

The [two-module project](project.sgproject) scans 2,097,152 records from a
deterministically filled buffer. Records contain little-endian IDs and
lengths, a kind byte, a big-endian word, and a little-endian rotation count.
An independent Python oracle predicts the sum, record count, and rotated-word
checksum. A smaller fixture is also checked through the reference evaluator.

## Results

| Route | Median build (ms) | Median runtime (ms) | Retired instructions |
| --- | ---: | ---: | ---: |
| Established Cranelift | 15.36 | 8.60 | 143.4 M |
| Shared Cranelift | 15.10 | 4.84 | 76.3 M |
| LLVM | 60.02 | 2.05 | 29.9 M |

The shared IR can prove that a constant-offset access fits inside the exact
view guarded by a checked expression such as `offset + 16 <= data.len`.
The proof retains overflow checks and removes only redundant address checks.
The 18 shuffled blocks on CPU 8 verified every summary and checked stable
executable hashes. Instruction counts come from one warm-up run per route.
[Raw samples and matched proof control](shared-window-proof.json)

## Run the benchmark

```sh
cargo build --release --locked -p segel --features llvm
python3 benchmarks/binary/run.py --segel target/release/segel \
  --zig "$(command -v zig)" --goose "$(command -v goose)" \
  --shared --perf --lanes segel segel_shared segel_llvm \
  --samples 18 --output /tmp/segel-binary.json
```

The script records GCC, G++, Rust, Zig, Goose, and Clang versions. Pass
`--cpu` to select an available logical CPU and `--baseline-segel` for a paired
shared Cranelift control. The cross-language lanes and single-file control are
also available through `--lanes`. [Harness](run.py)
