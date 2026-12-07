# Snapshot session pilot

The release CLI checked a generated 33,811-byte module with 1,001 functions. The same process and module revision served repeated hot checks. An edit alternated one two-byte integer literal and kept the whole-module validator on the critical path. A fresh check opened the equivalent file for each trial. Fifty blocks interleaved all modes on one CPU. The initial open took 1.289 ms.

| Operation | Wall median |
| --- | ---: |
| Fresh process check | 1.515 ms |
| Checked edit in session | 0.742 ms |
| Cached check in session | 0.027 ms |

The hot path reads a cached check and includes the Python client and pipe. Edits still recheck the whole module. The measurement does not establish declaration-granular reuse, project build latency, LLM success or compilation throughput. [Raw samples](results.json).

```sh
cargo build --release --locked -p segel
python3 benchmarks/session/run.py target/release/segel
```
