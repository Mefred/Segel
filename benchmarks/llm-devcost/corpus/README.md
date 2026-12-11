# Verified corpus seed

`train.jsonl` has six trusted example programs, three diagnostic and
correction pairs, and one typed construction transaction trace.
`evaluation.jsonl` has two separate programs, including a multi-module
packet project, and a separate array-length repair. Each source record
names its input files and expected entry return. The graph record includes
its requests, typed hole context, rejected fill, repaired revision,
reference probe, IR tests, and closed snapshot. This is a seed corpus
for validation and prompt research. Its evaluation files originate in
the repository and their exposure in model pretraining is unknown.

The exporter checks each valid source program, obtains its expected
return from the independent evaluator, and checks both interpreter
modes and established Cranelift, shared Cranelift, and LLVM. The diagnostic records
assert a stable rule code before validating their correction. The graph
trace also requires the reference probe and all three graph builds to
agree. The manifest pins the compiler binary and each partition's digest.
Model benchmark cases and generated responses stay in their experiment
reports.

```sh
cargo build --release --locked -p segel --features llvm
python3 benchmarks/llm-devcost/corpus.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse HEAD)" --out /tmp/segel-corpus
```

The local Qwen and DeepSeek models were available as quantized Ollama
inference weights. The host exposes an Intel integrated GPU, and the
environment has no PyTorch, Transformers, or PEFT installation. This
experiment uses retrieval and prompt changes. Adapter training requires
a training-capable checkpoint and a separate resource and evaluation
budget. The 13 records support a proof of the validation pipeline.
