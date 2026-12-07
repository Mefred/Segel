# Fixed byte initializer pilot

Two Segel spellings initialize identical local byte arrays, pass them to the same checked checksum function, and compare the length and sum with a Python oracle. The 12-byte header includes printable text and two control bytes. The 4,097-byte table exercises all byte values and leaves an odd-sized tail. Every build was followed by successful native execution. The reference evaluator checked both spellings before timing.

| Fixture | Form | o200k_base / cl100k_base / Qwen3-4B | Median build (ms) | Linked ELF bytes |
| --- | --- | ---: | ---: | ---: |
| Header | Byte string | 87 / 87 / 96 | 13.366 | 5,040 |
| Header | Scalar elements | 120 / 120 / 141 | 12.922 | 5,072 |
| Table | Byte string | 6,787 / 6,755 / 7,437 | 8.299 | 13,032 |
| Table | Scalar elements | 12,377 / 12,377 / 18,821 | 17.531 | 37,408 |

The table's literal lowers to constant data and a bounded word-copy loop. Its scalar initializer emits a store for each element. Header compile medians are close on this run. The table check isolates initializer size and lowering costs. Native run time, inference compute, and model success were outside the measurement. Token counts cover the complete sources produced by `sources(data)`. [Tokenizer setup](../construction/README.md#reproduction).

The timing uses 21 shuffled pairs per fixture after one warm pair. Each build starts a new release Segel compiler process, includes system linking and reuses filesystem caches. The host ran Linux 7.2.11 on CPU 0 of an Intel Core Ultra 5 125H in `powersave` mode, with Rust 1.99.0 and GCC 16.2.1. The raw compiler counters from Linux `wait4` do not establish compiler process-tree memory consumption. [Raw samples and compiler hash](results.json).

```sh
cargo build --release --locked -p segel
python3 benchmarks/bytes/run.py --segel target/release/segel --output /tmp/segel-byte-initializers.json
```
