# Segel v0 semantic core and execution specification

Status: normative core of v0. The Rust implementation covers a checked scalar and copyable-struct subset of this specification; [PROGRESS.md](../PROGRESS.md) records the implemented subset and [the roadmap](roadmap.md) records the remaining conformance work. Full v0 conformance and the package, capability, ownership and concurrency surfaces remain open. The companion [surface specification](surface-specification.md) defines the target author-facing syntax, deterministic elaboration and local loan inference. The unit of specification is a closed package graph targeting 64-bit Linux on x86-64. Extensions to the core are listed at the end. A translation may reject an otherwise valid program when it exceeds a versioned implementation limit, with a resource diagnostic. Such rejection establishes neither a typing error nor a safety violation.

[Semantic construction format 1](construction-specification.md) defines an experimental alternative frontend and partial-program judgment. Only a closed and checked snapshot enters the dynamic semantics in this document.

## 1. Source, parsing and namespaces

Source is UTF-8. Identifiers consist of ASCII letters or underscore followed by ASCII letters, digits, or underscores. Keywords and the standalone wildcard `_` are reserved. Source identifiers are case sensitive. Spaces, tabs, LF, CRLF, and `//` comments through end of line are separators. Files have no significant indentation. Lexing uses longest match, except that adjacent closing angles split while parsing a type or explicit type-argument list. Core notation spells shifts as intrinsics. An integer token is an unsigned decimal magnitude or a magnitude with the lowercase `0x` prefix followed by hexadecimal digits. An underscore may occur only between two digits of the chosen radix. Alphabetic hexadecimal digits are case insensitive. These spellings share the same integer value and range rules. A leading minus is a separate prefix operator. The literals `true` and `false` are booleans. A unit value is `()`. A floating token starts with decimal digits and has a fractional part, an exponent, or an explicit `f32` or `f64` suffix. A fractional part requires digits after the point. An exponent begins with `e` or `E`, an optional sign and at least one digit. Digit separators follow the integer rule. A suffix can follow either part. A leading minus remains a separate operator. Documentation and comments can contain Unicode.

Each source file uses the `.sg` extension and defines a module. A pinned build manifest declares unique module paths, the designated root, dependency identities, and the optional executable entry. Paths resolve lexically against locals, function type parameters, explicit imports, the current module, and the fixed prelude as applicable. A local shadows an outer local. A `let` declaration may also shadow a same-scope immutable primitive binding with another primitive value. Its initializer sees the earlier binding. Primitive values here are integers, booleans, and unit. Other same-scope redeclarations, duplicate imports or items of the same name, and imports conflicting with local items are errors. A module may import only a public item from another module. Resolution of declarations precedes body checking and supports ordinary mutually recursive calls. Separate type and value positions disambiguate constructors from calls. Source paths are logical names, independent of the filesystem once resolved by the manifest.

Alphabetic grammar terminals are reserved keywords. Qualified `core::` and `host::` paths always resolve to the versioned trusted profiles. A package or import cannot replace those module identities. Trusted opaque types likewise use profile identity rather than spelling for equality. No declarations, imports, or procedure calls execute during compilation.

### Local project manifests

A version 1 `.sgproject` manifest is a JSON object with `format: 1`, `root`, and a `modules` array of objects with `name` and `path`. Paths identify unique regular `.sg` files below the manifest directory. The CLI sorts modules by logical name. A standalone `.sg` invocation checks its source in one namespace.

In a project, header declarations of the form `use module::name;` introduce a public function, enum, or struct into its matching namespace. Imports name declarations in their defining module. Private declarations, unknown targets and conflicts within a namespace are errors. Resolve interfaces before checking bodies. Recursive calls and references between modules require no special import ordering. Concrete `Option<T>` and `Result<T,E>` applications are shared when their argument types are identical. Distinct named types stay nominal even when their names and layouts coincide.

The root module owns the executable entry. A nullary `main` returning `i32` is eligible with either visibility. `pub` controls imports. An edit to another module cannot substitute its own `main`. The project compiler checks the closed set together and preserves per-file diagnostics. A native trap encodes its span in the logical source sequence, with one virtual byte between modules. Module names, ordering and toolchain inputs are part of build reproducibility. The profile limits projects to 256 modules, 4 MiB per source, and 16 MiB total logical source bytes.

## 2. Core notation grammar

In this grammar `FLOAT` denotes a floating token and `INT` denotes an unsuffixed integer token. EBNF uses quoted terminals, `[x]` for optional items, and `{x}` for repetitions. `ID` excludes keywords. Dots in meta notation below do not denote source tokens. `items(X)` means `X { "," X } [","]` and `list(X)` means `[items(X)]`. Whitespace is insignificant outside comments. The semantic restrictions below refine the context-free grammar.

