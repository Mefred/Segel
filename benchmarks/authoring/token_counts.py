"""Measure paired Segel source files with three pinned vocabularies."""

import argparse
import hashlib
from pathlib import Path

import tiktoken
from tokenizers import Tokenizer


ROOT = Path(__file__).parent


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("qwen_tokenizer", type=Path)
    args = parser.parse_args()
    digest = hashlib.sha256(args.qwen_tokenizer.read_bytes()).hexdigest()
    if digest != "aeb13307a71acd8fe81861d94ad54ab689df773318809eed3cbe794b4492dae4":
        parser.error("unexpected Qwen vocabulary digest")
    qwen = Tokenizer.from_file(str(args.qwen_tokenizer))
    openai = [tiktoken.get_encoding(name) for name in ("o200k_base", "cl100k_base")]
    print("source,bytes,o200k_base,cl100k_base,qwen3_4b")
    sources = {path.name: path for path in ROOT.glob("*.sg")}
    sources["propagation-context.sg"] = ROOT.parent.parent / "examples/frame.sg"
    for name, source in sorted(sources.items()):
        data = source.read_bytes()
        text = data.decode("utf-8")
        counts = [len(codec.encode_ordinary(text)) for codec in openai]
        counts.append(len(qwen.encode(text, add_special_tokens=False).ids))
        print(name, len(data), *counts, sep=",")


if __name__ == "__main__":
    main()
