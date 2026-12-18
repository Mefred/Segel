# Segel v0 surface grammar and elaboration

This document is normative together with the [semantic core](language-specification.md). The core is the input model of the reference evaluator and the checked compiler representation. This is the target v0 surface; the current compiler implements a subset listed in [PROGRESS.md](../PROGRESS.md), not every production below. The compiler implements manifest-granted standard streams and [application operations](../docs/application-capabilities.md). Grouped imports, temporary array-literal borrows, and stored or returned references remain part of the target surface. Elaboration is deterministic and hygienic, precedes optimization, and preserves ownership, effects, left-to-right evaluation, logical resource charges, and the first observable trap. Surface spans are the source sites for checks that elaboration creates. The elaborator does not evaluate arbitrary user code or relax the semantic core.

## Syntax extensions

The following amend the core EBNF. An amended production replaces the matching part of the core production. All other rules remain. Square brackets and braces in the metalanguage are optionality and repetition unless quoted.

```ebnf
import        = "use" path [ "::" "{" items(ID) "}" ] ";" ;
function_body = "{" { statement } [ expr ] "}" | "=" expr ";" ;
declaration_statement = ("let" ["mut"] | "var") items(binding_init) ";" ;
binding_init  = ID [ ":" ( type | "[" type ";" "_" "]" ) ] "=" expr ;
module_constant = [ "pub" ] "const" ID ":" primitive_type "=" expr ";" ;
array_count   = expr ;
array_repeat  = "[" expr ";" array_count "]" ;
integer_atom  = INT [ integer_suffix ] ;
for_statement = "for" ("(" for_header ")" | for_header) block ;
for_header    = loop_binding "in" expr [ ".." expr ] ;
loop_statement = "loop" block ;
loop_binding  = ID | "_" | "&" "mut" ID ;
if_statement  = braced_if | "if" expr control_transfer ;
braced_if     = "if" expr block [ "else" ( block | braced_if ) ] ;
control_transfer = ( "return" [ expr ] | "break" | "continue" ) ";" ;
assignment    = expr ( "=" | compound_op ) expr ";" ;
compound_op   = "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "^=" | "|=" | "<<=" | ">>=" ;
variant_atom  = "." ID [ "(" list(expr) ")" ] ;
variant_arm   = "." ID [ "(" list(binding) ")" ] "=>" block ;
match_expr    = "match" expr "{" items(value_arm) "}" ;
value_arm     = ( (path | "." ID) [ "(" list(binding) ")" ] | literal_pattern | "_" ) "=>" expr ;
expr          = cast_expr { binary_op cast_expr } ;
cast_expr     = prefix { "as" typename } ;
postfix_tail  = "." ID | "[" expr "]" | "?" ;
bit_prefix    = "~" ;
bit_binop     = "<<" | ">>" | "&" | "^" | "|" ;
```

Use `function_body` for the function body. A final expression without a semicolon elaborates to a return through the ordinary type, contract, and cleanup rules. A final `if` can use this form when every arm contains a single expression and the chain has a final `else`. Statement blocks nested inside the function use the core block production. The grouped binding rule replaces the single binding in a block. The surface `if_statement` replaces the core conditional production. Parentheses around an `if` condition are optional. A struct literal in a condition requires a surrounding parenthesized expression to distinguish its braces from the branch. The `control_transfer` form has no `else` and admits no nested unbraced statement. Statements admit the new loop forms and assignments, and the first expression of an assignment must be a place. Atoms and arms admit the leading-dot forms. Atoms also admit `match_expr`. A match uses statement-block bodies throughout or value-expression bodies throughout, distinguished by the token after its first `=>`. Ordinary standalone expression statements end in `;`. `array_repeat` is an additional atom. The integer suffix is the adjacent name of an integer type within the same token, for example `0u32`. Add `bit_prefix` to the core prefix operators, `bit_binop` to the binary operators, and use `postfix_tail` for postfix operations. `as`, `in`, `for`, `loop`, `break` and `continue` are reserved surface keywords. The lexer uses longest match, so `>>=` is one token in expressions and `..` ends the first range expression at the loop delimiter. Nested type-argument closing angles split before expression lexing resumes. Surface-only `?` and new operations are excluded from checked contracts by the contract expression rules. Only `view.len` as defined below is an additional spelling for the existing total length query in a permitted contract context.

