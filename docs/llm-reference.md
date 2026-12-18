# Segel LLM reference

Compact reference for generating Segel source. The compiler checks these
forms through `crates/segel-frontend`. The [examples](../examples/) provide
complete programs.

Segel is a research prototype for x86-64 Linux. A freestanding executable
uses `fn main() -> i32`. Local projects can import public declarations and
declare standard stream grants. [Project overview](../README.md)

## 1. Minimal program

```segel
fn main() -> i32 = 42;
```

Expression body: `fn name(params) -> Type = expression;`. A braced function
can use `return value;` or end with a bare value expression, as in
`fn answer() -> i32 { 42 }`.

## 2. Lexical

- Comments: `// line comment` only. No block comments.
- Identifiers: `[A-Za-z_][A-Za-z0-9_]*`.
- Reserved: `_ fn pub enum let var if else while loop for in with free break continue return
  true false assert as match use struct noncopy mut requires ensures effects bool i8 i16
  i32 i64 isize u8 u16 u32 u64 usize f32 f64`.
- Integers use decimal digits, `0x` for hexadecimal, or `0b` for binary.
  Use underscores between digits and an adjacent suffix to fix the type,
  as in `12_000_000u32`, `0xffu8`, or `-0b1000_0000i8`.

## 3. Types

```segel
i8 i16 i32 i64 isize u8 u16 u32 u64 usize f32 f64 bool
()                            // unit
[T; N]                        // fixed array, N an unsuffixed integer literal
[T; _]                        // fixed array, inferred length
[T]                           // slice, only as &[T] or &mut [T] parameter
Result<T, E>                  // prelude, two type args
Option<T>                     // prelude, one type arg
```

Nominal enums:

```segel
enum DecodeError { Truncated, BadTag }
```

Variants can carry a scalar, a struct, or another enum. For example,
`Result<Option<Record>, DecodeError>` works in native code.
An enum with a non-copyable payload moves as a whole. A matching arm
or `?` can transfer its active payload. Enum values work as struct fields.
Copyable enums also work as fixed-array and slice elements.

## 4. Functions

Signature and body:

```segel
fn main() -> i32 { ... }
fn square(value: i32) -> i32 = value * value;
fn read(bytes: &[u8], index: usize) -> Result<u32, DecodeError> { ... }
```

Parameters: `name: Type`. Shared slice: `&[T]`. Exclusive slice: `&mut [T]`.
Contracts:

```segel
fn clamp(a: i8) -> i8 requires(a >= -10) ensures(result >= a) = a + 1;
```

`result` names the returned value in `ensures`. `requires`/`ensures` use a
restricted total scalar fragment (parameters, literals, comparisons,
`result`).

## 5. Bindings and assignment

```segel
let x = 5;                  // immutable, inferred
var x = 5;                  // mutable
let x: i32 = 5;             // explicit type
let a = [1, 2, 3], b = [4]; // grouped declarations (sequential)
var counts = [0u32; 4];       // repeat initializer
let samples: [usize; _] = [0, 3, 1, 1, 0, 2]; // inferred length
x += 1;                     // compound assignment: += -= *= /= %= &= |= ^= <<= >>=
```

Each initializer runs once. A failing initializer skips later declarations
in the group. An immutable primitive can be refined under the same name,
for example `let distance = core::abs(distance);`. The initializer uses the
previous value.

Use `var n = x;` for a mutable local. Use `n += 1;` to increment it.
`let mut n = x;` is equivalent to `var n = x;`.
Use `return expression;` to exit early, or put the result expression last
in the function body.

At module scope, `pub const FRAME_BYTES: usize = 64 * 32 * 4;` defines a
checked scalar constant. Use `use layout::FRAME_BYTES;` to import it
from another module and `var frame = [0u8; FRAME_BYTES];` for fixed-size
storage. Constant expressions can reference other visible constants.

## 6. Control flow

