# tree-sitter-segel

Tree-sitter grammar for the [Segel](https://github.com/Mefred/Segel)
programming language.

This grammar tracks the syntax accepted by the current `segel-frontend`
parser (`crates/segel-frontend/src/{lex,parse}.rs`) within the Segel
repository. It supports the entire currently implemented scalar surface,
including:

- Contextual enum constructors (`.Ok`, `.Err(.BadTag)`, dotted variants)
- Expression-bodied functions (`fn f() -> T = expr;`)
- Grouped declarations (`let a = A, b: T = B;`)
- Contracts (`requires`, `ensures`)
- Borrowing (`&`, `&mut`, `&*`) and dereferencing (`*`)
- Fixed arrays, slices, inferred array lengths (`[T; _]`) and repeat
  initializers (`[value; N]`)
- Pattern matching and exhaustive enum arms
- Postfix typed error propagation (`?`)
- Collection iteration (`for (i in lo..hi)`, `for (value in view)`,
  `for (&mut item in view)`)
- Unbraced single-transfer guards (`if (test) return value;`)
- Checked casts (`as`) and compound assignment (`+=`, etc.)

The editor parser recovers from incomplete code. The compiler is the authority for types, ownership, exhaustiveness, and accepted programs. The grammar corpus checks the syntax of examples and selected intentionally invalid inputs.

## Project layout

```
tree-sitter-segel/
  grammar.js          Grammar source
  tree-sitter.json    Tree-sitter project metadata
  package.json        npm package metadata
  queries/
    highlights.scm    Syntax highlighting
    locals.scm        Scoped symbol references
    tags.scm          Function/type outlines
    injections.scm    Language injections (none)
  src/                Generated parser (created by `tree-sitter generate`)
  test/corpus/        Valid and invalid Segel source fixtures
```

## Generating the parser

Requires [Node.js](https://nodejs.org/) and the Tree-sitter CLI:

```sh
npm ci
npm run generate
```

This writes a C parser into `src/` plus `grammar.json` and
`node-types.json`.

## Validating against the corpus

Run from the `tree-sitter-segel` directory:

```sh
npm test
```

The tests parse the fixtures, examples, and the executable scalar and authoring
benchmarks. They also compile the Tree-sitter queries and check that the shared
Zed queries match the canonical files.

## Distribution

Segel maintains a root-layout grammar snapshot on the `segel-grammar` branch.
Zed pins a specific Git commit from that branch. The canonical grammar and its
generated C parser live in the `tree-sitter-segel/` directory on `main`.
