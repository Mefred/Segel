# OpenCode project development

The Segel MCP server holds a checked project revision and an IR interpreter
in one local compiler process. OpenCode can inspect named functions, apply
an atomic edit across modules, run visible cases, and compile the current
accepted revision. The server runs over stdio and opens an ordinary
`.sgproject` manifest.

Build the compiler with `cargo build --release --locked -p segel`. Configure
an OpenCode V2 local MCP server with absolute paths. For example, save this
configuration in the OpenCode configuration for the development workspace.

```json
{
  "mcp": {
    "servers": {
      "segel": {
        "type": "local",
        "protocol": "legacy",
        "codemode": false,
        "command": [
          "/usr/bin/python3",
          "/path/to/Segel/benchmarks/construction/mcp.py",
          "--segel", "/path/to/Segel/target/release/segel",
          "--project", "/path/to/project.sgproject",
          "--cases", "/path/to/visible-cases.json",
          "--output", "/path/to/artifacts/program"
        ]
      }
    }
  }
}
```

The optional `--output` enables the build tool. Choose a dedicated existing
output directory. Only the launcher can configure the artifact path.
The build tool uses a source snapshot of the accepted revision, checks it
again in a temporary build directory, and atomically publishes the
executable. Edits live in memory for the lifetime of the MCP process.
Persisting source edits remains open work. The lower-level project
session also supports experimental LLVM object reuse. Start
`segel session project.sgproject --native-output path/to/program` with
an LLVM-enabled compiler and send
`{"protocol":1,"op":"build_native","version":1,"llvm_island":"app::decode"}`.
Omit `llvm_island` to compile all functions with LLVM when enabled.
A default compiler build uses Cranelift and reports zero LLVM hits. The reply reports
`llvm_object_hits`. The MCP build uses ordinary Cranelift compilation.

Use a JSON file with up to 32 named suites and 16 visible cases per suite.
Each suite invokes one IR function by qualified name. An optional
`limits` object sets `fuel`, `max_depth` (interpreter call frames), or
`memory_bytes` for each invocation, within the interpreter defaults.
Discovery reports configured overrides so an agent can see the validation
budget before editing.

```json
{
  "decode": {
    "function": "app::decode",
    "limits": { "max_depth": 8 },
    "cases": [
      {
        "args": [1, 2],
        "expect": { "status": "return", "value": { "type": "i32", "value": 13 } }
      }
    ]
  }
}
```

- `context` accepts qualified functions, constants and nominal types in
  the module's scope, including imports. Request
  `["owned_bytes::append", "app::Buffer"]` with `bodies: false` in
  `stdlib/normalize-text.sgproject` to see the signature and the buffer
  declaration. The optional `types` array includes the requested name,
  a reconstructed declaration, `copyable` and `needs_drop`. Member types
  use source spelling. Nested declarations require a separate lookup in
  their defining scope. Function and constant lookups take precedence.
  An
  empty list returns up to 32 names and the available suites. Add an
  optional qualified `prefix` to narrow discovery. Responses
  identify the current revision and include the selected headers and bodies.
  Set `bodies: false` with a list of names to retrieve checked signatures and
  contracts. Set `callees: true` to include up to 32 direct callee names and
  signatures per function. Body edits update this information in the same revision.
  Application projects also report enabled grants and their checked host
  operation signatures during discovery or targeted context retrieval.
  Projects with a manifest `heap_budget` report `heap.live_byte_limit`
  and `heap.allocation_byte_limit` in both responses. These program limits
  apply across native and interpreter runs. `suite_limits` describes the
  interpreter budget for an individual validation invocation.
  Request a qualified constant such as `layout::FRAME_BYTES` in
  `names` to retrieve its checked value in `constants`.
- `edit` takes that revision and a list of changes. Use
  `{"function":"app::decode","body":"{ return low + high; }"}` for a body.
  A transaction of named edits accepts blocks, expression bodies, and
  declarations that repeat the header from `context`. Whitespace and
  comments in a submitted declaration can differ. When combining named
  edits with byte patches, supply the body fragment for each named edit.
  In an all-named transaction, `form: "expression"` accepts a single
  expression and `form: "statements"` accepts statements without outer braces.
  To change a declaration header, pass the module, UTF-8 byte `start` and `end` offsets,
  `expected` text and `replacement`. Transactions can span modules.
  Failed compiler checks leave the accepted revision intact. Pass an optional
  `suite` to test the checked edit in the same tool call. A test failure
  keeps the checked revision available for inspection and repair.
- `test` takes a revision and suite name. On failure it returns the failed
  case, input, expected value, and actual interpreter outcome. Set
  `return_limit` in a visible suite to include up to 16 integer or boolean
  returns from the same invocation. Returns appear in completion order,
  with a truncation flag when the bound is reached.
- `build` takes a revision and reports the published artifact size and
  local build time. Run an independent executable oracle from the harness.

A project starts at revision 1. After each edit, use the returned revision.
Imported functions are called by their imported name in source.
[OpenCode MCP reference](https://opencode.ai/docs/mcp-servers/).

Run the binary decoder control with the same compiler and configured
OpenCode binary used for experiments. It exercises project discovery,
rollback, an atomic two-module edit, IR testing, native compilation and
an independent binary-stream oracle.

```sh
python3 benchmarks/llm-devcost/mcp_project.py --controls-only \
  --segel target/release/segel --opencode "$(command -v opencode)" \
  --out /tmp/segel-project-control.json
```

The hosted experiment grants only the four decoder tools. The benchmark
mounts visible source and cases into the OpenCode workspace and keeps
the native holdout outside it. Run with the authorized free GLM provider
configured as described in the benchmark documentation.
[Hosted setup and results](../benchmarks/llm-devcost/opencode.md).