```segel
if cond { ... } else { ... }
if cond { ... } else if other { ... } // chained braced branches
let n = if x < 0 { 0 } else { x };  // one primitive expression per arm
fn magnitude(x: i32) -> i32 { if x < 0 { -x } else { x } } // final conditional value
if cond return value;       // single-transfer guard without else
if cond break;
if cond continue;
while cond { ... }           // while true is equivalent to loop
loop { ... }                // repeat until break, return, or a trap
for (i in 0..10) { ... }    // range; lo then hi evaluated once
for _ in 0..10 { ... }      // discard the index
for (value in view) { ... }   // shared iteration over array/slice
for (&mut item in view) { ... } // exclusive per-element iteration
break;
continue;
assert(cond);
```

Empty/reversed ranges do nothing. `break`/`continue` only in the innermost loop.
Parentheses around an `if` condition are optional. Parenthesize a struct
literal in a condition so its braces don’t delimit the branch.
A `loop` without a `break` targeting it needs no fallback return.

## 7. Arrays and slices

```segel
let data: [u8; _] = [7, 52, 18];
let header = b"SG\0\x01";    // inferred [u8; 4]
let marker = b'#';          // a single u8, equal to 35u8
data[0]                     // checked indexing
data.len                    // static length
&data                       // explicit borrow of named local array
&mut data
consume(b"SG\0\x01");      // byte literal passed to a shared &[u8] argument
consume(&data[0..2]);       // checked half-open range at a slice argument
consume(&view[..used]);     // reborrow the prefix of a slice parameter
consume(&view[used..]);     // reborrow the suffix up to view.len
counts[sample] += 1;        // compound element assignment
counts == expected          // structural equality (same shape, scalars)
```

Fixed local arrays live on the stack, with a 64 KiB limit per function. Slice
parameters borrow named local arrays explicitly at the call site. Ranged
borrows check `start <= end <= length` and retain the source root's loan.
`data.len()` is also accepted for a named array or slice.
Use `with &mut data[start..] as window { ... }` to check and name a view
once for a block. Use `&` for a shared window. An exclusive window suspends
access to `data`, and a shared window suspends writes to `data`.
A `let window = &data[start..];` or `let window = &mut data[start..];`
binding keeps the loan until the enclosing block ends.
A final `with` block can return its last expression without a semicolon.
Use `with core::split_at_mut(&mut data, at) as (left, right) { ... }` for
simultaneous disjoint mutable views. Forward `left` and `right` by name.
[Disjoint views example](../examples/split-buffer.sg)

## 8. Enums, matching, and `?`

Constructors (contextual, leading dot; type inferred from context):

```segel
.Err(.Truncated)
.Ok(value)
.Ok(bytes[index] as u32)
.Err(error)                 // nullary parens optional
```

Match must be exhaustive. In a value match the expression arms supply
the result:

```segel
return match (decode(bytes)) {
    .Ok(0) => 0,
    .Ok(value) => value,
    .Err(error) => match (error) {
        .Truncated => 65536,
        .BadTag => 65537,
    },
};
```

An integer or boolean payload literal covers just that value. Use a
binding, `_` payload, or a final wildcard arm to cover the remaining values.
Match an integer or boolean directly with literals of its type. For
example, `match mode { 0 => idle(), 1 => run(), _ => 1 }` evaluates
`mode` once and calls only the selected arm. Parentheses around the match
input are optional.

Value form (expression arms) and statement-block arms are both supported; the
token after the first `=>` distinguishes them.

`?` propagation: `read(bytes, 0)?` unwraps `Ok` or returns the `Err` through the
enclosing function (same error type). No error conversion or catch.

## 9. Casts and intrinsics

```segel
bytes[index] as u32                 // checked cast
core::trunc_cast::<u8>(wide)        // keep eight low bits of a wider integer
core::bit_cast::<i16>(word)         // reinterpret the sixteen bits of a u16
core::wrapping_add(hash, i)         // wrapping arithmetic intrinsic
core::len(data)                   // length query
```