Operator precedence from high to low is postfix (field, index, `?`), prefix, casts, multiplicative, additive, shifts, bitwise AND, XOR, OR, ordering, equality, logical AND, logical OR. Between operators listed at distinct levels the higher level binds first. Shifts and bitwise binary operators associate left. Compound assignment is a statement. A leading dot begins a variant only in the operand or arm position. A period following a value is a projection.

Module constants have an explicit numeric or boolean type. Initializers
admit literals, references to other visible constants, scalar operators,
casts, conditionals, and pure scalar intrinsics. A module may import a
public constant with `use module::NAME;`. Forward references are allowed.
The compiler resolves dependencies once, rejects cycles, checks the
expression at the declared type, and evaluates it with checked scalar
semantics. User function calls, memory operations, and host effects
are outside this evaluation profile. Evaluation has a 4,096-step
budget per declaration, and dependency resolution supports up to
128 levels and 4,096 project constants.

Reading a constant elaborates to its checked scalar value. Local
bindings can shadow it in ordinary expressions. Fixed array types
and repeat counts may use a nonnegative integer literal, a named
integer constant, or a constant expression checked as `usize`.
Names in array lengths always resolve to module constants, and the
result must fit the array length. No
storage or runtime initialization is allocated for a constant.

## Deterministic lowering