```ebnf
file        = { import } { declaration } EOF ;
import      = "use" path ";" ;
declaration = ["pub"] ( function | struct_decl | enumeration ) ;
path        = ID { "::" ID } ;
typename    = "bool" | "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64"
            | "isize" | "usize" | "f32" | "f64" | path ;
typeparams  = "<" items(typeparam) ">" ;
typeparam   = ID [ ":" "copy" ] ;
typeargs    = "<" items(type) ">" ;
type        = typename [typeargs] | "(" ")" | "[" type ";" INT "]"
            | "&" ["mut"] ( type | "[" type "]" ) ;
parameter   = (ID | "mut" "self") ":" type ;
field       = ID ":" type ;
variant     = ID [ "(" items(type) ")" ] ;
struct_decl = "struct" [ "noncopy" | "sealed" ] ID [typeparams] [prefix_view] "{" list(field) "}" ;
prefix_view = "view" "(" ( ["mut"] ID "[" ".." ID "]" | "utf8" ID ) ")" ;
enumeration = "enum" ID [typeparams] "{" items(variant) "}" ;
function    = "fn" ID [typeparams] "(" list(parameter) ")" "->" type
              ["effects" "(" items(ID) ")"]
              ["requires" "(" expr ")"] ["ensures" "(" expr ")"] block ;
block       = "{" { statement } "}" ;
statement   = ("let" | "var") ID [":" type] "=" expr ";"
            | "return" [expr] ";"
            | "if" "(" expr ")" block ["else" block]
            | "while" expr block
            | "match" expr "{" arm { arm } "}"
            | "assert" "(" expr ")" ";"
            | block | expr ["=" expr] ";" ;
arm         = (path "(" list(binding) ")" | literal_pattern | "_") "=>" block ;
binding     = ID | "_" | ["-"] INT | "true" | "false" ;
literal_pattern = ["-"] INT | "true" | "false" ;
expr        = prefix { binary_op prefix } ;
prefix      = ("!" | "-" | "*" | "&" ["mut"]) prefix | postfix ;
postfix     = atom { "." ID | "[" expr "]" } ;
atom        = INT | FLOAT | "true" | "false" | "(" [expr] ")"
            | "[" list(expr) "]"
            | if_value
            | path [ "::" typeargs ] ["(" list(expr) ")" | "{" list(init) "}"] ;
if_value    = "if" expr "{" expr "}" "else" ("{" expr "}" | if_value) ;
init        = ID ":" expr ;
binary_op   = "*" | "/" | "%" | "+" | "-" | "<" | "<=" | ">" | ">="
            | "==" | "!=" | "&&" | "||" ;
```

The parser treats `::<` as the explicit type-argument marker and a terminal `::Variant` after a type path as part of the path. Generic constructors use the expected type or infer from payloads. Explicit type arguments apply to the full referenced constructor's nominal type, as in `Option::None::<u8>()`. Precedence descends from postfix and prefix to multiplication/division/remainder, addition/subtraction, ordering, equality, logical AND, and logical OR. Ordering and equality are non-associative within each level. The remaining binary operators associate left. Calls are direct named calls only. `()` is distinct from an empty array, which needs a contextual array type. Unit functions may use `return;` or fall through. Other functions must return on every syntactically reachable path. A conditional loop is conservatively considered able to exit. A `while` with literal `true` elaborates to an unconditional `loop`. A `match` evaluates its scrutinee once and selects the first matching arm. A variant arm may bind or ignore the full payload, or match its boolean or integer literal value. Integer literals use the payload type and must fit its range. Literal arms cover only their named values. The checker rejects duplicate literals and cases after complete coverage of the same variant. A complete match covers every variant and possible payload, explicitly or with a final wildcard for the remaining values. A scalar match over an integer or boolean selects matching typed literals or a final wildcard covering all remaining values. Duplicate literals are rejected by their normalized value. Parentheses around the scrutinee are optional.

## 3. Types, generics and representation

Types are nominal except primitives, arrays, and reference forms. Integers have the stated width and signedness. `isize` and `usize` have width 64 in v0 and remain distinct from `i64` and `u64`. Boolean, integer, floating-point and unit values can be copied. A product, variant value, or array is copyable if every contained type is copyable. Primitive host authority and resource types are affine even when their representation is small. References follow the separate rules below. All aggregate fields are named, initially visible wherever the nominal type is visible, and evaluated in the written initializer order. A struct literal must initialize each field exactly once. Opaque host types have no source constructors or field projections. Recursive nominal storage is valid only through a fixed-size owning indirection provided by the platform, and generic instantiation must produce a finite set of reachable type and function instances.

All functions have complete declared parameter and result types. Local annotation omission and generic inference use equality constraints with an expected type from assignments, returns, and typed parameters. A narrower integer can widen losslessly at the value boundaries defined in the surface specification. There is no subtyping, dynamic dispatch, operator overloading, user-defined traits, or effect polymorphism. Integer literals adopt the unique expected or inferred integer type and default to `i32` when otherwise unconstrained. A minus directly applied to a literal is handled as a single signed constant for range validation. Other ambiguities and out-of-range literals are errors. A literal inside one array or binary operation can be constrained by the other elements or operand. Generic bodies are type-checked once over rigid type parameters and validated at each required layout. An unconstrained type parameter is treated as affine and supports moves, placement, and calls whose rigid types already match. Operations requiring integer, boolean, or copy structure must establish that structure from concrete types. Specialization occurs after type checking. A compiler may cap expanded instance counts and report the instantiation chain.

**Sealed records.** A `struct sealed Name` is affine regardless of field types. Only the module declaring it can use its struct literal, assign a field through it, or form an exclusive loan through it. Check every record on a projected write or loan path, including nested owners. The defining module is determined by declaration identity after specialization. Shared observations, moving an entire record, and replacing a writable local with another value of that type are allowed. The seal protects integrity only. Violation produces S0137. A sealed declaration can grant a [prefix view](decisions/025-prefix-views.md) of a boxed slice. This grant authorizes element access only within the checked range. The backing box is private to the defining module for direct loans.

