# Tree-sitter grammar for Segel

The grammar recognizes Segel source for editors. Queries provide
highlighting, scopes, outlines, text objects, indentation, brackets,
and runnable entry points. Tree-sitter can recover from incomplete code
while you edit. The [compiler](https://github.com/Mefred/Segel) validates types, ownership,
effects, and exhaustive matches.

## Files

| Path | Purpose |
| --- | --- |
| [`grammar.js`](grammar.js) | Grammar rules |
| [`tree-sitter.json`](tree-sitter.json) | Language and parser metadata |
| [`src/`](src/) | Generated C parser and syntax node definitions |
| [`queries/`](queries/) | Shared editor queries |
| [`test/`](test/) | Parser corpus, compiler examples, and query checks |

## Generate and test

In a full Segel checkout, run these commands from `tree-sitter-segel/`.
Editor CI uses Node.js 22.

```sh
npm ci
npm run generate
npm test
```

Tests parse valid and invalid fixtures, examples, and selected benchmarks.
They also check queries and their Zed copies. The generated parser is checked
in, and CI verifies that regeneration produces the same source.

## Use from an editor

The [Zed extension](https://github.com/Mefred/Segel/tree/main/editors/zed) pins the grammar from the
[`segel-grammar` distribution branch](https://github.com/Mefred/Segel/tree/segel-grammar).
The distribution branch places the grammar at its root. Edit the canonical
grammar and queries in this directory.