`as` is a checked conversion between concrete integer types; range failure
traps at the cast site.

Typed local initializers, plain assignments, scalar arguments, and returns
accept lossless widening, as in `let value: i32 = word;` for an `i16`
word. Use explicit casts for narrowing or same-width changes.
Comparisons can widen to the wider operand's type when the entire
narrower range fits. For example, a `u32` offset can be compared directly
with a `usize` length. Arithmetic inside either operand uses its own width.
Bitwise operands can losslessly widen to the selected result type. An
expected integer type also supplies the width of a left shift. For example,
`let word: u16 = (high << 8) | low;` works with two `u8` inputs. A left
shift without a wider context uses its operand width. Right shifts and
arithmetic keep their existing operand rules.

### Floating point

Use `let x: f32 = 1.5;`, `2f32` or `3.2e1`. Unsuffixed floating literals
default to `f64` without a type context. Use `0.0` for float zero.
Arithmetic and comparisons require matching precisions. Use `x as f64`
to widen. `core::sqrt(x)` and `core::abs(x)` keep the input precision.
Division by zero can produce infinity or NaN. A cast to integer truncates
toward zero and traps on NaN, infinity or an out-of-range result.
`core::bit_cast::<u32>(x)` exposes the exact bits of an `f32`.
Signed zeros compare equal. A NaN compares unequal even to itself.
Arrays and copyable enum payloads follow the same rules.
[Geometry](../examples/float-geometry.sg) · [Equality](../examples/float-equality.sg)

### Binary32 math

Add `math.sg` to the manifest and import the functions and types used.
`classify(x)` returns `.Zero`, `.Subnormal`, `.Normal`, `.Infinite` or `.Nan`.
`finite(x)` includes subnormals. `trunc`, `floor`, `ceil` and `round` preserve
infinities and NaN encodings. Round resolves halfway cases away from zero.
`clamp(x, low, high)` requires ordered bounds. `lerp(a, b, t)` interpolates
finite endpoints and requires a fraction from zero through one inclusive.

```segel
let m = Affine2::<f32> { xx: 1.0, xy: 0.0, tx: 3.0, yx: 0.0, yy: 1.0, ty: 4.0 };
let p = Vec2::<f32> { x: 1.0, y: 2.0 };
let q = m.transform(p);
assert(distance_squared(p, q) == 25.0);
```

The two rows multiply the column `(x, y, 1)`. Arithmetic uses separate
binary32 operations, so large squared distances may overflow.
[Examples and numerical edge cases](../stdlib/examples/math.sg).

### Generic functions

```segel
fn identity<T>(x: T) -> T = x;
fn first<T: copy>(items: &[T]) -> T = items[0];
fn main() -> i32 {
    let items: [i32; 2] = [42, 0];
    return first::<i32>(&items).identity::<i32>();
}
```

Always supply the type arguments at the call. An unconstrained parameter
can move once. Add `T: copy` to read from slices or use a value twice.
Check the length before calling `first` on untrusted input. Import
`use storage::reserve;` from [storage](../stdlib/storage.sg) to grow a
boxed slice while retaining the original owner on failure. Pass the
initialized count and requested capacity in elements.

Session `context` and `replace_body` accept the declaration name of an
instantiated function. Context identifies the instance used for callee
information. A body edit updates every specialization atomically. Use
`symbols` to select the concrete name for `test_ir` or backend selection.
Uninstantiated declarations require source edits.

### Generic records, enums and vectors

```segel
struct Cell<T> { item: T }
enum Search<T> { Found(T), Missing }

fn main() -> i32 {
    let found: Search<Cell<i32>> = .Found(Cell::<i32> { item: 42 });
    return match found { .Found(c) => c.item, .Missing => 0 };
}
```