**Nominal byte loans (core 32).** A sealed `S` declaring `view(utf8 f)`
must have a direct record field `f` granting a prefix of boxed bytes.
Its defining module maintains the UTF-8 invariant. `&S` denotes a shared
loan of that prefix. Full owner loans and explicitly typed reborrows of
loans of the same nominal type can supply this type. A named loan can
also supply a shared byte slice. The reverse conversion is forbidden.
For a typed range, evaluate both endpoints once in source order, then
trap with `AssertionFalse` at the borrow for an in-bounds endpoint
pointing at a continuation byte. The one-past-end position is valid.
Apply the usual range checks before exposing any slice. See
[ADR 026](decisions/026-borrowed-text.md).

**Consuming field (core 31).** `TakeField(slot, field)` consumes a live,
unborrowed record local and yields the designated field. That field must
require destruction and all siblings must be copyable. The slot becomes
uninitialized. Cleanup now follows the result, including pending operands
discarded on propagation. The defining module controls this operation on
sealed records. [ADR 024](decisions/024-consuming-field.md)

**Field exchange (core 33).** `ExchangeField(slot, field, value)`
requires a writable, initialized and unborrowed record local and the
declaring module's permission for sealed records. Evaluate `value`
exactly once. On normal completion the record must still be live.
Transfer its current direct field to the result and install the operand
of identical type in one operation. All siblings remain initialized.
On propagation skip the exchange. The result follows the ordinary
ownership and pending operand rules. [ADR 027](decisions/027-field-exchange.md)

