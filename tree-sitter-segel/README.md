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

The grammar deliberately does **not** accept features the compiler does not
implement yet (imports, records/structs, `use`, `struct`, effects clauses,
etc.), so it stays in sync with the actual syntax without requiring parser
changes to accommodate Tree-sitter.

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
npm install
npx tree-sitter generate
```

This writes a C parser into `src/` plus `grammar.json` and
`node-types.json`.

## Validating against the corpus

Run from the `tree-sitter-segel` directory:

```sh
npm test
```

This parses every fixture in `test/corpus/` and asserts that valid files
produce no `ERROR` nodes while invalid fixtures are rejected. It also
cross-checks every `.sg` file in the Segel repository's `examples/` and
`benchmarks/` directories.

## Publishing

The grammar lives in the Segel monorepo so it stays authoritative. If
separate publication to npm is ever required, the `package.json` is already
configured for `tree-sitter-segel`; publish from this directory without
splitting the repository.

## License

MIT OR Apache-2.0
