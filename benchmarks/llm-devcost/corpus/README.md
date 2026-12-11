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

## GLM systems training extension

`train-glm-systems.jsonl` adds three independently specified examples
on scoped allocation, disjoint mutable views, and contextual enum
construction and matching. These tasks are separate from the original
evaluation partition and the hosted scalar and VM comparisons.
GLM-5.3-Flash generated all three through OpenCode. The disjoint-view
example needed a checked conversion from `i32` to `u8`, and the enum
example needed one syntax repair. The accepted records retain both
rejected candidates and their actual diagnostics.

The cases use an independent Python oracle with 28, 28 and 29 unique
inputs, respectively. Every accepted example passed the Segel reference
evaluator and established Cranelift, shared Cranelift, and LLVM in
network-isolated subprocesses. The recorded native runtime checks include
the scoped allocation's return path. This small extension adds verified
material for retrieval and adaptation experiments.

```sh
python3 benchmarks/llm-devcost/generate_corpus.py \
  --opencode "$(command -v opencode)" --segel target/release/segel \
  --out /tmp/segel-corpus-run.json --dataset /tmp/segel-train-glm.jsonl
```

[Prompts, failed candidates, and oracle checks](../results/glm-53-flash-corpus.json).

## Systems diagnostic and repair extension

`train-systems-repairs.jsonl` adds eight trusted diagnostic and
correction pairs. They cover integer narrowing, immutable storage,
overlapping exclusive loans, moved values, result construction,
total function contracts, released buffers, and endian word types.
The exporter verifies the rejected compiler rule and checks the repaired
program's independently specified result against the evaluator, both
interpreter modes, and three native routes. This brings the two
training extensions and training seed to 21 records. The three
evaluation records and hosted holdouts stay separate.

```sh
cargo build --release --locked -p segel --features llvm
python3 benchmarks/llm-devcost/corpus.py --segel target/release/segel \
  --compiler-revision "$(git rev-parse --short HEAD)" --systems-repairs \
  --out /tmp/segel-repair-corpus
```

[Verification manifest](systems-repair-verification.json)