Include [vector.sg](../stdlib/vector.sg) as module `vector`. Import
`try_vector` to create a vector with an initial capacity in elements.
`try_vector::<i32>(4)` returns `Option<Vector<i32>>`. Match `.Some(initial)`
and move into `var values = initial;`, or handle `.None` on failure.
For existing storage, import
`Vector`, `vector`, `push` and `extend` individually as needed. Within
`with core::box<[i32]>(4) as data`, use the following pattern.

```segel
var values = vector::<i32>(data);
values.push::<i32>(42);
if values.failed { return -1; }
let items = &values;
return items[0];
```

`push` and `extend` declare `mut self`. A standalone `values.push::<i32>(42);`
updates the named mutable local. In an expression, the call consumes the
owner and returns its replacement. Declare your own updating method with
`fn add(mut self: i32, n: i32) -> i32 = self + n;`. The first parameter
and result must have the same value type.

`values.len()` and `values.used` count elements. `values.capacity` counts
allocated slots. Borrow the prefix in a scope that ends before resizing.
Import each operation you use from `vector`.

```segel
with &values as items {
    if items.last::<i32>() == .None { return -1; }
    for (x in items) { assert(x > 0); }
}
with &mut values as items { items[0] = 41; }
values.insert::<i32>(1, 42);
if values.failed { return -1; }
let removed = values.pop::<i32>();
assert(removed.value == .Some(42));
values = core::take_field(removed.items);
```

| Operation | Behavior |
| --- | --- |
| `items[i]`, `items.get::<T>(i)`, `first`, `last` | Indexing traps outside the view. Queries return `Option<T>`. |
| `reserve`, `push`, `extend` | Reserve an additional count, append one value, or append a slice. |
| `insert`, `replace`, `splice` | Insert at a gap, replace an element, or replace a half-open range with a slice. |
| `remove`, `pop` | Consume the owner and return a `Removal<T>` containing `items` and optional `value`. |
| `truncate`, `clear` | Shorten to at most the requested length or zero. Keep capacity. |

Invalid positions and allocation failures preserve the contents, length
and capacity and set `failed`. A successful update resets it.
[Collection exercise](../stdlib/examples/collection.sg) · [Event vector](../stdlib/examples/vector.sg)

### Keeping two owned versions

Import `history`, `record`, `toggle` and `forget` from the
[history module](../stdlib/history.sg). Both `first` and `next` move.

```segel
var log = history::<String>(first);
log.record::<String>(next);
log.toggle::<String>();
with &log.current as text { assert(text.len == log.current.len()); }
log.forget::<String>();
```

Toggle again before forgetting to redo. Forgetting releases the saved
owner. The [full example](../stdlib/examples/history.sg) also stores
vectors and recovers from allocation failure.

## 10. Current limitations

- External packages and grouped imports
- Unicode string literals, grapheme segmentation
- Stored references, returned references, general lifetimes, generic argument inference
- Concurrency, owned file capabilities, FFI, user destructors
- Temporary array-literal borrows and vectors of affine elements

### Hosted stream projects

A `.sgproject` manifest can list `"streams": ["stdin", "stdout"]`. The root
`main` takes one `&mut host::Reader` or `&mut host::Writer` per listed grant
and declares `effects(io)`. Forward the parameter by name.
`host::read(input, &mut bytes)` and `host::write(output, &bytes[lo..hi])`
return `Result<usize, host::IoError>`. Process partial transfers using the
returned count. For a nonempty read, zero means EOF. The trusted error
variants are `.Denied`, `.Interrupted`, `.WouldBlock`, `.Closed` and `.Other`.
Any function that performs I/O or calls an effectful helper needs
`effects(io)`. Use `segel build` to run with inherited OS streams.

For fixed-size records, add [the stream module](../stdlib/stream.sg) to
the manifest. `read_up_to(input, &mut bytes)` returns the count at EOF
or when the buffer is full. `write_all(output, &bytes)` completes
partial writes. Both retry interruptions.
[Stream example](../examples/stream-project/main.sg)

