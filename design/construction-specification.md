# Semantic construction format 1

This experimental authoring profile shares the checked core and observable semantics of v0. It defines a separate input to the compiler. [Core specification](language-specification.md), [architecture decision](decisions/012-semantic-construction.md).

## State and judgments

A snapshot contains `format: 1` and a sequence of functions. Each function contains an `interface` and a `body`. The interface holds an immutable `id`, named `parameters`, a `result` type, and optional `requires` and `ensures` expressions. Identifiers are case-sensitive Segel identifiers of up to 64 bytes. Function IDs identify declarations through edits and save/load. A hole ID is scoped to its function and unique within that function. Local names follow the core lexical scope rules. Source namespaces, renames, signature edits and rebases are future work.

Types are the primitive scalar types of the core plus declared copyable structs. The profile passes and returns Copy values and has no instructions for dynamic allocation or external effects. Calls can recurse, exhaust the stack or trap. Constructs may specify total scalar contract expressions over parameters and the postcondition's `result` binding, with ordinary executable trap behavior. Contracts may contain no holes. The construction profile currently covers scalar and struct bodies. Graph bodies also support fixed byte buffers. General arrays and slice parameters remain available through source.

Conceptually, a well-formed workspace supplies an interface environment I and a body judgment I, Γ ⊢ body : T ▷ O. Γ is the visible lexical context and O is the set of unresolved obligations. A hole at expression type T contributes an obligation with its ID and Γ and gives the surroundings the type T. It supplies no value, refinement, purity beyond the profile, totality proof, or optimization fact. The partial compiler uses only the type of the hole and discards its tentative lowerings. A branch checks both children against the function result even when its condition or either branch is incomplete. Every control path in this profile ends in a return, trap or divergent call. An obligation anywhere, including unreachable declarations, prevents executable admission. Ordinary application tests are a separate requirement from executable admission.

A transaction contains an ordered list of edits. Declaration introduces an implicit return expression hole called `body` of the function result type. Body replacement can introduce explicit holes. Fill replaces exactly one named hole and preserves its type ascription. Fill-source parses exactly one scalar Segel expression, converts it to graph nodes, and applies the same judgment. Source fragments may contain scalar literals, value references, ordinary calls, casts and unary and binary operations. A fragment parse diagnostic uses the fragment byte range. A request can declare several functions and give their bodies mutually recursive references within the same transaction. The checker uses the final staged interfaces and bodies. All staged bodies are checked with the shared checker. Existing callers depend only on immutable interfaces, and retain their authoring validity when another body changes. The reverse call index reports transitively affected entities for downstream work. Failed operations leave the revision, functions and dependency index unchanged.

## Encoding and lowering

Each body and expression is a JSON object with an `op` discriminator. Fields in parentheses use the following names.

| Form | Fields and semantics |
| --- | --- |
| Body `return` | `value` |
| Body `if` | `condition`, `yes`, `no`. The condition is bool and only the selected branch runs. |
| Body `let` | `binding` with `name` and `ty`, `value`, `next`. Evaluate and bind the value before the continuation. |
| `hole`, `value` | `id` and `ty` for a hole, `name` for a value lookup. |
| `float` | The `value` string contains one decimal float token, including any suffix. Use unary negation for a negative sign. |
| `unit`, `bool`, `int` | Unit has no field. Bool and integer magnitudes have a `value` field. Integers use the core's contextual rules and an unsigned u64 magnitude. |
| `typed`, `cast` | `ty` and expression `value`. Ascription checks the expression under the given type. Cast is the core's checked integer conversion. |
| `unary`, `binary` | Core `operator` serialized in snake_case, with `value` for unary or `left`, `right` for binary. |
| `call` | `function` ID and `arguments` array. |
| `extract_bits` | `value` of type u32, immediate `offset` and `width`. Accept only 0 < width and offset + width ≤ 32. Evaluate value once. Return the result of unsigned right shift by offset and mask by 2^width − 1 as u32. The expansion introduces no out-of-range shift or allocation. |