**Updating methods.** Only the first parameter can be `mut self`. It must have a non-unit value type equal to the result type. It binds a mutable local in the function. The standalone receiver form is a checked assignment as specified in the [surface rules](surface-specification.md#updating-methods). A postcondition requires a copyable receiver and sees its entry value.

**Implemented generic profile.** Declare one to sixteen distinct type parameters after a function, struct or enum name. The entry cannot be generic. Type parameter names cannot hide visible types. The contextual bound `copy` permits duplication and satisfies the copyability requirement for slice and box elements. Concrete storage and ownership restrictions still apply. Omitted bounds permit moves only. Type parameters introduce no value constructor. Write exactly one explicit argument per parameter with `f::<A,B>(x,y)` or `x.f::<A,B>(y)`. Arguments are value types, excluding views and capabilities. Write `Pair<A,B>` in type position and `Pair::<A,B> { first: a, second: b }` for a struct literal. Construct generic enum variants with a contextual leading dot. The implemented profile requires explicit call arguments and does not infer nominal type arguments from payloads.

A type application has the nominal identity of its declaration in the defining module plus its ordered argument identities. Resolve names inside fields and variants in that module. Apply the ordinary aggregate layout limits, copyability, recursive destruction and enum payload restrictions after substitution. A specialized type's display name is limited to 4,096 bytes. Identical display names do not imply identical types.

Validate all declarations over distinct opaque parameters, including uncalled bodies. Validate each specialization in the declaration's lexical environment. Reuse identical argument tuples for the same declaration. Recursion with unchanged arguments reuses the function. Diagnostic S0135 covers arity, bounds and expansion limits. Per check, the queues allow 1,024 distinct instances including declaration checks, one million replayed tokens, and 4 MiB of generated symbol names. Ordinary layout limits also apply. Validation-only instances never enter the executable program.

Native layout is target-specific and opaque to safe code. Field order is logical declaration order. The implementation may choose padding, inline layout, variant encoding and scalar replacement as long as every safe observation is preserved. The ABI for trusted host adapters is a separate, versioned target contract. Safe Segel types do not gain a stable FFI or serialization layout from their source declarations. Reading padding, raw pointer arithmetic, type punning, address-to-integer conversion, and reconstructing authority from bytes are unavailable in safe code.

The fixed prelude includes `pub enum Option<T> { Some(T), None }` and `pub enum Result<T, E> { Ok(T), Err(E) }`. In core notation, construct a nullary variant with `()`, such as `Option::None()`. The surface also accepts `.None` when the enum is known. Ordinary code cannot shadow fixed prelude types. Automatic copyability is checked for generic bodies using their rigid types, so a later copyable instantiation cannot retroactively make an invalid body valid.

## 4. Storage, references and ownership

Abstract state contains a stack of scopes, initialized storage objects and subobjects, active loans, a host world, and an observable trace. A place is a local, a struct field of a place, an array or slice element of a place, or a dereferenced reference. Each place denotes a rooted storage object and projections, never an exposed address. `let` binds an immutable place, `var` a mutable one. Parameters are immutable bindings. Dereferencing `&mut T` yields a mutable place. Slice parameters `&[T]` and `&mut [T]` are abstract bounded views. Indexing either accesses the referent without an implicit reference copy. A borrow of an array may convert to the corresponding slice if the expected type is a slice, with the array length attached. A borrow of a slice referent preserves that length. Values of unsized slice type cannot stand alone.

For a well-typed value use of an initialized ordinary place, load a copyable value by copying, or move a non-copyable value from its entire owned root and mark the root moved. A by-value non-copyable match consumes the scrutinee and transfers whole payload values to the arm. Dropping or ignoring an unmatched payload releases it normally. Independent source moves from a subplace or a reference are invalid. Assignment may reinitialize a moved `var` root. A root may be accessed at a join only if it is initialized on every reachable incoming path. The loop check includes backedges when computing which roots may have moved. Returning branches have no successor at the join.

Borrow syntax `&p` or `&mut p` must name an initialized place and be used as a local initializer or a direct argument. References may be parameters and immutable locals only. They cannot be returned, rebound, stored in fields, variants, or arrays, used as generic arguments, or captured. The checked core explicitly creates every argument loan, including forwarding. Scope exit is the default end of a local loan. A surface elaboration may annotate an earlier end using the checked local last-use rules. Core loans can therefore end on explicit CFG edges before scope exit. Ending a loan changes permissions and carries no runtime effect. A direct argument loan lasts through the enclosing statement or condition expression. A parameter loan lasts through the call. An explicit reborrow through a reference may only live within its parent loan. It suspends conflicting use of that parent while active. `*r` accesses the referent via the permission of `r`. `core::len(r)` is a read-only intrinsic over array/slice views that accepts an existing reference binding without creating a transferable value.

Define conservative overlap as the same root with equal/prefix paths or an unknown relative offset. Different struct fields at the same projection level are disjoint. Distinct array indices are treated as possibly overlapping in v0. Roots granted to distinct `&mut` parameters or to conflicting shared/exclusive pairs are abstractly disjoint for the active durations imposed by the call rule. A shared loan permits overlapping reads and shared loans, and forbids overlapping write, move, drop, or exclusive loan. An exclusive loan forbids overlapping access except through its own permission lineage, subject to child loans. A mutable loan requires a mutable place. Storage must outlive all loans of it, including through explicit reborrow and nested calls. Analyze these rules at every program point. Multiple argument loans are simultaneously active during the call.

A ranged argument loan evaluates its `usize` endpoints from left to right against the supplied array or parent view. The half-open interval must start at or before its end and end at or before the parent length. On failure trap at the borrow before evaluating subsequent arguments. When admitted, the new offset is the parent offset plus the start. Its length is the end minus the start. The original root and loan permissions still govern the whole argument extent. Core format 6 adds optional bounds to the borrow node. Existing whole-view borrow encodings are unchanged.

Core format 10 adds `split_view`. It reserves the parent, evaluates one split point, checks that point against the parent length, and introduces two exclusive child views for its body. The native lowering uses the existing pointer and length ABI. Independent evaluation tracks both windows against the original storage, and ends both child lifetimes on every exit.

Core format 13 represents `with core::alloc(size) as buffer { body }` as
`alloc_scope`. It evaluates `size` once and enters `body` with exclusive
access to a zero-initialized `u8` view of that length. A zero-size allocation
has no accessible elements. A request larger than the configured per-buffer
limit or a failed allocation traps with `IoError::Other` at the allocation
site. The view cannot escape the scope.

Core format 17 adds an optional allocation element type, with `u8` as the
default. The size expression is an element count. The allocator rejects
counts greater than the byte limit divided by element stride before
multiplying. Integers start at zero, booleans at false, and copyable
structs at the recursive zero values of their fields. Copyable enums start
in the first declared variant, with a recursively zero-initialized payload
if present. The exclusive view
tracks elements, while allocation and release use bytes.

An explicit surface initializer elaborates to the start of the successful
allocation block. It captures a copyable value once and stores it over the
view using a bounded loop before the user body. Existing ordered checks,
fuel accounting, and cleanup apply to the elaborated statements.

Core format 18 adds an optional allocation failure block. If the count
exceeds the byte limit or the allocator cannot acquire storage, only the
failure block executes, without a view or a cleanup obligation. Failure
while evaluating the count takes its original control path. Interpreter
fuel, memory and call-depth exhaustion terminate validation independently
of program-level allocation recovery.

Core format 20 adds an optional `heap_budget` for the sum of live
allocation bytes across all functions. The existing per-buffer limit
still applies. A request that exceeds the remaining budget fails before
acquiring storage. Early release and normal scope exit return the
charged bytes. Zero-length allocations consume no budget. The budget
counts logical storage bytes, including element padding. OS page rounding
and interpreter validation ceilings are separate.

Core format 21 adds `borrow_scope`. It evaluates one borrow before the
body and binds that window as a fresh view. The loan ends on every exit
from the block. It uses the same half-open bounds check and pointer and
length representation as a direct ranged argument, with no buffer copy.

`free(buffer)` releases the original buffer early. The checker rejects a
release through a borrowed view and any access or release on a path where
the buffer may already have been released. Normal completion, return,
propagation and loop control release every owned buffer whose scope is
exited. Native traps end the process and the operating system reclaims its
mappings. x86-64 Linux uses anonymous mappings and releases them at scope
exit. The reference evaluator reads the legacy unscoped `alloc` node from
core formats 11 and 12 for fixture compatibility.

Core format 22 adds `Box<T>`, an affine owner of one initialized integer or
boolean. `box_scope` evaluates its initializer once, then acquires storage
and binds the owner on success. Failure enters the optional failure block
without binding an owner or charging the heap budget. With no failure block
it traps with `IoError::Other` at the allocation site. The charge is the
size of `T` and follows the allocation across moves and calls. A box can
outlive its allocation scope through an ordinary whole-value transfer.

Normal scope exits release still-owned boxes in reverse declaration order,
including parameters. Whole-local replacement evaluates its right-hand side
before destroying the old value. Arguments evaluate left to right.
An owning expression, including a nested call, moves into a pending argument
at that position. The callee receives all arguments together on success.
If a later operand propagates an error, release pending owners in reverse
evaluation order before leaving the caller's enclosing scopes. `drop_box` consumes and releases
an owner immediately. `open_box` consumes the owner and transfers its charge
and storage to an exclusive length-one view. Its normal exit releases the
storage under the scoped buffer rules. Box contents are initialized throughout.
The initial Box profile admits local bindings and function parameters and results.

Core format 23 adds `borrow_box`, which binds a length-one view into a
live box without transferring it. A slot may have multiple simultaneous
shared loans or one exclusive loan. Any active loan prevents a move,
release, or replacement of the owning slot. Loops, propagation and
returns end the loan before dropping any owner whose scope is exited.
The view and its derived addresses cease to be usable when the loan ends.
Lending and ending a loan do not change the heap charge.

Core format 24 admits copyable structs and enums as box contents,
including nested aggregates and wide `Option` and `Result` values.
The initializer produces a complete value before the allocation,
and the box takes an independent stored copy. The original value
and subsequent mutations of the box are independent. The budget charges
the verified storage layout, including padding and the enum tag, and
reclaims that exact charge on destruction. The owner ABI is still one
word. Affine pointees and aggregate fields that contain owners require
additional destruction rules.

Core format 25 adds `Box<[T]>` for a runtime-sized, fully initialized
slice of copyable elements. `box_slice_scope` evaluates its element count
once, then attempts to allocate the complete storage. Elements have the
same recursive initial values as scoped typed buffers. The budget and
per-allocation limit include an eight-byte length header and the verified
element stride times the count. In particular, an empty owning slice
charges eight bytes. Allocation failure leaves preexisting owners valid.
Moving, opening, and borrowing the slice use the same ownership
and loan rules as a single-value box. A loan exposes the actual number
of elements and gives access only to element storage. The header is
inaccessible to safe code.

The current representation has one exact length and no initialized-prefix
state. Growth can be expressed as allocation of a larger slice followed by
copying the old elements and moving the new owner. Until that succeeds, the
old allocation stays owned and charged. The previous allocation is
destroyed on the successful return path. An allocator failure may instead
return the old owner.

Core format 26 permits boxes as direct payloads of enums whose complete
representation fits the inline tag and payload words. This includes
`Option<Box<T>>` and `Result<Box<[T]>, E>` with an inline error payload.
A value of an enum with a box in any variant is affine. Moving it transfers
the active payload. Destruction releases only a box in the active variant.
Matching can move the payload into an arm binding, or release it if the
arm ignores it. The binding is subject to normal cleanup on all exits.
`?` transfers the active payload through either outcome. This includes a
box carried by the error variant. Reading a literal payload pattern on
an owning enum and using an owning return value with a postcondition
are outside this profile. Box payloads cannot themselves contain other
owners. Format 29 extends the set of owning payloads.

Core format 27 derives a struct's `needs_drop` flag from its fields. A
struct containing a box, owning enum or another owning struct is affine.
Field expressions evaluate in written order under the same pending
ownership rules as arguments. Pack the struct only after all succeed. Move or replace the
whole struct. Copyable fields may be read from a bound struct and assigned
through a mutable binding. Plain projection cannot move an owning field. Use the explicit field transfer operations above.
Scope exit, replacement and explicit `core::drop_box` destroy owning fields
recursively in reverse declaration order. Moved storage owns nothing.
An owning struct cannot be stored in a box or array.

Core format 28 extends a lexical box loan with a sequence of struct field
indices. An empty path borrows the local itself. The final type must be a
box. The checker resolves field names and the IR verifier independently
derives offsets, element type and permissions. Two loans conflict when
they use the same root and field path and either is exclusive. Distinct
box fields own distinct live allocations. A loan forbids moving, replacing
or dropping its root. Copyable sibling metadata remains accessible.
The view cannot outlive its lexical scope.

Core format 29 derives `EnumType.needs_drop` when any payload needs
destruction. Such an enum is affine, including when its active variant
carries no owner. Destruction visits only the active payload, recursively.
A successful move clears ownership in the source. An ignored arm or
replacement destroys the previous active payload once. A consuming
projection verifies its tag before transferring ownership. Propagation
preserves these rules for both outcomes. Direct boxed payloads keep their
inline layout where possible. Other owning variants use the ordinary
wide layout when needed. To bound native cleanup expansion, the static
sum of possible box releases over fields and variant alternatives may
not exceed 1,024 per type. A box contributes one, and primitives zero.
The evaluator derives direct box ownership for older formats.

Core format 12 adds a `copyable` flag to `StructType`. A `noncopy` struct
local is consumed when used by value. Reading a copyable field leaves the
local available. Whole-local assignment can reinitialize a moved local.
The compiler checks availability at branch joins and loop backedges.
A local must be live on every incoming normal path before it can be read,
moved, or modified through a field. A struct with a non-copyable field is
itself non-copyable. Field initialization and replacement transfer their
input values. A nested affine field moves together with its enclosing
struct. Copyable descendants can be read directly. Moving an affine field
out individually and storing affine array or slice elements require
further ownership rules.

An enum value contains a discriminant and at most one active payload.
Variants can carry scalars, structs, and nested enums, including the
built-in `Option` and `Result` types. Inline storage must be finite and
may contain up to 32 layers of aggregate types. Core format 19 records
whether an enum is copyable. An affine payload makes its enclosing enum
affine. Constructing the variant consumes that payload. Matching and
propagation consume an affine scrutinee and transfer the selected payload.
Equality is available for copyable enums and compares the discriminant
and active payload recursively.

Small enum values use a discriminant word and a payload word. Shared IR
represents larger enums using fixed-size storage with an eight-byte
discriminant, space for the largest payload at byte eight, and zeroed
unused bytes. Wide arguments reference immutable snapshots. The caller
provides storage for wide returns. This is an internal ABI and exposes no
language-level padding or addresses. Native projects requiring this ABI use
shared IR. Structs can contain enum fields, and both types share a finite
layout graph that rejects recursive inline storage. Copyable enums can be
fixed-array and slice elements. Taking an element value captures its active
tag and payload before later operands can mutate the storage. Array
equality compares corresponding values. Affine array and slice elements
require further ownership rules.

In core format 7, `init_bytes` initializes a fixed local `u8` array from a constant byte sequence of the exact declared length. The node has the same storage and access semantics as placing each constant byte in order. The independent evaluator charges fuel for the sequence length. Native lowering may initialize it with constant-width stores or a bounded copy from immutable data.

Core format 8 adds an optional mode to integer cast nodes. The default is a checked numeric conversion. A `truncate` cast requires a strictly narrower integer target and keeps its low bits. A `bit_preserve` cast requires equal widths and copies the bit pattern to the target type. No representation conversion introduces a trap after the input has been evaluated. [Surface forms](surface-specification.md#explicit-integer-conversions).

Assignment evaluates the destination path once before the right-hand side. The left place must be mutable and writable. During right-hand-side evaluation, overlapping copies may read a live destination, but overlapping modification, ownership transfer, and storage invalidation are disallowed. On successful evaluation, drop the old initialized value before installing the new one. Indexed operations check `index < length` before forming the element place. Indices have type `usize`. Failure traps even if evaluation would otherwise discard the result. At normal scope exit drop initialized locals in reverse declaration order and invalidate local loans before dropping their owners. End of statement drops remaining temporaries in reverse evaluation order. Aggregate drops visit fields or elements in reverse declaration or index order, and only the live variant payload. There are no user-defined destructors. Ownership-based deallocation is infallible and has no externally visible event in v0. Host handles with observable closing behavior use explicit fallible operations, with any host reclamation occurring under the host adapter contract. Implementations must preserve logical allocation accounting as defined below.

The following schematic judgments fix the transfer rules used by the checker. `Γ` is the type environment, `S` holds root states and active loans, `E` is the current effect bound, and `K` is the expected type. `Γ; E; S ⊢ e ⇝ K; S'` checks a value expression and produces its successor store facts. `permit(S, p, action)` applies the overlap and lineage rules above. Check subexpressions by threading the resulting `S'` left to right. At a short-circuit or branch join apply the same reachable-state agreement as for ordinary branches.

| Form | Premises | Transfer |
| --- | --- | --- |
| Copy `p` | `p` initialized, copyable and `permit(S, p, read)` | Return the place type with `S` unchanged. |
| Move `p` | `p` is an initialized owned root, non-copyable and `permit(S, p, move)` | Return the place type, marking the root moved. |
| Borrow `p` | `p` initialized, admissible reference context and extent, `permit(S, p, loan)` | Add a loan for `p` with the designated mode. Exclusive additionally requires mutable `p`. |
| Call `f(args)` | Instantiate one resolved signature, arguments match it left to right, and declared effects of `f` are a subset of `E` | Use its declared result type. Keep direct argument loans through the containing statement or condition. |
| Exit `block` | A normal successor exists | End its loans, drop its initialized locals and discard their state entries. |

## 5. Effects, capabilities and contracts

An effect set is a subset of the closed vocabulary `alloc, io, time, random`. Omission denotes the empty set. Known primitive operations declare their required set. An ordinary body is accepted if for every operation and call the set it may perform is a subset of its function's declared set. This rule also applies in mutually recursive components using declared effects, and to both paths of an `if`. The declaration is an upper bound, not a promise of occurrence. Local memory mutation, potential trap, and potential divergence are tracked separately when needed by an optimizer. Even a function with an empty effect set may mutate uniquely borrowed storage or trap.

In addition to effect membership, external operations require trusted, opaque capabilities passed as ordinary typed arguments. Host capabilities cannot be forged, duplicated, acquired from global state, or created by pure Segel code. Derivation or subdivision, if provided by a host operation, preserves or narrows authority. Trusted platform signatures define each operation's type, effect, authority checks, and external behavior. In v0 only the trusted implementation of those signatures crosses the native boundary. There is no user raw C FFI, raw syscall, or unsafe pointer syntax. A build or runner may impose a stricter allowed effect set and host grants. Language-level capabilities constrain well-typed code under a correctly implemented runtime. Process isolation is required to execute untrusted native binaries.

`assert` evaluates its boolean normally and traps when false. A function contract has a restricted, total expression fragment consisting of boolean connectives, comparisons of compatible primitive values, parameter scalar reads, the length of an entry slice, literals, and the successful primitive return value `result` in postconditions. Contract operands must be copyable and initialized at the point specified. A postcondition can use entry scalar parameters as immutable values, but cannot refer to the post-call state of a borrowed parameter or its entry slice length. `result` is an ordinary identifier. In a non-unit postcondition, its implicit return-value binding shadows any parameter of the same name. Preconditions run after arguments are evaluated and before the function body. On successful return the result is evaluated, the postcondition checked, then scope exits run and the value is delivered. A false contract traps. A compiler may use the fact at points dominated by the successful check or where the fact was independently established. Checks may be removed only when successful for all executions reaching them. There is no unchecked assumption annotation.

## 6. Execution and observable behavior

The abstract evaluator reduces strict operands left to right. Source evaluation order applies to arguments, struct field expressions, enum payloads, array elements, conditions, assignments, and returns. `&&` and `||` stop after the first operand when its result determines the outcome. Blocks execute sequentially. A match evaluates its scrutinee once and runs one arm in a new scope. An `if` evaluates the boolean condition once and runs only the chosen branch. In a value conditional both arms supply one expression with the same primitive result type. The `else` arm is required. A `while` re-evaluates its condition before each iteration. Functions can recurse and may diverge. Array, struct, and variant creation produce only fully initialized objects on normal success.

Integer arithmetic takes operands of one concrete type and produces that type. `!`, `&&` and `||` take boolean operands and produce boolean results. Integer ordering takes integers of the same concrete type and equality takes matching integers or booleans, or fixed arrays of the same length over matching scalar types. Array equality compares logical elements in order and stops at the first mismatch. For width $w$, checked addition, subtraction, multiplication and negation use mathematical integers and trap when the result falls outside the declared type range. Signed division rounds toward zero. Division by zero and signed minimum divided by minus one trap. Remainder uses $a - \operatorname{trunc}(a/b)b$ and shares the same two exceptional inputs. The trusted pure intrinsic family `core::wrapping_add/sub/mul` reduces modulo $2^w$ and decodes in two's-complement for signed types. Buffer and host calls can return `Result` for recoverable failures. Every build mode preserves these behaviors. `core::abs` evaluates one signed integer operand and returns its magnitude in the same type. The signed minimum traps with arithmetic overflow at the call. `core::min` and `core::max` evaluate two same-typed integers once from left to right and return the lesser or greater value in that type.

The intrinsic signatures are `core::len(view: &[T]) -> usize`, `core::wrapping_add/sub/mul(a: I, b: I) -> I`, and `core::checked_cast::<D>(x: S) -> D`, where `I` is a concrete integer type, `S` and `D` are concrete numeric types and the destination must be named. For the read-only `len` operation only, an owned fixed array yields its static length, and an existing shared or exclusive view binding can be read under its active loan. `core::bit_and/bit_or/bit_xor(a: I, b: I) -> I` operate on the width-`w` encoding and reinterpret back to the same type. `core::shift_left(value: I, count: usize) -> I` shifts the bit representation with discarded high bits. `core::shift_right` has the same signature and zero-fills for unsigned values and sign-extends for signed ones. Either shift traps when `count >= w`. The slash-separated notation denotes distinct function names. Intrinsics here declare an empty external effect set.

**Floating point (core 30).** `f32` and `f64` are IEEE binary32 and binary64.
A suffix fixes the precision. Otherwise a float literal takes the expected
float type and defaults to `f64`. Convert decimal text directly to that
precision and reject overflow to infinity. Integer literals require an
integer type. Both operands of a float operation have the same type.

Round each `+`, `-`, `*`, `/` and `core::sqrt` independently to nearest,
ties to even, with gradual underflow. Division by zero and invalid operations
produce IEEE infinities or NaNs without trapping. Arithmetic, square root
and changes of precision produce NaNs with bits `0x7fc00000` or
`0x7ff8000000000000`. Unary negation toggles the sign bit and `core::abs`
clears it. Storage, calls, same-type casts and equal-width numeric bit
casts preserve all bits. Scalar comparisons treat both zeros as equal.
Only `!=` is true for unordered operands. Since core 34, fixed array and
copyable enum equality applies these rules recursively. Compare equal
tags and only their active payloads. Record payloads compare fields in
declaration order. A mismatched tag or unequal leaf ends the comparison.
Specialization preserves these rules. Use equal-width integer bit casts
for explicit representation comparisons. Direct record equality remains
unavailable. [ADR 028](decisions/028-aggregate-equality.md) defines the
1,024-node limit on numeric comparison expansion per function.

Numeric conversions to float use the destination precision and may round
to infinity. A conversion to integer truncates toward zero and traps with
`ConversionOutOfRange` at the cast for nonfinite inputs or a truncated
integer outside the destination range. A negative fraction above −1
therefore converts to unsigned zero. These rules apply to both `as` and
`core::checked_cast`.

An observable trace consists of ordered effectful host events including their public outcomes, and an eventual return value or classified language trap when applicable. The pure core is deterministic for a fixed initial state, and the hosted trace is deterministic given the same ordered host replies and advertised logical quotas. Exhausting physical resources, process signals, externally killed execution, or stack exhaustion are environmental termination outside language-trap equivalence. A language trap terminates execution at that point with no Segel unwinding or scope cleanup. Logical host charges, when the host advertises a deterministic allocation quota, are part of the host semantics. Removing a physical allocation must preserve its logical charge, failure and release observations, or prove they are unobservable. Benchmarks must distinguish those conditions. Equivalent compiled code yields the same ordered host events, return values, and first observable trap class and source site as the abstract evaluator, with the same termination or divergence where environmental limits do not intervene. A profile cannot loosen equivalence merely because an instruction or library replacement is faster.

The checked control representation may encode surface propagation as an expression with two successors. Given an operand of `Result<T,E>` and enclosing result `Result<U,E>`, evaluate the operand once. `Ok(v)` continues with `v : T`. `Err(e)` delivers the value `Err(e) : Result<U,E>` to the function's normal return path without evaluating any later operand or pending store. The return path checks the postcondition on the outgoing result before normal cleanup and transfer to the caller. Both arms use the same error type identity, and propagation performs no conversion or additional external effect. A trap in the operand still terminates at its original site.

| Terminal language trap | Trigger and attributed source site |
| --- | --- |
| `ArithmeticOverflow` | Result out of range for checked arithmetic, including signed minimum divided or remaindered by minus one, at the operator. |
| `DivisionByZero` | Zero integer divisor at `/` or `%`. |
| `ConversionOutOfRange` | Checked conversion to integer at the cast site. |
| `ShiftOutOfRange` | Count at least the width at the intrinsic call. |
| `IndexOutOfBounds` | Index outside the place's length at the indexing expression. |
| `AssertionFalse` | False assertion at the `assert` statement. |
| `PreconditionFalse`, `PostconditionFalse` | False contract at its declared clause. A diagnostic may also report the call location. |

## 7. Platform, safety obligations and conformance

### Hosted standard streams

The freestanding profile uses a nullary entry returning `i32` and supplies no stream authority. The first hosted profile targets x86-64 Linux and uses a trusted startup adapter. A project may list `"streams": ["stdin", "stdout"]`, or a single grant from that list. A hosted root `main` returns `i32`, declares `effects(io)`, and takes exactly one exclusive reference parameter for every listed stream. Input uses `&mut host::Reader` and output uses `&mut host::Writer`. Visibility still governs imports. The adapter maps return to an OS result and maps classified traps to abnormal termination. Integer functions and checked memory operations work without the stream provider.

The named stream parameters are opaque, call-scoped borrows of process-owned capabilities. Functions can forward a parameter by name to a compatible reference parameter. A function may borrow each stream once. Temporary stream loans last through the enclosing statement or condition expression, as for slice arguments. Loan and effect checking precede ABI erasure. The native profile binds each stream to exactly one inherited descriptor, stdin to descriptor 0 and stdout to descriptor 1. Creating, converting, storing or returning these capabilities requires a later owned-resource profile.

`host::read(input, bytes)` borrows `&mut [u8]` and writes the returned prefix, preserving the rest. Zero for a nonempty request denotes end of input. `host::write(output, bytes)` borrows `&[u8]` and reports the transferred prefix length. Both return `Result<usize, host::IoError>` and require `effects(io)`, as does a call to any function declaring that effect. An empty valid buffer succeeds with zero and performs no transfer. Partial progress is success. The provider maps interrupted operations, would-block and nonempty zero-progress writes, closed streams, and access denial to the `Interrupted`, `WouldBlock`, `Closed` and `Denied` variants. Other host errors use `Other`. A failing bounds check traps before the host observes a call. The provider performs no implicit retry, flush or close. The hosted stdout adapter configures SIGPIPE to allow a closed pipe to return a typed error. [Linux read](https://man7.org/linux/man-pages/man2/read.2.html), [Linux write](https://man7.org/linux/man-pages/man2/write.2.html), [Linux signal setup](https://man7.org/linux/man-pages/man2/sigaction.2.html).

Core format 9 encodes referential stream parameters, I/O effects and transfer operations. The independent evaluator takes a scripted provider and explicit grants for a hosted entry. Ordinary `eval` continues to evaluate scalar entries. File opening, stream acquisition from an opaque owning `Host`, and allocator-backed storage remain part of later profiles.

V0 defines one sequential execution context. It has no source threads, atomics, shared mutable state, asynchronous signals into Segel code, or concurrency ABI. The first concurrency extension must define scoped joining, admissible captures, memory visibility, ordered results, failures and channel authority before use. The selected direction is owned inputs and joined results with no shared mutable state by default. The sequential profile remains the conformance reference. Other staged topics include public reference returns, interprocedural lifetime relationships, safe split views, scratch arenas, packed handles and data stacks, a user-facing FFI boundary, and public ABI stabilization. Their later specifications require decisions and conformance additions.

The implementation must test type preservation and progress for a finite, well-typed core subset against an independent reference evaluator, with progress allowing termination, divergence, or specified trap. The design does not assert a mechanized proof. Minimum conformance includes rejection of alias conflicts, moves from borrowed places, region escape and capability fabrication, plus differential comparison of arithmetic, checks, drop accounting, host order, and coherent separate versus clean compilation. The accepted source grammar and trusted interface together define v0 conformance.