To batch fixed-size records, add [the records module](../stdlib/records.sg).
`read_records(input, &mut buffer, width)` fills the largest whole-record
prefix of caller storage. Process `batch.records` records before checking
`record_stop(batch)` for `.Filled`, `.Eof`, or `.Error(error)`.
`batch.trailing` counts incomplete record bytes after that prefix.
`record_boundary(batch)` separates clean `.Eof` from `.Truncated`.
Match both outcomes when a partial final record is an error.
`width` must be nonzero and fit in the buffer.
`write_records(output, &encoded, width, batch.records)` from the stream
module checks and writes the complete encoded prefix. It uses the same
partial-transfer behavior as `write_all`.

### Owned and borrowed UTF-8 strings

Include `string`, `utf8` and `vector` as in the [manifest](../stdlib/string.sgproject).
Import each operation from `string`. `from_utf8(bytes)` validates and
copies a borrowed slice, returning `Result<String, StringError>`. To
adopt an existing vector without copying, match `finish_utf8(buffer)`.
The result is `Result<String, Vector<u8>>`. The error retains your bytes.

```segel
var s = initial;
s.append_utf8(b"OK");
if s.error != .None { return -1; }
s.push_scalar(0x1f642);
if s.error != .None { return -1; }
with &s as text {
    assert(text.len == s.len());
}
```

`text` has type `&String`. Pass it to a function taking `&String` or
`&[u8]`. `text.len` counts bytes. `s.scalars` is cached and
`text.scalar_count()` scans the loan. Both count Unicode scalars, so
a base letter and a combining mark count separately. Iterate bytes with
`for (byte in text)` or advance by `utf8::decode`'s next offset.

Check `text.valid_range(i, j)` before binding `let part: &String = &text[i..j];`.
Invalid boundaries trap. Omitting the annotation gives a raw byte slice.
`text.find(needle)` returns an optional byte offset and `text.compare(other)`
orders UTF-8 lexicographically. Both arguments are named text loans.
`part.parse_i64()` accepts ASCII decimal with an optional leading sign,
returning `Result<i64, NumberError>` with `.Empty`, `.Invalid` or `.Overflow`.

End the loan before editing. Use `s.append_text(other)`, `s.append_i64(n)`,
`s.insert_utf8(i, bytes)`, `s.delete(i, j)` or `s.replace_utf8(i, j, bytes)`.
Errors set `s.error` to `.Some(.Range)`, `.Some(.Boundary)`, `.Some(.Invalid)`
or `.Some(.Allocation)` and preserve the contents. Successful updates reset
it to `.None`. See the [editing example](../stdlib/examples/borrowed-text.sg).
A sealed record
can be read outside its module, but only its module can construct it,
write fields or take an exclusive field loan. See the
[string example](../stdlib/examples/string.sg).

### UTF-8 on borrowed bytes