| Surface form | Core elaboration and static obligations |
| --- | --- |
| `fn f(...) -> T = expression;` | The existing body `{ return expression; }`. Evaluate once under the function's declared result type and ordinary contract and cleanup rules. No implicit return from an ordinary statement block. |
| `[value; N]`, `[T; _]` | Check the length as an unsuffixed integer representable in `u32`. Evaluate the copyable repeat operand once, even for zero elements. Fill in index order. A local array annotation with `_` takes its length from the list or repeat initializer. A written length must match. |
| `0u32`, `0xffu8`, `-0b1000_0000i8` | Accept decimal, hexadecimal, and binary integer literals. An adjacent type suffix fixes the literal's type. Apply the representability check including the sign of a directly negated literal. |
| `a == b`, `a != b` on fixed arrays | Compare initialized scalar elements of named arrays with matching element type and length, in ascending order, stopping at the first difference. Only empty arrays compare equal without reading an element. Read operands under existing loan permissions. |
| `let a = A, b: T = B;` and `var …` | Sequential declarations of the same mode in the enclosing scope. Each initializer sees earlier bindings and runs once. A failing or propagating initializer leaves subsequent ones unevaluated and uses normal scope rules. Each name obeys the core duplicate and initialization rules. |
| `let mut value = A;` | An alternative spelling of `var value = A;`. One `mut` applies to the entire grouped declaration. |
| `use pkg::{A, B};` | Import `pkg::A` and `pkg::B` in list order, with the same lookup and visibility rules. No implicit imports or wildcard groups. |
| `place op= rhs;` | Capture the writable place and check its bounds once, then copy its initialized, copyable old value. Evaluate the RHS once, compute `old op rhs` using the primitive definitions, then overwrite. Keep the core assignment's protection against overlapping mutation, move and invalidation during RHS evaluation. The user-visible trap is attributed to the failed index, RHS operation or compound operator as applicable. |
| `a & b`, `a \| b`, `a ^ b`, `~a`, `a << n`, `a >> n` | Lower to core bit arithmetic. Bitwise binary operands widen losslessly to an expected integer type or a known operand type that contains the other operand's range. Bitwise assignment gives the right operand the destination type. A concrete expected integer type also supplies the width of a left shift, with lossless conversion before the shift. `~` and right shift retain their operand typing. Counts are `usize` and trap at or above the effective width. |
| `expr as I` | Explicitly checked conversion between concrete integer types, with the cast token as the source site on range failure. Cast chains associate left. The operation lowers to the core checked conversion. |
| `expr?` | The operand is the fixed prelude `Result<T,E>`, and the function returns the fixed prelude `Result<U,E>` with identical error type identity. Evaluate the operand exactly once and branch on its discriminant. On `Ok` continue with its moved or copied value in the surrounding expression. On `Err` use the ordinary function return path with the same error payload, running the enclosing function's postcondition and normal exit cleanup. This generalizes to nested expressions in evaluated order. There is no error conversion, catch, or cross-function escape. |
| `match (scrutinee) { pattern => value, … }` | Evaluate one scrutinee and choose exactly one exhaustive outer variant arm. Check reachable value-producing arms against one result type, using the expected type when supplied. Evaluate the winning value once and transfer it to the enclosing continuation after normal arm cleanup. Direct error propagation or traps take their ordinary control paths. Lower to the core match and a typed continuation input, with the same payload binding and drop rules. |
| `.Variant`, `.Variant(args)`, or `.Variant(bindings) => {…}` | Expand the variant using the uniquely known expected nominal enum type or the scrutinee type. A payloadless constructor can omit parentheses. Context flows recursively from the variant payload declaration into its arguments, including a nested dotted constructor. Match and core arity, visibility, initialization and move rules apply. If that type is unavailable when resolving the constructor, qualify it or give an expected type. No lookup by variant spelling over visible enums. |
| `r.field` | If the base is a direct reference binding to a struct, lower to `(*r).field`. The resulting place retains the exact permission and projection. A by-value struct uses normal field lookup. Whole-value reads through a reference still use `*`. |
| `view.len` | For an owned fixed array, return its static length. For a reference to an array or slice, lower to the core read-only view length. A struct field named `len` is ordinary field access. Length access has the same loan restrictions as the core intrinsic. |
| `f(&[a, b])` | At a direct shared reference parameter to an array or slice, evaluate the copyable-element literal left to right into a fresh immutable temporary. Use the known parameter element type and supply the resulting view. The ordinary argument extent bounds the borrow. Drop the temporary at expiry or on an earlier normal return. Mutable temporary borrows and reference locals initialized from rvalues are excluded. |
| `f(r)` at a reference parameter | Resolve the direct call and its expected parameter type by the ordinary rules. When `r` is a bare existing reference binding with the same referent type, insert a child loan `&*r` or `&mut *r` from shared or exclusive access as required. Exclusive to shared is allowed, shared to exclusive is rejected. The explicit spelling gives the same loan and extent. Passing an owned place still requires explicit borrowing. No inferred reborrow from arbitrary expressions, no implicit move, and no two-phase reservation. |
| `for (i in lo..hi)` | Evaluate `lo` then `hi` once and store them in hygienic temporaries of one concrete integer type. A concrete bound fixes the induction type. Otherwise compatible uses of the index can supply its type, including typed call arguments and local initializers, arithmetic operands, or array indices. Conflicting uses are errors. An unconstrained range defaults to `usize`, or `i32` if either bound is a directly negated literal. Start the induction at `lo`. On each `i < hi` iteration bind an immutable copy `i` for the body. Increment by one after normal iteration exit or `continue`, skip the increment on `break` or `return`. Empty or reversed ranges do nothing. The successful comparison proves the increment cannot overflow. |
| `for _ in lo..hi` | Parentheses around a `for` header are optional. A value binding written as `_` discards the index or element and cannot be read in the body. |
| `for (value in view)` | A named fixed array or direct reference to an array or slice of copyable elements. Form a shared reborrow for the loop, cache its length once, and use an increasing `usize` range. Copy the current element to an immutable binding per iteration. Mutation through the bound view or relocation of its source remains barred while the loop uses it. For in-place mutation use the exclusive-item form or an explicit checked index loop. |
| `for (&mut item in view)` | A named mutable fixed array or direct exclusive reference to an array or slice. Create one loop-wide exclusive reborrow and snapshot the length. On each increasing index, reborrow just that element as a fresh exclusive reference local for the iteration. It cannot escape, move out the referent, or be used after that iteration, and it ends before the next iteration starts. Access through the original view is suspended until loop exit. Cleanup and latch rules apply as in range loops. The range form accepts only a value binding. |
| `if (test) return value;`, `if (test) return;`, `if (test) continue;`, `if (test) break;` | Elaborate to the same scoped branch as `if (test) { transfer; }`. Evaluate the condition once. The transfer and its operands run only if the condition is true. Preserve return contracts, cleanup, loan and ownership checks, and the nearest loop target. A conditional with `else` uses the braced form. |
| `if (a) { … } else if (b) { … } else { … }` | Place the second conditional in the preceding false branch. Conditions run once, in order, until the first true condition. Every arm has a braced body. |
| `let value = if test { a } else { b };` | In an expression position, check a boolean condition and two matching primitive values. A surrounding expected type or a typed arm can resolve an integer literal in the other arm. Only the selected arm runs. An `else if` can supply the false arm. |
| `loop { body }` | Iterates with no condition evaluation. `break` exits, `continue` repeats, and returns and traps propagate. Each backedge has the ordinary loop ownership and cleanup rules. A loop with no syntactic break targeting it has no fallthrough. |
| `while test { body }` | Parentheses around the condition are optional. A literal `true` condition elaborates to `loop`, including its exit and resource rules. |
| `break;`, `continue;` | Only in the innermost loop. Lower to the exit or latch edge after normal cleanup of exited scopes. A `while` latch goes to its condition. A `for` latch increments its hidden induction variable first. Enforce the existing reachable-state agreement at all joins and loop backedges. |

