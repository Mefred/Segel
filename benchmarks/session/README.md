# Snapshot session pilot

The release CLI checked a generated 33,811-byte module with 1,001 functions. The same process and module revision served repeated hot checks. An edit alternated one two-byte integer literal and kept the whole-module validator on the critical path. A fresh check opened the equivalent file for each trial. Fifty blocks interleaved all modes on one CPU.

| Operation | Wall median |
| --- | ---: |
| Fresh process check | 2.93 ms |
| Checked edit in session | 1.45 ms |
| Cached check in session | 0.054 ms |
| Initial open | 3.18 ms |

The table is one representative run recorded at compiler SHA-256 `60bf7d3a…7331e3ed` ([raw samples](results.json)). Three separate runs on the same machine produced: fresh check 2.88–2.93 ms, checked edit 1.45–1.48 ms, cached check 0.053–0.054 ms, and initial open 2.26–3.65 ms. The process ran on Linux CPU 0 under the `powersave` governor at about 2.6 GHz for these samples. Absolute latency therefore depends on power management and is not directly comparable with measurements taken under another governor or compiler revision.

The hot path reads a cached check and includes the Python client and pipe. Edits still recheck the whole module; they do not establish declaration-granular reuse, project build latency, LLM success or compilation throughput. The earlier pilot of this benchmark used a smaller checker and reported lower medians. The present numbers supersede it for the current compiler.

```sh
cargo build --release --locked -p segel
python3 benchmarks/session/run.py target/release/segel
```
