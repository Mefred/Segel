"""Measure authored source snapshots, using official tokenizer vocabularies."""

import argparse
import csv
import hashlib
import json
from pathlib import Path
import re
import sys

import tiktoken
from tokenizers import Tokenizer


QWEN_SHA256 = "aeb13307a71acd8fe81861d94ad54ab689df773318809eed3cbe794b4492dae4"

# Precisely the keyword and delimiter spellings under test. This corpus has
# neither strings nor comments, so the replacement works on whole word tokens.
ABBREVIATIONS = {"fn": "f", "let": "l", "var": "v", "return": "r", "while": "w",
                 "if": "q", "match": "m", "struct": "s", "enum": "e",
                 "requires": "rq", "effects": "fx", "mut": "mu"}


def canonical(lines):
    return "\n".join(lines) + "\n"


def offside(lines):
    rendered = []
    for line in lines:
        if line.strip() == "}":
            continue
        if line.endswith(" {"):
            line = line[:-2] + ":"
        rendered.append(line.removesuffix(";"))
    return canonical(rendered)


def abbreviated(lines):
    pattern = r"\b(?:" + "|".join(ABBREVIATIONS) + r")\b"
    rendered = [re.sub(pattern, lambda match: ABBREVIATIONS[match[0]], line)
                for line in lines]
    return canonical(rendered)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("qwen_tokenizer", type=Path)
    args = parser.parse_args()
    if hashlib.sha256(args.qwen_tokenizer.read_bytes()).hexdigest() != QWEN_SHA256:
        parser.error("Qwen tokenizer does not match the pinned vocabulary")

    qwen = Tokenizer.from_file(str(args.qwen_tokenizer))
    encodings = [tiktoken.get_encoding(name) for name in ("o200k_base", "cl100k_base")]
    corpus = json.loads(Path(__file__).with_name("token_corpus.json").read_text())
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(["program", "variant", "utf8_bytes", "o200k_base",
                     "cl100k_base", "qwen3_4b"])
    for program, lines in corpus.items():
        for render in (canonical, offside, abbreviated):
            source = render(lines)
            counts = [len(enc.encode_ordinary(source)) for enc in encodings]
            counts.append(len(qwen.encode(source, add_special_tokens=False).ids))
            writer.writerow([program, render.__name__, len(source.encode()), *counts])


if __name__ == "__main__":
    main()