The rule for compound assignment preserves the order even when `index` is computed by an effectful call. For example `data[index()] += compute()` calls `index` and checks its bounds before `compute`. A zero-iteration loop evaluates its two bounds but none of its body. An error produced by the first initializer in a grouped declaration prevents execution of later initializers. These properties hold even when the compiler eliminates temporaries or inlines helpers.

Elaboration distinguishes staged operands from committed operations. An early normal return, including `?` within another call or aggregate constructor, keeps the returned error payload and releases already evaluated and still-owned operands in reverse order. Only initialized aggregate members can hold live owners. Later operands and the enclosing operation never run. A language trap takes the existing terminal path without cleanup.

## Local last-use loan inference

Surface reference locals remain immutable, with no storage in aggregates, reference-valued returns, general reference type parameters, higher-order capture, or inferred interface-lifetime relations. Call arguments keep the core full statement or condition extent. For a named local loan the surface admits early termination when its value and all pending descendants will not be used again along that continuation. Reference formation still checks conflicts at creation even when the variable is subsequently unused. An owner can be borrowed again after its outstanding conflicting loans end.

The checker elaborates this rule using a function-local CFG.

1. Type-check first and resolve each named loan and direct reborrow to a stable origin and parent. Each dynamic execution of its creation starts a distinct lifetime; an ID in the CFG names a creation site. Normal scope exit is always an upper bound on the lifetime. Function-parameter origin remains valid for the entire call.
2. Compute backward may-use sets to a least fixed point: an edge's demand includes any successor path that can use the locally bound reference before its binding is killed, plus any child whose origin relies on it. A syntactic dereference, view access, reborrow and use as a compatible argument are uses. Include loop backedges and normal and propagating returns. An implicit argument loan contributes demand until its statement or condition is finished. A new iteration's declaration kills demand for the previous instance. Locals cannot escape their declaring scope. Edges can end a dynamic instance independently when no outstanding use arrives from that edge.
3. Insert deterministic end-loan facts at eligible points and check forward creation and permission conflicts on the resulting graph. Join by conservative possible active loans and close ancestors transitively. Mutually exclusive branches can end loans on different edges. An unproven conflict rejects the source with the relevant origin and future use. The compiler must never use fallback from a complex analysis to relax safety, and a conforming implementation must implement this specified analysis within its documented resource limits.
4. The core evaluator consumes the explicit loan end facts. Move/drop behavior remains separately resolved by the semantic core's state rules. Shortening a loan does not execute a user destructor, transfer a capability, or change any host operation.

Example valid at the surface assuming suitable declarations, with `current` shared and `add` exclusive. The first child ends after `current` finishes, since no successor uses `view`. If an expression later reads `view`, the exclusive child conflicts and the function is rejected.

```segel
let view = &*counter;
let before = current(view);
add(counter, 1);
```

Conformance covers an ended loan on one branch and a live loan on another, a rejected write with a future read after a join, an ancestor retained for its live reborrow, and loop backedges that demand a previous binding versus loops that create a fresh one per iteration. It also covers rejection of widening a shared loan to exclusive and maintaining an argument loan through its established core extent.

