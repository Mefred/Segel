# Segel for Zed

The extension recognizes `.sg` files and provides highlighting, indentation, brackets, outlines, and text objects. At a `pub fn main`, the inline task evaluates the current file with the `segel` CLI on `PATH`. Snippets cover common syntax. Language server integration is planned.

## Install a development copy

Open Zed's Extensions page, select **Install Dev Extension**, and point it at `editors/zed` in this repository. Open `examples/frame.sg` to see enum variants, branches, and propagation. Zed fetches the grammar revision pinned in `extension.toml`. [Zed development extensions](https://zed.dev/docs/extensions/developing-extensions).

## Maintain the grammar

The canonical grammar and shared queries live in `tree-sitter-segel/`. Edit them there, regenerate the parser with `npm run generate`, and copy any changed Zed queries into `editors/zed/languages/segel/`. The grammar test checks query compilation, capture behavior, and equality of the copies.

Zed expects the grammar at the repository root of its Git revision. From the repository root, stage the grammar files and run:

```sh
scripts/publish-grammar "$(git write-tree)"
```

Set `grammars.segel.rev` in `extension.toml` to the printed commit, then commit the grammar source, generated parser, queries and pin together. The script advances `segel-grammar` with a normal Git push and can reuse the current distribution revision when its content matches. CI verifies that the pinned revision is on the distribution branch and that its tree matches the canonical grammar.
