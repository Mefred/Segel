# Segel Zed extension

Editor support for the [Segel](https://github.com/Mefred/Segel) programming
language. This extension lives in the Segel monorepo under `editors/zed/` and
reuses the Tree-sitter grammar from `tree-sitter-segel/`, which remains the
authoritative source.

## Features

- `.sg` file recognition
- Theme-compatible syntax highlighting (`highlights.scm`)
- Automatic indentation (`indents.scm`)
- Bracket matching / rainbow brackets (`brackets.scm`)
- Code folding (from braces and blocks)
- Function and enum outlines (`outline.scm`)
- Text objects (`textobjects.scm`)
- Runnable-code detection for `pub fn main` (`runnables.scm`)
- Language-specific snippets (`snippets.json`)

## Repository layout

```
editors/zed/
  extension.toml        Extension manifest (grammar + language server entry)
  languages/
    segel/
      config.toml       Language metadata (.sg suffix, comments, brackets)
      highlights.scm    Tree-sitter syntax highlights
      brackets.scm      Bracket pairs
      indents.scm       Auto-indentation rules
      outline.scm       Symbol outline
      textobjects.scm   Vim-mode text objects
      runnables.scm     Runnable code detection
      snippets.json     Editor snippets
```

The grammar itself lives in `tree-sitter-segel/` (sibling of `editors/zed/`) and
is referenced from `extension.toml`. That keeps one authoritative copy of the
grammar while still letting Zed consume it.

## Local installation

### Option 1: load from the monorepo (recommended for contributors)

Clone the Segel repository, then tell Zed to load this extension from the local
working tree. Zed scans its extensions directory; the simplest way is to symlink
or copy this extension into Zed's extensions folder:

```sh
# Linux/macOS example
EXT_DIR="$HOME/.local/share/zed/extensions"
mkdir -p "$EXT_DIR"
ln -sfn /home/fred/Segel/editors/zed "$EXT_DIR/segel"
```

Then restart Zed. Open any `.sg` file and confirm the status bar shows
`Segel`. Syntax highlighting, indentation, and snippets should activate
automatically.

> The grammar reference in `extension.toml` uses a relative
> `repository = "file://../tree-sitter-segel"` so it resolves within the
> monorepo. If Zed cannot resolve a relative `file://` URL in your build,
> replace it with an absolute path, e.g.
> `repository = "file:///home/fred/Segel/tree-sitter-segel"`, or install the
> grammar from npm (`tree-sitter-segel`) and reference it by name.

### Option 2: install the grammar separately

If the grammar is published to npm as `tree-sitter-segel`, update
`extension.toml`:

```toml
[grammars.segel]
repository = "https://github.com/Mefred/tree-sitter-segel"
rev = "<commit>"
```

and remove the `file://` reference. The monorepo remains authoritative; the
published package is built from `tree-sitter-segel/` via the release workflow.

## Rebuilding the grammar

The Tree-sitter grammar is compiled by Zed from `grammar.js`. If you modify
`tree-sitter-segel/grammar.js`, regenerate the parser so the checked-in C
parser stays in sync:

```sh
cd /home/fred/Segel/tree-sitter-segel
npm install   # tree-sitter-cli
npx tree-sitter generate
```

Commit `src/`, `grammar.json` and `node-types.json` together with `grammar.js`.

Then reload the extension in Zed (reload window or restart).

## Publishing

Do not publish the extension or create additional repositories without
authorization. The repository is kept as a monorepo. If publication is later
authorized, the release workflow at
`.github/workflows/release-segel.yml` can build and publish:

- `tree-sitter-segel` to npm (from `tree-sitter-segel/`)
- this extension to the Zed extensions registry (from `editors/zed/`)

## Uninstalling

Remove the extension from Zed's extensions directory and restart Zed:

```sh
rm -rf "$HOME/.local/share/zed/extensions/segel"
```

## Verifying

Open `examples/histogram.sg` or `examples/frame.sg` in Zed and confirm:

1. The language selector reports "Segel".
2. Keywords, types, variants (` .Ok`, `.Err`), operators and comments are
   highlighted.
3. Typing `fn` then `Tab` inserts a function snippet.
4. Pressing Enter inside a block indents the new line.
5. The outline panel lists functions and enums.