## Standard-library and future syntax boundary

Reductions and memory bulk operations start as named library constructs, with ordinary call and permission rules. Their fallback is the ordered scalar core and the compiler may recognize equivalent structured kernels after proof. [Runtime API design](runtime-and-standard-library.md) and [optimization constraints](execution-performance.md).

General reduction or bulk-expression syntax, lazy iterator protocols, custom operator dispatch, generalized iterators beyond bounded views, returned loans and two-phase borrows need additional decisions and conformance. Grouping applies to imports and initialized local declarations in this revision. Signatures continue to give each parameter's type explicitly.


### Bit operations and saturation

`core::extract_bits(word, offset, width)` and `core::insert_bits(word, value, offset, width)` accept unsigned integer words. Insertion takes a second operand of the same type, replaces the selected field with its low bits, and preserves every other bit. Offsets count from the least significant bit. Both bounds are literal magnitudes with optional `usize` suffixes. The width is positive and the entire field must fit the word. Operands are strict, evaluated once from left to right. Valid fields require no dynamic range discovery.

`core::rotate_left(word, count)` and `core::rotate_right(word, count)` rotate the bit pattern by the `usize` count modulo the word width, including for signed input. `core::pop_count(word)` returns the number of set bits in the input integer type. `core::saturating_add(a, b)` and `core::saturating_sub(a, b)` clamp the exact mathematical result to the shared operand type. Ordinary arithmetic, wrapping operations, shifts, and casts retain their existing policies.

### Structs

Declare a finite nominal product with `struct Counter { amount: u32, seen: bool }`. A literal such as `Counter { seen: false, amount: 0 }` initializes exactly one value for each declared field. Evaluation follows the written order. Field reads use `value.field`. Assignment can project through a mutable local, a fixed array or exclusive slice element, or a mutable iteration item written as `(*item).field`. An indexed destination is evaluated and bounds-checked before its right-hand side. Compound field assignments read the old field before evaluating the right-hand side.

This profile supports primitives, nested structs, and enums as fields and by-value
struct parameters and returns. Structs copy at value boundaries by default.
`struct noncopy` declares an affine type. A struct containing an affine
field is also affine. Construction and replacement consume affine field
values. The surrounding struct can move as a whole, and copyable descendants
remain accessible through projections.

Fixed arrays and shared or exclusive slices accept copyable struct
elements. Reading a struct from an array snapshots it before a later
operand can mutate the array. Loans cover their array or view root. Native
layout uses declaration order, natural field alignment, and trailing padding
for array stride. Padding is inaccessible through the language. The internal
calling convention passes immutable struct storage and writes wide returns
to caller storage.