A body may also have `op: "fold_range"` with `accumulator` and `index` bindings, `initial` and `end` expressions, a nonempty array of `updates`, and `next`. Initialize the accumulator and then evaluate the end once, with the accumulator in scope. Iterate over the half-open range from zero to the saved end with the declared integer index type. A nonpositive signed end yields zero iterations. On each iteration evaluate each update in order and assign its result to the accumulator before evaluating the next update. The index is immutable, has a name distinct from the accumulator, and is visible only to the update expressions. The continuation sees the final accumulator. Lowering uses the same bounded range and latch rules as .sg. The profile makes no associativity or parallelism claim.

Canonical export sorts declarations by ID. Persist it as compact UTF-8 JSON for reproducible dumps and review diffs. Object key order and insignificant whitespace do not change semantics. Load validates the entire snapshot, including repeated IDs and cross-references. Finer-grained persistence and semantic merging require a later storage design. The benchmark's prefix codec is one measured authoring projection. Its output becomes compiler input only after schema validation. The textual compiler is a separate supported entry point for the same core.

Compilation lowers a closed graph through the ordinary checked frontend module and the existing reference or native adapter. Entry is the function `main` with no parameters and result i32. Diagnostic and trap spans from this lane use per-function ordinal sites, in deterministic adapter traversal order for the specific revision. They are independent of the JSON character offsets and have no stable meaning across body replacements. Sites need a revision-aware mapping to authoring nodes before rich tooling can rely on them.

## Local protocol

`segel construct` reads and writes one JSON object per line. Requests carry `protocol: 1`, `revision`, and `op`. Each process starts empty at revision 0. Replies carry `protocol: 1`, current `revision`, and either `status: "ok"` with a `result` or `status: "error"` with an `error` object. Requests for another revision fail with `stale_revision`. Requests contain no host paths, programs to execute, linker controls or shell commands.

| Operation | Request fields and response |
| --- | --- |
| `apply` | `edits` array, each `declare` with `interface`, `replace_body` with `function` and `body`, `fill` with `function`, `hole`, and expression `value`, or `fill_source` with `function`, `hole`, and expression text in `source`. Publish at the next revision on success. An empty array is read-only. |
| `open` | `snapshot` object. Replace the workspace at the next revision after validation. |
| `inspect` | `function` ID. Return the entity with its interface and body. |
| `context` | `function`, `hole`, and optional `after` cursor. Return the obligation, lexical bindings, contract and resource profile, dependencies, applicable intent operation names, and up to 32 signatures compatible by result type. Calls may still require arguments, a contract check, or resolving another hole. |
| `relationships` | `function` ID. Return direct dependencies and transitive consumers excluding the requested entity. |
| `probe` | `function` and optional `cases` and `boundaries`. Each case supplies typed `arguments` and optional `expected`. On a hole-free workspace, evaluate up to 64 supplied or generated inputs in the independent reference evaluator. Return the first unequal result, trap or inconclusive execution, with its inputs. No executable entry is required. |
| `test_ir` | Accepts the same batch fields as source-session `test_ir`, including `function`, `cases`, `optimized`, `first_failure`, optional observations and execution limits. On a hole-free workspace, return batch results under `result`. No executable entry is required. |
| `validate` | Return current function and hole counts and whether the closed snapshot has an entry. |
| `snapshot` | Return the canonical snapshot. To compile, write the result object to a file and run `segel build-graph snapshot.json -o program`. |

Probe values use the core Value encoding. For example, an unsigned 32-bit value of 7 is `{"kind":"int","value":["u32",7]}`. Signed integers store their two's-complement bit pattern masked to their width. Floating values use raw unsigned bits, for example `{"kind":"f32","value":2147483648}` for negative zero. Float boundaries cover both zeros, both infinities and a NaN. Boundary sampling starts at zero, then changes one parameter at a time to an extreme or neighboring value, in parameter order. Probe evaluations have a 10,000-step model fuel limit per case and a bounded call stack. A generated boundary can fail a legitimate precondition. The response reports the trap as an observation. Completing samples reports only the supplied assertions that passed and the count of tested cases. Budget exhaustion is inconclusive.

