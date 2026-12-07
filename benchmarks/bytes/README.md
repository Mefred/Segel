# Fixed byte initializer pilot

Two Segel spellings initialize identical local byte arrays, pass them to the same checked checksum function, and compare the length and sum with a Python oracle. The 12-byte header includes printable text and two control bytes. The 4,097-byte table exercises all byte values and leaves an odd-sized tail. Every build was followed by successful native execution. The reference evaluator checked both spellings before timing.

| Fixture | Form | o200k_base / cl100k_base / Qwen3-4B | Median build (ms) | Linked ELF bytes |
| --- | --- | ---: | ---: | ---: |
| Header | Byte string | 87 / 87 / 96 | 9.293 | 5,000 |
| Header | Scalar elements | 120 / 120 / 141 | 9.502 | 5,032 |
| Table | Byte string | 6,787 / 6,755 / 7,437 | 7.729 | 13,032 |
| Table | Scalar elements | 12,377 / 12,377 / 18,821 | 16.356 | 37,376 |

The table's literal lowers to constant data and a bounded word-copy loop. Its scalar initializer emits a store for each element, which more than doubles build time and produces a much larger executable for this fixture. Header compile medians are close on this run. The table check isolates initializer size and lowering costs. Native run time, inference compute, and model success were outside the measurement. Token counts cover the complete sources produced by `sources(data)`. [Tokenizer setup](../construction/README.md#reproduction).

The timing uses 21 shuffled pairs per fixture after one warm pair. Each build starts a new release Segel compiler process, includes system linking and reuses filesystem caches. The host ran Linux 7.2.11 on CPU 0 of an Intel Core Ultra 5 125H in `powersave` mode, with Rust 1.99.0 and GCC 16.2.1. The raw compiler counters from Linux `wait4` include the launcher's high-water floor and do not establish compiler process-tree memory consumption. [Raw samples at `02d16d5f`](results-02d16d5f.json); the earlier run is retained as [`results.json`](results.json).

```sh
cargo build --release --locked -p segel
python3 benchmarks/bytes/run.py --segel target/release/segel --output /tmp/segel-byte-initializers.json
```

## Explicit conversion spellings

On the same three tokenizers, the signed word decoder in the byte-buffer example uses 35 / 35 / 38 tokens, compared with 67 / 67 / 77 for a checked arithmetic implementation of the same signed interpretation. Truncating a shifted `u32` to `u16` uses 25 / 25 / 28 tokens, compared with 26 / 26 / 29 for masking and then using a checked cast. These are counts of complete functions ending with a newline. [Signed word decoder](../../examples/byte-buffer.sg), [tokenizer setup](../construction/README.md#reproduction).

```segel
fn signed_sample(bytes: &[u8]) -> i16 {
    let word = core::load_le::<u16>(bytes, 0) as i32;
    if (word >= 0x8000) return (word - 0x10000) as i16;
    return word as i16;
}
```

```segel
fn payload(word: u32) -> u16 = core::trunc_cast::<u16>(word >> 8);
```

```segel
fn payload(word: u32) -> u16 = ((word >> 8) & 0xffff) as u16;
```
