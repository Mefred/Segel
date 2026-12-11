# Fixed byte initialization

The benchmark initializes identical arrays using a byte string or a scalar
element list. The checker and reference evaluator validate both forms. The
generated native program checks a Python-computed length and sum. The
4,097-byte table covers every byte value and ends with an odd-sized tail.

| Fixture | Form | Tokens (o200k / cl100k / Qwen3) | Median build (ms) | ELF bytes |
| --- | --- | ---: | ---: | ---: |
| 12-byte header | Byte string | 87 / 87 / 96 | 9.29 | 5,000 |
| 12-byte header | Scalar elements | 120 / 120 / 141 | 9.50 | 5,032 |
| 4,097-byte table | Byte string | 6,787 / 6,755 / 7,437 | 7.73 | 13,032 |
| 4,097-byte table | Scalar elements | 12,377 / 12,377 / 18,821 | 16.36 | 37,376 |

Large byte strings lower to constant data and a bounded copy. The table
compares 21 shuffled pairs of fresh builds with system linking. Source
tokenization measures complete authored programs. Runtime and model
generation are outside this benchmark. [Raw samples](results-02d16d5f.json)

```sh
cargo build --release --locked -p segel
python3 benchmarks/bytes/run.py --segel target/release/segel \
  --output /tmp/segel-byte-initializers.json
```

[Byte-buffer example](../../examples/byte-buffer.sg) ·
[Source token benchmark](../authoring/README.md)