The first batch checks and lowers the closed workspace. A body-only edit
between closed revisions refreshes just the changed checked bodies and IR
functions, including any initialized optimized interpreter. A new snapshot,
interface, type, or unresolved hole clears the engines. Rejected or stale
edits preserve them. Batch spans are revision-local adapter ordinals.
The independent evaluator remains available through `probe`.

Requests and externally loaded graph files have a 32 MiB limit. A source fragment has a 16 KiB limit. Current limits are 256 edits, 8,192 functions, 32 parameters per function, 32 nested construction levels, 8,192 adapter sites per function and 100,000 sites per workspace. Frames exceeding a limit, invalid requests, rejected edits and failed builds yield no new executable. The native builder stages a successful artifact and only then replaces the destination.


Scalar `fill_source` fragments accept checked `core::` integer calls. Structured expressions can use `{"op":"intrinsic","name":"…","arguments":[…]}` to select the same shared checker. This includes bit extraction and insertion, saturation, rotations and population count. Primitive binary and unary operations may also use the corresponding checked enum tags. [Scalar operation semantics](surface-specification.md#bit-operations-and-saturation).

### Struct declarations and fragments

The protocol emits `struct`, `structs`, `declare_struct`, and `inspect_struct`. It still reads their historical spellings in requests and snapshots. A transaction can append a struct with `{"op":"declare_struct","struct":{"id":"Pair","fields":[{"name":"count","ty":"u32"}]}}`. Snapshot `structs` preserve declaration order. The stable workspace type key `{"struct":0}` identifies the first declaration, and `inspect_struct` returns its names and checked layout. Struct declarations are immutable within a workspace revision lineage. A batch can refer to other struct declarations in the same batch. Cycles, duplicate fields, unknown types and rejected bodies roll back the whole batch.

A `struct` expression has a `struct` name and ordered `fields` with `name` and expression `value`. A `field` expression selects a named member from its `value`. Clients can also fill existing struct or field holes with ordinary expressions such as `Pair { count: 8 }` or `read().count`. The same checker validates nominal identity, initialization and projections. A let binding may set `mutable: true`. An `assign` body takes `target`, `value` and `next`, and checks the target for writability. Hole context can include `expected_struct` and the visible mutable bindings in `hole.writable`.

The probe protocol accepts explicit struct values shaped as `{"kind":"struct","value":{"ty":0,"fields":[{"kind":"int","value":["u32",8]}]}}`. Field values are in declaration order. Boundary probes over struct parameters require caller-supplied cases rather than generating an aggregate test input automatically. [Struct semantics](surface-specification.md#structs).

### Byte buffers and word access

A `byte_buffer` body has a `name`, `length` and `next` body. It creates a zero-initialized mutable fixed array of `u8` using the shared stack storage budget. A `store_word` body specifies `array`, `index`, `word`, `order`, `value` and `next`. A `load_word` expression specifies the array, index and order. Its optional `word` field otherwise comes from the expected type. Order is `little` or `big`. An expression fragment such as `core::load_le(bytes, offset)` can use the hole's expected type. Hole context lists visible local byte buffers with their lengths in `hole.buffers`. All accesses share the source bounds and writable-storage checks. [Endian word semantics](surface-specification.md#endian-word-access).

An optional `initial` list of bytes on `byte_buffer` replaces zero initialization. Its count must match `length`. The shared checker and native backend use the same array initialization as a source byte string. Earlier snapshots with no `initial` field retain zero initialization. [Fixed byte strings](surface-specification.md#fixed-byte-strings).

### Integer conversions

A `cast` expression contains `ty` and `value` and accepts `mode` of `checked`, `truncate`, or `bit_preserve`. Omitting `mode` selects the existing checked numeric conversion. `fill_source` accepts `as`, `core::checked_cast`, `core::trunc_cast`, and `core::bit_cast` spellings. The shared checker enforces operand types and the widths required by each mode. [Integer conversions](surface-specification.md#explicit-integer-conversions).