`decode(bytes, offset)` reads one Unicode scalar value and returns its
numeric value and the byte offset of the next scalar. `count(bytes)`
validates the whole slice and counts scalar values. Both functions borrow
the input and use fixed-size local storage. Their error variants distinguish an end offset,
an out-of-range offset, invalid UTF-8, and an incomplete final sequence.
[UTF-8 module](../stdlib/utf8.sg) · [RFC 3629 byte grammar](https://www.rfc-editor.org/rfc/rfc3629.html#section-4)

`previous(bytes, end)` decodes the scalar ending at byte offset `end`
and returns its numeric value and start offset. It inspects up to four
bytes before `end`. `encode(buffer, offset, value)` writes one Unicode
scalar into a caller buffer and returns the next byte offset. It checks
the offset, scalar value, and capacity before writing.

`complete_prefix(bytes)` returns `byte_len` and `scalars` for the
validated prefix. An incomplete final scalar remains in the unconsumed
suffix. Malformed sequences return `.Err(.Invalid)`.

`text::replace(buffer, used, start, end, replacement)` edits the initialized
prefix of a caller-owned byte buffer. It replaces a half-open range at
Unicode scalar boundaries and returns the new byte length. Pass an empty
range to insert, or an empty replacement to delete. It validates both
inputs and checks capacity before changing the buffer. The operation scans
the text and shifts the affected suffix using fixed-size scratch storage.
[Bounded text buffer example](../stdlib/text-buffer.sgproject)

The stdin validator carries up to three trailing bytes between reads in a
1,024-byte window. It exits with status 0 for valid input, 1 for malformed
input, 2 for an incomplete final scalar, and 3 for an I/O failure.

```sh
segel build stdlib/utf8-check.sgproject -o /tmp/segel-utf8-check
printf 'Segel ✓\n' | /tmp/segel-utf8-check
python3 stdlib/examples/verify_utf8.py target/release/segel
```

## 11. Validation

```sh
cargo build --release --locked -p segel
target/release/segel check file.sg
target/release/segel eval file.sg      # prints main's i32 result
target/release/segel build file.sg -o /tmp/prog
```

`check --json` emits structured diagnostics keyed to source spans.


### Binary operations

Use `let tag: u8 = core::extract_bits(word, 12, 4);` for a four-bit
field in a wider unsigned word. The field width must fit the result's
nonnegative range. `core::insert_bits(word, tag, 12, 4)` replaces the
field with the low four bits of a losslessly widenable value. Offset
and width are literals and must fit the base word.

Use `core::rotate_left(word, count)` and `core::rotate_right(word, count)`
with a `usize` count, `core::pop_count(word)` for population count, and
`core::saturating_add` or `core::saturating_sub` for clamped arithmetic.
These calls are also available in scalar construction fragments.

Saturating arithmetic clamps at the integer type's bounds. A signed
saturating subtraction can return a negative value. To floor at zero
when subtracting 500 from a known nonnegative `i32`, check
`if (value < 500) { return 0; }` before `return value - 500;`.

`core::abs(value)` returns the magnitude in the same signed integer
type. It evaluates the operand once and traps at the signed minimum.
`core::min(a, b)` and `core::max(a, b)` select between same-typed
integer values. Both operands run once in left-to-right order.

### Copyable structs

```segel
struct Counter { amount: u32, seen: bool }

fn add(row: Counter, amount: u32) -> Counter {
    var result_row = row;
    result_row.amount += amount;
    result_row.seen = true;
    return result_row;
}
```

Provide every field once. Initializers run in written order. Copyable structs can contain nested structs, be passed by value and form array or slice element types. A projected write needs mutable storage. `data[index].amount` checks the index under the same rules as other array accesses.

Use `struct noncopy` for a value that must move at assignment, call, or
return. A struct inherits this behavior from any non-copyable field.
Read a copyable descendant such as `entry.handle.id`, or move the whole
entry to transfer the handle. Taking the affine field out on its own is
currently unsupported.

### Local projects

For a multi-module program, create a `.sgproject` JSON manifest with format 1, a root module name, and module entries with logical names and relative `.sg` paths. Put `use decoder::decode;` before declarations and mark the function in the defining module `pub`. Import a public struct or enum by its name in the same way. Use `segel check`, `eval` or `build` on the manifest. [Packet project](../examples/packet-project/project.sgproject).

### Reading and writing byte buffers

Endian loads take their type from context, as in
`let word: i32 = core::load_le(bytes, offset);`. Use
`core::load_be::<u16>(bytes, offset)` to specify a type directly.
`core::store_le(bytes, offset, word);` uses the type of `word`.
Choose a signed or unsigned 16-, 32-, or 64-bit integer. Signed
words use two's-complement bits. Offsets are `usize`. An out-of-bounds
store traps before evaluating its value. [Byte buffer example](../examples/byte-buffer.sg).

`with core::alloc<T>(count) as buffer { ... }` opens a scoped mutable view
of zero-initialized integers, booleans, copyable structs, or copyable
enums. An enum starts in its first variant with a zeroed payload if present
(`Option<u32>` starts at `.Some(0)`). For an explicit value, use
`with core::alloc<Option<u32>>(count, .None) as entries { ... }`.
The initializer runs once after a successful allocation. Omitting
`<T>` selects `u8`. The count is in elements. The default per-buffer
limit is 1 MiB, including padding. Reborrow with `&*buffer` or
`&mut *buffer`. Normal scope exits and `free(buffer)` release it.
Add `else { ... }` after the allocation body to handle a size-limit or
allocator failure. The buffer name is only in scope in the success body.
A `.sgproject` can set `"heap_budget": 65536` to cap total live
allocation bytes across calls. Scope exits and `free` return bytes to
the budget.
[Typed scratch example](../examples/typed-scratch.sg).

Use `with core::box<T>(initial) as owner { ... }` for one initialized
copyable value whose ownership can move out of the block. Integers,
booleans, and copyable structs and enums are supported. The
initializer runs before allocation. Add `else { ... }` to handle failure.
Move a `Box<T>` into a local, return it, or pass it directly to an owning
parameter. Unmoved owners are released on normal exits. Use
`core::drop_box(owner);` for early release.
`with core::open_box(owner) as cell { ... }` consumes the owner and exposes
its contents through a mutable length-one slice.
`with &owner as cell { ... }` lends shared access. Use `&mut owner`
with a mutable owner binding for exclusive access. Named `let` loans
last to the end of the enclosing block. Move, drop, or replace the owner
after the loan ends.
[Owner transfer example](../examples/box.sg).

For a runtime-sized zeroed buffer, use
`with core::box<[u8]>(count) as owner { ... } else { ... }`.
Its type is `Box<[u8]>`. The view obtained from `&owner`, `&mut owner`,
or `core::open_box(owner)` has `count` elements. Growth can allocate a
larger owner, copy the old elements and return the replacement. On
failure, return the original owner. Both allocations are charged while
they overlap, plus eight bytes per owning slice.
[Fallible reserve example](../examples/owned-buffer.sg).

Use `Option<Box<T>>` for optional ownership. Use `Result<Box<[u8]>, E>`
for fallible creation and `Result<Box<[u8]>, Box<[u8]>>` when growth
must return the original allocation on failure. Match to bind the active
owner, or propagate using `?`. Ignoring an owning payload drops it.
Variants may own other variants and structs containing multiple
allocations. See [nested error propagation](../examples/nested-ownership.sg).

A struct can combine owners with ordinary metadata, e.g.
`struct Buffer { bytes: Box<[u8]>, used: usize }`. Owning fields can take
call results directly. Move the whole struct. Read or update
copyable fields such as `buffer.used`. Scope exit, replacement and
`core::drop_box(buffer)` release nested owners in reverse field order.

Use `let old = core::replace_field(buffer.bytes, next);` to keep the other
fields and recover the previous owner. The local must be writable and free
of loans. The replacement evaluates first. Update associated metadata
before reuse. A sealed record reserves this operation for its own module.

Use `with &mut buffer.bytes as data { data[0] = 42; }` or
`let data = &buffer.bytes;` for a boxed field. Separate fields can be
borrowed together. Bind the slice before passing it to a function.
The root cannot move until all its views expire.

Declare a method with a regular typed first parameter, e.g.
`fn advance(self: Counter, times: i32) -> Counter`.
`counter().advance(2).read()` calls `read(advance(counter(), 2))`.
Import the functions you use. There is no automatic borrowing. The
`.len()` intrinsic keeps its array and slice meaning. If a later argument
or field exits through `?`, earlier owning results are released.

## Shared IR testing

In a persistent session, body edits reuse checked signatures and existing
type layouts in the current revision. A successful transaction reports
`rechecked_functions`. The session refreshes already initialized interpreters
after publishing the edit. Changes to interfaces or the introduction of a
new `Option` or `Result` type application trigger a full project check.

Inspect a checked scalar function with
`segel emit-ir --function=helper --json --opt file.sg`. The optimized report
counts folded constants, redundant guards and proven bounds checks removed.
`address.proven` marks an access the IR verifier can independently prove
is in range, using a fixed allocation or a matching view-length guard.
The focused JSON view includes the names and signatures of direct callees.

Run a JSON batch with `segel test-ir file.sg`. Each case has positional
`args` in declaration order. Use JSON integers, booleans, and `null` for
unit. Float arguments and results use unsigned IEEE bit patterns, such as
`2147483648` for negative zero in `f32`. The signature determines the exact input widths. A file containing only
`fn double(x: i32) -> i32 = x + x;` supports this request.

```json
{
  "function": "double",
  "optimized": true,
  "cases": [
    {
      "args": [21],
      "expect": {"status": "return", "value": {"type": "i32", "value": 42}}
    }
  ]
}
```

The reply contains `passed`, a structured `result` per case, and `matched`
where the request specifies an expectation. Trap results use
`{"status":"trap","value":{"kind":"division_by_zero","span":{"start":0,"end":1}}}`
with the actual byte offsets of the failing operator. Out-of-fuel,
call-depth, memory-limit, and invalid-invocation results have distinct status
codes. Each call gets a fresh execution budget.

Use `"limits":{"fuel":1000,"max_depth":16,"memory_bytes":65536}`
to set per-call budgets for a batch. Omitted fields keep the defaults of
1,000,000 fuel, 256 call frames, and 64 MiB of memory. A CLI request can
lower those defaults. The reply includes the applied limits when requested.

Add `"observe":{"trace_limit":16,"coverage":true,"locals_on_failure":true}`
to the batch to request observations per case. The trace retains the last
16 block-entry, call, return and failure events, with function, block and
instruction positions from `emit-ir`. Coverage counts block visits, and
the failure frame lists initialized local slots by IR slot number. A
failure can also include the source byte span in the ordinary result. The
trace limit accepts up to 256 events. Coverage and failure snapshots are
bounded and mark truncated output when they reach their limits.

For a persistent session, add `"protocol":1,"op":"test_ir","version":N` to
the batch object. The session reuses the interpreter while the checked revision
stays current. Body edits, including changes in byte length, preserve
function identities and refresh only changed interpreter functions. Source
positions in moved bodies are adjusted for the new revision. Interface edits
and new type layouts use the full checker. The shared profile supports
scalar and struct parameters and results, fixed arrays and slices of those
types, and endian word access. Supply structs as JSON objects keyed by field
name, for example `{"value":-42,"flag":false}`. Use another object for a
nested struct field and a variant object for an enum field. Struct results have status `return_aggregate` and a
value with the struct `name` and typed `fields`. Mutable slices of structs
return one field object for every element in the snapshot.

Pass enums as objects such as `{"variant":"Ok","payload":42}` or
`{"variant":"None"}`. A nested enum payload is another variant object.
Struct payloads use named fields. Enum results use
`{"status":"return_variant","value":{"name":"Result","variant":"Ok","payload":{"type":"i32","value":42}}}`.
For a slice of copyable enums, use an array of variant objects. Mutable
slice results use the same variant object with typed scalar payloads.

Use JSON arrays for slice arguments. A byte slice also accepts
`{"hex":"112a"}`, where each pair of hex digits denotes one byte. Mutable
arguments return a `mutated` array with argument positions and typed values,
including writes preceding a trap. A case can check these values with
`"expect_mutated":[{"argument":0,"values":[{"type":"u8","value":43}]}]`.
For a hosted test batch, pass `"stdin"` and `"stdout"` in the declared
argument positions. A case with
`"host":{"input":[97,122,255],"chunk":2}` supplies three bytes and limits
each transfer to two. Set `"stdout_closed":true` inside `host` to simulate
a closed output. Compare captured bytes using `"expect_stdout":[65,90,255]`.
The reply reports the output, consumed input, and transfer calls. Each case
gets a fresh simulation with input and output limits of 4,096 bytes.
The IR interpreter supports scoped allocations and enum payloads, including affine variants.
