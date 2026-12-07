# Semantic construction format 1

This experimental authoring profile shares the checked core and observable semantics of v0. It defines a separate input to the compiler. [Core specification](language-specification.md), [architecture decision](decisions/012-semantic-construction.md).

## State and judgments

A snapshot contains `format: 1` and a sequence of functions. Each function contains an `interface` and a `body`. The interface holds an immutable `id`, named `parameters`, a `result` type, and optional `requires` and `ensures` expressions. Identifiers are case-sensitive Segel identifiers of up to 64 bytes. Function IDs identify declarations through edits and save/load. A hole ID is scoped to its function and unique within that function. Local names follow the core lexical scope rules. Source namespaces, renames, signature edits and rebases are future work.

Types are the primitive scalar types of the core. The profile passes and returns Copy values and has no instructions for dynamic allocation or external effects. Calls can recurse, exhaust the stack or trap. Constructs may specify total scalar contract expressions over parameters and the postcondition's `result` binding, with ordinary executable trap behavior. Contracts may contain no holes. The profile does not expose arrays, ownership transfer, regions or concurrency.

Conceptually, a well-formed workspace supplies an interface environment I and a body judgment I, Γ ⊢ body : T ▷ O. Γ is the visible lexical context and O is the set of unresolved obligations. A hole at expression type T contributes an obligation with its ID and Γ and gives the surroundings the type T. It supplies no value, refinement, purity beyond the profile, totality proof, or optimization fact. The partial compiler uses only the type of the hole and discards its tentative lowerings. A branch checks both children against the function result even when its condition or either branch is incomplete. Every control path in this profile ends in a return, trap or divergent call. An obligation anywhere, including unreachable declarations, prevents executable admission. Ordinary application tests are a separate requirement from executable admission.

A transaction contains an ordered list of edits. Declaration introduces an implicit return expression hole called `body` of the function result type. Body replacement can introduce explicit holes. Fill replaces exactly one named hole and preserves its type ascription. A request can declare several functions and give their bodies mutually recursive references within the same transaction. The checker uses the final staged interfaces and bodies. All staged bodies are checked with the shared checker. Existing callers depend only on immutable interfaces, and retain their authoring validity when another body changes. The reverse call index reports transitively affected entities for downstream work. Failed operations leave the revision, functions and dependency index unchanged.

## Encoding and lowering

Each body and expression is a JSON object with an `op` discriminator. Fields in parentheses use the following names.

| Form | Fields and semantics |
| --- | --- |
| Body `return` | `value` |
| Body `if` | `condition`, `yes`, `no`. The condition is bool and only the selected branch runs. |
| Body `let` | `binding` with `name` and `ty`, `value`, `next`. Evaluate and bind the value before the continuation. |
| `hole`, `value` | `id` and `ty` for a hole, `name` for a value lookup. |
| `unit`, `bool`, `int` | Unit has no field. Bool and integer magnitudes have a `value` field. Integers use the core's contextual rules and an unsigned u64 magnitude. |
| `typed`, `cast` | `ty` and expression `value`. Ascription checks the expression under the given type. Cast is the core's checked integer conversion. |
| `unary`, `binary` | Core `operator` serialized in snake_case, with `value` for unary or `left`, `right` for binary. |
| `call` | `function` ID and `arguments` array. |
| `extract_bits` | `value` of type u32, immediate `offset` and `width`. Accept only 0 < width and offset + width ≤ 32. Evaluate value once. Return the result of unsigned right shift by offset and mask by 2^width − 1 as u32. The expansion introduces no out-of-range shift or allocation. |

Canonical export sorts declarations by ID. Persist it as compact UTF-8 JSON for reproducible dumps and review diffs. Object key order and insignificant whitespace do not change semantics. Load validates the entire snapshot, including repeated IDs and cross-references. Finer-grained persistence and semantic merging require a later storage design. The benchmark's prefix codec is one measured authoring projection. Its output becomes compiler input only after schema validation. The textual compiler is a separate supported entry point for the same core.

Compilation lowers a closed graph through the ordinary checked frontend module and the existing reference or native adapter. Entry is the function `main` with no parameters and result i32. Diagnostic and trap spans from this lane use per-function ordinal sites, in deterministic adapter traversal order for the specific revision. They are independent of the JSON character offsets and have no stable meaning across body replacements. Sites need a revision-aware mapping to authoring nodes before rich tooling can rely on them.

## Local protocol

`segel construct` reads and writes one JSON object per line. Requests carry `protocol: 1`, `revision`, and `op`. Each process starts empty at revision 0. Replies carry `protocol: 1`, current `revision`, and either `status: "ok"` with a `result` or `status: "error"` with an `error` object. Requests for another revision fail with `stale_revision`. Requests contain no host paths, programs to execute, linker controls or shell commands.

| Operation | Request fields and response |
| --- | --- |
| `apply` | `edits` array, each `declare` with `interface`, `replace_body` with `function` and `body`, or `fill` with `function`, `hole`, and expression `value`. Publish at the next revision on success. An empty array is read-only. |
| `open` | `snapshot` object. Replace the workspace at the next revision after validation. |
| `inspect` | `function` ID. Return the entity with its interface and body. |
| `context` | `function`, `hole`, and optional `after` cursor. Return the obligation, lexical bindings, contract and resource profile, dependencies, applicable intent operation names, and up to 32 signatures compatible by result type. Calls may still require arguments, a contract check, or resolving another hole. |
| `relationships` | `function` ID. Return direct dependencies and transitive consumers excluding the requested entity. |
| `validate` | Return current function and hole counts and whether the closed snapshot has an entry. |
| `snapshot` | Return the canonical snapshot. To compile, write the result object to a file and run `segel build-graph snapshot.json -o program`. |

Requests and externally loaded graph files have a 32 MiB limit. Current limits are 256 edits, 8,192 functions, 32 parameters per function, 32 nested construction levels, 8,192 adapter sites per function and 100,000 sites per workspace. Frames exceeding a limit, invalid requests, rejected edits and failed builds yield no new executable. The native builder stages a successful artifact and only then replaces the destination.
