# Segel for Zed

The local extension recognizes `.sg` files and provides syntax highlighting,
indentation, bracket matching, outlines, text objects, and snippets.
A runnable task at `pub fn main` evaluates the current file with
`segel eval`. It requires the Segel CLI on Zed's `PATH`.

## Install locally

1. Build or install the CLI using the [Segel quick start](../../README.md#quick-start).
2. In Zed's Extensions view, select **Install Dev Extension** and choose
   this `editors/zed` directory.
3. Open [the frame example](../../examples/frame.sg) to try highlighting,
   navigation, and the evaluation task.

Zed fetches the grammar pinned in [`extension.toml`](extension.toml).
[Zed development extension docs](https://zed.dev/docs/extensions/developing-extensions)

## Maintain the extension

Keep grammar and query changes in the [canonical grammar](../../tree-sitter-segel/README.md).
Regenerate the parser, update any corresponding query copies under
[`languages/segel/`](languages/segel/), and run the grammar tests.

For a grammar update, a maintainer stages the canonical grammar files
and runs the distribution script from the repository root.

```sh
scripts/publish-grammar "$(git write-tree)"
```

The script can push to `segel-grammar`. Set `grammars.segel.rev` in
`extension.toml` to the returned commit. Editor CI checks that the pin is on that
branch and matches the canonical grammar tree.