A struct must have finite inline layout. The compiler limits struct nesting to 32 levels, fields to 64 per declaration, and inline storage to 512 bytes per struct. Frontend storage accounting charges struct locals and temporaries together with fixed arrays against the existing fixed-storage budget. A copyable struct can be an enum payload, including a padded or nested struct. [Storage and ownership rules](language-specification.md#4-storage-references-and-ownership)

### Endian word access

`core::load_le::<u32>(bytes, offset)` and `core::load_be::<u32>(bytes, offset)` load a fixed-size word. An omitted load type comes from the expected expression type. Use an explicit type argument when the context supplies none. The matching `store_le` and `store_be` operations take a third argument and are standalone statements. An explicit store type checks that argument against the stated type. Otherwise the value's inferred type sets the word type. The supported types are the signed and unsigned 16-, 32-, and 64-bit integers. A signed word uses its two's-complement bits. Storage must be a named fixed byte array or a slice of `u8`. Writes require a mutable array or an exclusive view. Offsets have type `usize` and can be unaligned.

Evaluate the offset once. Validate the entire word range before accessing any byte or evaluating a store value. Failure traps with `IndexOutOfBounds` at the intrinsic site. On success a store changes exactly the selected bytes. Byte order is explicit and independent of source value representation. The existing array-root loan rules reserve the destination through value evaluation. The x86-64 backend uses a single unaligned word load or store and a byte swap for big-endian access.

### Ranged argument borrows

At a direct slice argument, `&bytes[start..end]` and `&mut bytes[start..end]` borrow a half-open range from a fixed array or reborrow it from an existing slice. Endpoints are relative to the named storage or view. The explicit spellings `&*view[start..end]` and `&mut *view[start..end]` also reborrow a slice. The bounds are `usize` expressions evaluated once, from left to right. Before the next argument evaluate the check `start <= end && end <= length`. A failing check traps with `IndexOutOfBounds` at the borrow. An empty range at any valid boundary is allowed. The callee sees a zero-based view of length `end - start` and the call uses the existing pointer and length representation.

An omitted start means zero. An omitted end means the length of the named
array or view. `&bytes[..end]`, `&bytes[start..]`, and `&bytes[..]` use
the same rules and checks as the corresponding explicit bounds.

The loan covers the entire source root for the ordinary direct argument extent. Two ranges of the same root may coexist when both loans are shared. Range comparisons grant no additional alias permissions, including for visibly disjoint or empty ranges. [Bounded borrows decision](decisions/002-ownership-and-storage.md#checked-ranged-arguments).

### Scoped slice views

`with &bytes[start..end] as window { ... }` binds a shared view for the
block. `with &mut bytes[start..end] as window { ... }` binds an exclusive
view. The borrow checks its bounds once before entering the block. A shared
view permits reads through the source and suspends writes. An exclusive
view suspends direct access through the source. The original permissions
resume on exit, including loop control and result propagation.

`let window = &bytes[start..end];` or `let window = &mut bytes[start..end];`
binds a view for the remainder of the enclosing block. The binding is
immutable and the borrow controls whether elements can be written. Optional
`&[T]` and `&mut [T]` annotations must match the borrow. Use `with` to end a
loan earlier. Function results cannot hold a borrowed slice.

If a `with` statement is the final statement in a function or an enclosing
tail-position `with`, its body may finish with an expression and omit the
semicolon. The expression supplies the function result and normal scope
exit applies. An allocation's `else` block follows the same rule.

Named arrays and views accept both `.len` and `.len()` for length. The
canonical `.len` form and the call form elaborate to the same operation.

### Scoped disjoint views

`with core::split_at_mut(&mut buffer, at) as (left, right) { ... }` borrows a mutable array or slice and binds two exclusive views inside the block. Pass an existing exclusive view by name, or borrow a ranged window directly. Evaluate the parent borrow first, then evaluate the `usize` split point once. A split point greater than the parent length traps before the block. On success `left` covers `0..at` and `right` covers `at..length`. Either range can be empty.

The source borrow is suspended through the block. The two child views are disjoint by construction and may be passed together or split again. Each child has the usual exclusive view permissions within its own window. The child names expire on every block exit. User-defined storage of references and returned views remain open.

The source borrow is suspended through the block. The two child views are disjoint by construction and may be passed together or split again. Each child has the usual exclusive view permissions within its own window. The child names expire on every block exit. User-defined storage of references and returned views remain open.

### Fallible scoped buffers

`with core::alloc<T>(count) as buffer { ... }` binds an exclusive view of
`count` zero-initialized elements for the block. `T` may be an integer,
`bool`, or a copyable struct or enum with a zero-initializable value.
Struct fields start at their zero values. Enums start in their first
variant with a zero-initialized payload, if present. For example,
`Option<u32>` starts at `.Some(0)`.
`with core::alloc(count)` uses `u8`. Length and indices count elements.
`with core::alloc<T>(count, initial)` copies an explicit initial value into
each element. The count is evaluated first. After successful allocation,
`initial` is evaluated exactly once, including when the count is zero, then
the elements are filled before the body runs. The new view is visible only
in the body. A failure during initialization follows its original control
path. An early return from the initializer releases the allocation.
Allocation checks the total byte size against the configured per-buffer limit
before entering the block. An optional `else { ... }` handles an allocation
that exceeds the limit or fails to acquire storage. Without that block,
failure traps at the allocation site. The buffer supports shared and exclusive reborrows with
the ordinary slice rules. Normal block exits release it, and
`free(buffer)` releases it early. The original view and its reborrows
cannot escape the scope.

A project can set `"heap_budget": 65536` in its `.sgproject` to cap total
live allocation bytes across calls. A budget of zero permits zero-length
allocations. Omit the property to use the per-buffer limit alone.

### Transferable typed ownership

`with core::box<T>(initial) as owner { ... } else { ... }` evaluates
`initial` once as `T`, then tries to allocate one initialized element.
`T` is an integer, `bool`, or a copyable struct or enum that can be stored
in a typed buffer. The successful block binds a mutable
`Box<T>` owner. The optional failure block handles heap-budget exhaustion
and allocator failure. Without it, failure traps at the allocation site.
Move the whole owner by binding it, assigning it, returning it, or
passing an owning expression to a function. A bare value statement cannot discard
an owner. Use `core::drop_box(owner);` to release it early.

`with core::open_box(owner) as cell { ... }` consumes the owner and binds a
mutable length-one slice. The slice supports ordinary lexical reborrows
and releases the allocation when its scope ends.

`with &owner as cell { ... }` borrows shared access to the same
length-one slice. Use `with &mut owner as cell { ... }` for exclusive
access through a mutable owner binding. The `let cell = &owner;` and
`let cell = &mut owner;` forms keep the loan until the enclosing block
ends. A loan prevents moving, dropping, or replacing the owner. The view
supports ordinary slice operations and reborrows, and cannot be freed or
returned. See the
[working example](../examples/box.sg).

`with core::box<[T]>(count) as owner { ... } else { ... }` tries to
allocate a `Box<[T]>` of `count` initialized elements. A count is
`usize`. The zero values match `core::alloc<T>`. Its lexical views have
the requested length. The
[owned buffer example](../examples/owned-buffer.sg) grows a byte buffer
and preserves the original allocation on failure.

An inline enum can own a `Box<T>` or `Box<[T]>` directly. Construct it
with `.Some(owner)`, `.Ok(owner)` or a named enum variant. Matching moves
an active box into its arm binding or drops it if ignored. Propagating a
`Result` that owns a box transfers whichever outcome is active. A reserve
function can return `Result<Box<[u8]>, Box<[u8]>>`, with the replacement
on success and the original on failure.

An enum can also carry owning structs or other owning variants.
Match `Option<Vector<T>>` to acquire a vector or handle failed allocation.
Returning `Result<Packet, Failure>` can transfer distinct nested owners in
each outcome. See [nested ownership](../examples/nested-ownership.sg).

A struct may contain boxes, owning enums and nested owning structs.
Initialize owning fields with expressions of the declared type. Move or replace the whole value.
Use `with &mut table.row.data as bytes { ... }` or `let bytes = &table.row.data;`
to borrow a boxed field. Bind the view before slicing it or passing it as
an argument. See [disjoint field loans](../examples/box-fields.sg).

Use `let storage = core::take_field(record.buffer);` to consume a named
record and transfer its single owning field. Every other field must be
copyable. Read any needed metadata first. The entire record moves, and
any live loan or external seal prevents the operation.

To keep owning siblings live use `let old = core::replace_field(x.item, next);`.
The first argument names a direct field of a writable record local. It
requires the same module permission as assignment and no active loans of
the local. Evaluate `next` first, then replace the field and return its
previous value. An `Option<T>` field accepts `.None` to take the active
payload without leaving a hole. See [field exchange](decisions/027-field-exchange.md).

### Sealed records

Declare `pub struct sealed Token<T> { value: T }` to expose readable
fields and restrict creation and internal writes to the defining module.
The value is affine. Other modules can use constructors and operations
exported by the defining module. This includes updating methods that
return a whole replacement. See [owned UTF-8](../stdlib/string.sg).

### Checked prefix views

A sealed declaration may add `view(mut data[..used])` before its opening
brace, where `data: Box<[T]>` and `used: usize` are direct fields.
`let xs = &v;` and `with &v as xs { ... }` borrow the first `v.used`
elements. The `mut` grant also allows `&mut v` on a writable local.
`v.len()` reads the declared length. Borrowing checks the length against
the allocation once and traps at the borrow if it exceeds capacity.
The implicit box loan survives through the entire slice scope. Slice
arguments, subslices, indexing and iteration use the bound name. A
projection through an outer sealed field still requires permission
from that field's module for an exclusive loan.

### Borrowed UTF-8

`struct sealed String view(utf8 buffer)` forwards the shared byte prefix
of its `buffer` field. Bind `let text = &s;` or `with &s as text { ... }`
to pass a named `&String` argument. Bind `let part: &String = &text[i..j];`
for a checked, scalar-aligned loan. Without the annotation the subrange
is a byte slice. Both forms use byte offsets. The lexical owner and
parent loan must outlive the new binding. Exclusive text loans are invalid.

### Receiver calls

Declare a method as an ordinary function with a typed first parameter.
The conventional name `self` has no special binding behavior. In a scope
where `f` is visible, `x.f(a, b)` elaborates to `f(x, a, b)`. This includes
the same left-to-right evaluation, permission checks, import rules,
argument conversions and effect requirements. There is no implicit
borrowing, dereference, dynamic lookup or overloading. A bare field access
uses the existing field rules. The existing `x.len()` spelling is reserved
for the array and slice intrinsic. Each chained call consumes its receiver
according to the first parameter type. See [owned methods](../examples/owned-methods.sg).

### Updating methods

A declaration such as `fn advance(mut self: Counter, step: i32) -> Counter`
opts into updating calls. A standalone statement `x.advance(n);` elaborates
to `x = advance(x, n);`. The receiver must be a named mutable local of
exactly the declared receiver type, without widening. A field, indexed
place or temporary cannot be the destination. Ordinary borrow and move
checks apply. A later argument that propagates an error releases the
pending receiver and skips the assignment.

Calls in value position retain ordinary by-value semantics. Thus
`let next = x.advance(n);` binds the returned value to `next` and consumes
an affine `x`. The same applies to a final expression without a semicolon.
An ordinary function call `advance(x, n)` never writes back implicitly.
A receiver named `self` without the `mut` marker preserves the existing
function rules. See [ADR 020](decisions/020-updating-methods.md).

### Fixed byte strings

A declaration such as `var header = b"SG\0\x01";` initializes a local fixed array of four `u8` elements. Byte strings accept printable ASCII, with the escapes `\0`, `\n`, `\r`, `\t`, `\\`, `\"`, and `\xHH`. The hex escape consumes exactly two digits, and every escape emits one byte. There is no implicit terminator. A byte string supplies its element type even when empty. An explicit array annotation must use `u8` and agree with the decoded length if it specifies one. The declaration's `let` or `var` selects mutability. Ordinary fixed storage and borrowing rules apply.

A byte string can directly supply a shared `&[u8]` argument, as in
`parse(b"SG\0\x01")`. Each literal site has read-only fixed storage for the
duration of the containing call frame. It is initialized once on function
entry after any entry contract and counts against the frame's fixed-storage
limit. The borrow ends with the argument's usual extent.

A single-byte literal such as `b'A'` has type `u8`. It uses the printable ASCII and byte escapes of fixed byte strings, with single quotes as delimiters and `\'` for a literal apostrophe. The contents must decode to exactly one byte.

### Explicit integer conversions

Float conversions follow the [core floating-point rules](language-specification.md#6-execution-and-observable-behavior). Between integers, `value as T` and `core::checked_cast::<T>(value)` preserve the numeric value or trap with `ConversionOutOfRange`. `core::trunc_cast::<T>(value)` requires a narrower integer target and keeps its number of low bits. `core::bit_cast::<T>(value)` requires equal-width numeric types and preserves their full bit pattern. The target signedness determines how subsequent operations interpret the bits. The representation conversions evaluate their input once and add no range trap. The current target uses 64-bit `usize` and `isize`.

### Integer widening at value boundaries

A typed local initializer, plain assignment, scalar call argument, or function
return can accept an already-typed narrower integer if its entire range fits
the destination. The operand runs once and the conversion preserves its
numeric value. Signed values widen to signed types. Unsigned values can
widen to a wider unsigned or signed type. Same-width conversions and
narrowing use explicit casts. Integer comparisons also accept different
widths when one operand type contains the other operand's entire range.
Each operand evaluates at its own width before the comparison widens its
result. This preserves checked arithmetic and trap order inside the
operands. Arithmetic operands and compound assignments retain their
existing type rules.
