# YSA Language Reference

This document is the authoritative pre-1.0 language contract. Other documents
describe rationale, implementation architecture, or proposals. When they
conflict with this reference, this reference wins. A rule marked **planned** is
not part of the accepted language yet and must not be silently approximated by
the compiler.

YSA is defined for the native targets in the
[platform support matrix](../README.md#platform-support). Version 0 may change
source and ABI rules without compatibility support.

## Source, declarations, and modules

Source is UTF-8. Comments begin with `;` and continue to the end of the line.
Each statement ends at a new line or at the `}` that closes its block, so
`{ return 0 }` is one statement and `{ log() return 0 }` is an error; there is
no statement separator to write instead.

A string literal is UTF-8 text between `"` quotes. It accepts the escapes
`\\`, `\"`, `\n`, `\r`, `\t`, `\0`, `\xNN` with two hexadecimal digits from
`00` to `7F`, and `\u{N}` with one to six hexadecimal digits naming a Unicode
scalar value, so `"\x1b[1m"` starts a terminal escape and `"\u{1F600}"` is one
four-byte character. `\x80` and above are located errors, because a single
such byte is not UTF-8 text; write the character or its `\u{...}` scalar. The
formatter prints ASCII control characters other than the named escapes as
`\xNN`.

Declarations are name-first:

```ysa
constant :: 1
variable := 1
typed : i32 = 1
Point :: struct { x: i32, y: i32 }
main :: proc() i32 { return 0 }
```

`::` creates a non-reassignable binding. `:=` creates a reassignable inferred
binding. `: T :` creates a typed non-reassignable binding, `: T =` creates a
typed reassignable binding, and `: mut T =` additionally permits mutation of
owned subobjects.

A module-level binding is a constant: `name :: value` or `name : T : value`.
Its value must be known at compile time, and `name : T = value` at module
level is rejected because module declarations are never reassigned. The
declared type contextualizes the value as it does for a local, so
`MASK : u8 : 0xF0` is a `u8` and `TABLE : [3]u32 : [1, 2, 3]` is an array of
`u32`. An array, struct, tag, or option constant has no runtime storage of its
own: each runtime use reads a copy of its value. A constant whose value has no
runtime form, such as a type, is a located error when read at runtime. An array whose elements are all untyped
numbers has no runtime type, so `TABLE :: [1, 2, 3]`, or the same binding in a
procedure, is a located error that asks for a declared element type.

A constant whose value is a type is a type alias, at module level or in a
procedure body: after `T :: i32` and `P :: Point`, the body can write
`x : T = 1`, `P.{ x: 1, y: 2 }`, `[]T`, or `@sizeOf(T)`. A struct type cannot
be declared inside a runtime procedure, because a runtime body gives it no
identity: `Pair :: struct { ... }` there is a located error. Declare it at
module level, or return it from a `comptime proc`, whose body may declare
local struct types.

Names that begin with `@` are builtins. The set is fixed: an unknown `@name` is
a compile error that names the closest builtin, and a builtin is always called
with parentheses. The top level of a module holds declarations, `test` bodies,
and three directives: `@export`, `@globalAsm`, and `@link`. Any other builtin
call at the top level is rejected.

Every file is a module. Imports are explicit and use only `@import`:

```ysa
local :: @import("./local.ysa")
math :: @import("math")
std :: @import("std")
```

The compiler provides one target-specific source module:

```ysa
builtin :: @import("builtin")
```

`builtin.target` is a compile-time `TargetInfo` value. Its `kind`, `arch`,
`os`, and `triple` fields describe the selected compilation target. `kind`,
`arch`, and `os` are typed tags, so target selection uses ordinary exhaustive
matching. The module is generated from the requested target and is never read
from the host file system.

Relative imports must begin with `.` and end in `.ysa`. A bare identifier names
a dependency declared in `build.ysa`, or the project's own library by its package
name; any other identifier is reported as an unknown package. Declaring a
dependency never imports it.

Every source file is exactly one module, however it is reached. A file is the
same module whether it is the compiled root, a package imported by name, or the
target of a relative import from anywhere, so its types are the same types on
every path. Files of the standard library are named `std:/<path>` and files in a
package's library directory `package:<alias>/<path>`; these names appear in
diagnostics and generated symbols and do not depend on where the files are
installed. When directories nest, the innermost library directory names a file.

Every procedure in the program's own files is type-checked, whether or not
anything calls it. A procedure with compile-time parameters, and a member of a
generated struct, is checked for each use, because its types depend on the use.
Procedures in the standard library and in packages are checked where the
program reaches them. Only procedures reachable from `main`, an export, or the
selected test are compiled.

Declarations are private to their defining module by default. Prefix a
declaration with `pub` to export it through an imported module value. The same
rule applies to nested declarations; private declarations are excluded from
member completion and cross-module use produces a located diagnostic suggesting
`pub`.

`pub` only selects what a module exports through its module value. It is not an
access-control or safety boundary. Struct fields have no visibility: every field
is readable and writable wherever the value is. Import paths are unrestricted: a
relative import may name any `.ysa` file, including another package's or the
standard library's internal files. Invariants are kept with types, constructors,
and `@assert`, not by hiding fields or modules.

## Names and scopes

Shadowing is a language error. A declaration or binding cannot hide an enclosing name or reuse a name in its current scope.
This rule always applies, including in build scripts, dependencies, unused procedures, unselected tests, and inactive branches.
Generic definitions receive the check before specialization. No build setting can disable it.

Module and container declarations are visible throughout their scope, including before their source position.
Procedure parameters, local bindings, loop captures, match patterns, and catch captures all participate.
Parameter names in procedure types and protocol signatures also participate.
Declarations cannot reuse primitive type names, such as `u8`, `usize`, or `bool`.
A local initializer uses the surrounding scope before its new binding becomes visible.

Each procedure, test, loop body, match arm, `defer` or `errdefer` body, and `catch` body has a separate scope.
Names can repeat in sibling scopes. Instance fields and tag variants require qualified access and do not introduce unqualified names.
Loop labels use a separate namespace but cannot hide another enclosing loop label.
Procedure, test, and `catch` boundaries start a new label scope.
Assignment updates an existing binding and does not declare a new name.
Diagnostics highlight the new declaration. For a source declaration, they also identify the original declaration's line and column in the same file.
Primitive type names have no source declaration to identify.

A type name must name a primitive type, a visible declaration, or a local constant whose value is a type.
A name that names none of these is an error where it is written: in a procedure's parameter or return type, in a binding's type, or in a field's type.
The check applies to procedures that nothing calls. A generic procedure's types are checked when it is specialized.

```ysa
limit :: 10
main :: proc() void {
    limit :: 20 ; Error: shadows the module declaration.
}
```

## Evaluation order

Expressions evaluate left to right. This includes call arguments, binary
operands, indexing operands, struct fields in source order, and allocation
arguments. A place expression is resolved before the value assigned to it is
evaluated.

Only the selected `match` arm executes. `orelse` evaluates its right operand
only for `None`. `catch` evaluates its block only for an error.

`and` and `or` are the logical operators. Both operands must be `bool`; any other
type is a located error, so `value and x` with an integer `value` must be written
`value != 0 and x`. The left operand is evaluated first. The right operand is
evaluated only when the left operand does not decide the result: `false and _`
is `false` and `true or _` is `true` without evaluating `_`. Otherwise the result
is the right operand. Native code, the MIR interpreter, and the compile-time
interpreter all follow this rule. `not` binds tightest, then comparisons, then
`and`, then `or`; `and` and `or` associate left, so `a or b and c` groups as
`a or (b and c)`. A line may end after `and` or `or` to continue the condition
on the next line. YSA branches only with `match`; there is no `if`/`else`.

Parentheses group an expression: `(a + b) * c` adds first, `a - (b - c)`
subtracts the inner difference, and `(flag or ready) and armed` decides the
`or` before the `and`. A group only changes how operators associate. Its value
and type are those of the inner expression, and the operands still evaluate
left to right, so in `f() * (g() + h())` the calls run in the order `f`, `g`,
`h`. A group can be the base of a field access, call, or index, such as
`(fallback orelse default).x`. A line may break after `(` and before `)`. The
formatter keeps every written group.

Procedure calls complete before the surrounding expression continues. YSA has
no implicit asynchronous execution or hidden exception control flow.

A call result can be the base of a value projection, such as `make().field`.
The compiler evaluates the call one time before it reads the projected value.

## Values, initialization, and mutation

A local must be initialized before it is read. There is no observable
uninitialized value and no default zero initialization unless an API states it
explicitly. Invalid initialization must be diagnosed before native execution.

`@splat([N]T, value)` constructs a fixed array by copying one value into every
element. The first argument must be a fixed-array type. The value must match its
element type. YSA evaluates the value exactly once, including for a zero-length
array. Copies of aggregate values have independent element storage; copied
references still refer to their original storage.

```ysa
scratch : mut [4096]u8 = @splat([4096]u8, 0)
```

This operation uses fixed local storage and needs no allocator. Native code
reserves temporary storage once per expression site, including sites inside
loops. The compile-time and MIR interpreters also support the initializer.

Bindings are immutable and non-reassignable unless their declaration grants
the corresponding capability. Reassignment, owned-field mutation, pointer
referent mutation, and slice element mutation are separate permissions.

Assignment targets use one place model: locals, fields, dereferences, and
indexes. Temporaries and call results are not places. The compiler diagnoses
the first missing capability at the assignment target.

## Integers and arithmetic

An integer literal is decimal (`255`), hexadecimal (`0xFF`), octal (`0o377`),
or binary (`0b1111_1111`). Prefixes are lowercase; hexadecimal digits may be
either case. `_` may separate two digits anywhere after the prefix, as in
`1_000_000` or `0xFF_80_00`. A float literal is decimal digits, `.`, and
decimal digits, with the same separators. A literal runs over every following
letter, digit, and `_`, so `12abc` or `0x1G` is one located error rather than
a number followed by a name. The largest integer literal is
`9223372036854775807`; larger `u64` values are built with bitwise operators.
The formatter keeps each literal as written.

Integer types have the exact width and signedness in their name. `usize` and
`isize` are pointer-sized integers; every native target gives them 64-bit
storage. Integer conversions that can change value require an explicit cast.
`@intCast(T, value)` converts between integer types and traps with "@intCast
value out of range" when the value does not fit `T`. `@truncate(T, value)`
keeps the low bits of a value in a strictly narrower integer type `T`.

Integers and floats never convert into each other implicitly, and neither do
`f32` and `f64`. That includes literals: `x : f32 = 5` is an error, and the
float is written `5.0`. Three builtins convert explicitly. A constant argument
converts at compile time.

- `@floatFromInt(F, value)` gives the `F` nearest to an integer, with ties
  rounding to even. It never traps.
- `@intFromFloat(I, value)` rounds a float toward zero. It traps with
  "@intFromFloat value out of range" when the value is NaN or infinite, or
  when its whole part does not fit `I`. A constant that does not fit is a
  located compile error.
- `@floatCast(F, value)` converts between `f32` and `f64`, rounding to the
  nearest value. Narrowing a value beyond the range of `f32` gives an
  infinity, and NaN stays NaN.

Ordinary integer arithmetic is checked. Overflow, division by zero, invalid
shifts, and the signed minimum divided by `-1` trap with a source-located runtime
error. The compiler and MIR runtime must agree with native execution. Shift
counts must be within the left operand's bit width.
Rotation counts use the remainder modulo the left operand's bit width.

Comparisons produce `bool`, even when an operand is invalid, so one bad
comparison is one error. `==` and `!=` compare integers, booleans, pointers,
and flags; `a != b` is exactly `not (a == b)`. Floats compare with the dotted
operators `==.`, `!=.`, `<.`, `<=.`, `>.`, and `>=.`. Integer division truncates toward zero. Signed
remainder has the sign of the dividend. YSA does not use C integer promotion.

Unary `-` negates a signed integer or a float, constant or runtime. Integer
negation is checked like subtraction from zero, so negating the signed minimum
traps with "checked arithmetic overflow in `-`" at the `-`. Float negation
flips the sign of every value, including zero: `-(0.0)` is `-0.0`. An unsigned
operand is a located error, because an unsigned value has no negation; write
`0 - value` when a trap on any nonzero value is intended.

Wrapping arithmetic uses the `+%`, `-%`, and `*%` operators. Saturating
arithmetic uses the `+|`, `-|`, and `*|` operators. Both families require two
operands of the same integer type and produce that type. Wrapping operators use
fixed-width two's-complement wraparound; saturating operators clamp at the type's
minimum or maximum. Ordinary operators never silently select those behaviors.

## Tags

A tag is a closed set of variants. Each variant has a payload type, and a
variant written without one carries no payload, as if declared `: void`:

```ysa
Shape :: tag {
    empty,
    circle: u32,
}
```

`Shape.empty` and `Shape.circle{2}` construct values. A payloadless variant
has no braces, so `Shape.empty{}` is a located error. A `match` over a tag
must cover every variant, and `.circle |radius| => { ... }` binds the
payload. Tags have no `==`; compare them with `match`. The formatter writes
payloadless variants without `: void`.

A tag may declare its representation, an unsigned integer type written after
`tag`:

```ysa
Style :: tag(u32) {
    body,
    muted,
    title,
}
```

A represented tag numbers its variants from zero in declaration order, so
`Style.title` is 2, and is stored as exactly that integer. Its variants must be
payloadless, the representation must be `u8`, `u16`, `u32`, or `u64`, and it
must be able to number every variant; each rule is a located declaration error.
A tag without a representation leaves its layout to the compiler and cannot
cross the C ABI.

`@tagRepr(T)` is the integer type a represented tag `T` is stored as, so
`@tagRepr(Style)` is `u32`. It is a compile-time type: it can name a type
(`Code :: @tagRepr(Style)`) or be compared in compile-time code, as a type
factory that requires `tag(u32)` does with
`@assert(@tagRepr(Action) == u32, "...")`. Any other `T` is a located error.

## Unions

An untagged union declares overlapping scalar members:

```ysa
Pair :: union {
    as_int : i32,
    as_float : f32,
}
```

Members must be fixed-width scalars — booleans, integers, floats, or flags.
Every bit pattern is then a defined value of every member, so reading an
inactive member stays well-defined: it reinterprets the stored bits as the
accessed member's type. Aggregates, arrays, and anything carrying provenance
are rejected as members.

Union layout follows C: all members overlap at offset zero, the alignment is
the widest member alignment, and the size is the largest member size rounded
up to that alignment.

A union value literal initializes exactly one declared member:
`Pair.{as_int: 1065353216}`. Writing a member replaces the complete storage,
zero-padding beyond the written member's width; reading a member interprets
the low bits of the storage at that width. Selecting the correct member is
the program's contract, as in C. Unions do not support equality comparison.
`@sizeOf` and `@alignOf` accept unions.

## Flags

A flags type is a nominal bit set with an explicit unsigned representation:

```ysa
Access :: flags(u8) {
    read,
    write,
}
```

Members receive bits in declaration order, beginning at bit zero. `Access.read`
is a single-member value, `Access.{ read, write }` is a set literal, and
`Access.{}` is empty. `bAnd`, `bOr`, and `bXor` require two values of the same
flags type; flags do not implicitly convert to integers or to another flags
type. The intrinsic methods `has_all`, `has_any`, and `without` also require the
same nominal type. Flags are scalar values and use their backing integer in the
C ABI. A flags value is not a closed variant, so matching it is not exhaustive
over the declared members.

## Control flow and cleanup

`match`, `while`, and range `for` are statement-level control flow. `break` and
`continue` target the innermost loop. A loop may declare a label immediately
after its keyword (`while :outer cond { ... }`, `for :rows 0..<n |i| { ... }`);
`break :name` and `continue :name` target the innermost enclosing loop carrying
that label. A labeled `break` or `continue` whose name matches no enclosing
loop is a located error.

A `while true` loop ends only through a `break` that leaves it: an unlabeled
`break` directly in its body, or a labeled one, at any depth, that names it.
Without such a `break`, code after the loop is unreachable, a located error,
and a procedure may end with the loop instead of a `return`.

`defer { ... }` registers cleanup for the current lexical block. It executes
when that block exits through fallthrough, `return`, `break`, `continue`, `give`,
or error propagation. `errdefer { ... }` registers cleanup only for an error
return that leaves the block, whether returned directly or propagated by `try`.
An error handled by `catch` does not itself trigger `errdefer`.

Both cleanup forms share reverse registration order. Only reached registrations
participate. An `errdefer` ends when its scope exits successfully; a later error
outside that scope does not run it. Return values are evaluated and retained
before cleanup runs. A later `try` does not require changing a `defer`.
Cleanup cannot transfer control out of itself: `return` and `try` are
rejected anywhere inside either cleanup block, and `break`, `continue`, and
`give` are rejected unless they target a loop or `catch` block that is itself
inside the cleanup. Loop labels outside a cleanup block are not visible inside
it. Assertions and panic exits do not run cleanup.
Native code, the MIR interpreter, and the compile-time interpreter support both
cleanup forms. Compile-time loops support `while`, integer ranges, slice
iteration, and labeled or unlabeled `break` and `continue`. Each iteration has
its own lexical scope. Caught errors leave enclosing cleanup registered.

## Assertions

Use `@assert(condition)` or `@assert(condition, "message")` to check an invariant.
The condition must be `bool`. The optional message must be a compile-time string.
The result type is `void`. Assertions remain active in release builds.
Runtime assertion conditions may call procedures only when their reachable
code has no observable writes, allocation, volatile reads, I/O, or unknown
effects. Read-only atomic loads are permitted. Compute an effectful result
before the assertion, then assert on that result. The compile-time interpreter
has no external I/O or shared mutable YSA values. It rejects and rolls back
generated declarations created while evaluating the condition.

```ysa
check :: proc(index: u64, count: u64) void {
    @assert(index < count, "index must fit")
}
```

Native and interpreter reports include the condition, message, source path,
line, column, procedure, and captured values with their types.
Columns count Unicode characters from one. The compiler resolves report text
from the original source, including imported and generated procedures.
Each capture ends with its expression location in that file, such as
`index: u64 = 12 (at 2:13)` for the example above.

The compiler captures variables, projections, and call results during normal
evaluation. Each occurrence runs once, in the normal evaluation order.
Repeated expressions have separate values and locations in evaluation order.
Skipped expressions are marked `<not evaluated>` and retain their source locations.
A compile-time assertion also shows type values, so a failed
`@assert(@tagRepr(Action) == u32)` reports `@tagRepr(Action) = u8`; a type name
such as `u32`, whose value reads as itself, is not repeated.

Pointer snapshots retain the pointer value. They do not copy the referenced
storage. Slices show their length without reading their elements.
Strings show up to 128 bytes of their contents at report time.

Each assertion captures at most 64 expressions. A larger condition produces
a compiler error. Reports limit aggregate nesting to three levels and elements
to eight. Truncation is marked. Strings escape non-printable bytes, quotes,
and backslashes as `\xNN`. Floats use exact hexadecimal notation, such as
`0x1.8000000000000p0` for 1.5. Pointers show addresses or interpreter identities.
Formatting reads only active tagged payloads. It does not inspect untagged union storage.

Native reports use operating-system output directly, without libc, application
allocators, user formatters, or application locks. Failure requests process exit
status 134 and skips YSA `defer` blocks. Output is best effort.
An output error does not resume the program. Operating-system signals can
interrupt reporting before the exit request.

Native checked bounds, arithmetic, and cast failures report their reason,
procedure, and the containing statement's source path, line, and column through the same output path.
They terminate with status 134. A generated procedure without retained source
prints `<source unavailable>`.

The interpreter stops with a runtime error. Compile-time evaluation produces
a located compiler diagnostic with captured names and values.
Compile-time reports preserve the original condition and call argument text.
Each captured occurrence includes its source line and column, including skipped
expressions. Compile-time captures do not yet include value types.

Native traces contain the assertion frame and one caller return address.
They explicitly report a partial trace. Full native unwinding and symbol lookup
remain planned. Optimization can inline or remove caller frames, so the address
does not always identify the immediate YSA caller.
Interpreter and compile-time traces contain at most 32 frames.
Both show the assertion location and caller locations with source paths, lines,
and Unicode character columns. Imported and generated procedures retain their
original source locations. Reports use the source snapshot from compilation.

Runtime conditions permit ordinary calls only when their reachable effects
meet the rule above. Compile-time conditions can call procedures that change
only their own local values. See the [TigerStyle roadmap](roadmap-tigerstyle.md).
Applications must keep referenced string storage valid until the condition
and any failure report finish.

## Options and errors

`?T` contains either `some T` or `none`. `E!T` contains either a value `T` or an
error from `E`. Neither converts implicitly to `T`.

`orelse` handles absence, `catch` handles an error, and `try` propagates an error
to the current procedure's compatible error-union return. A `catch` block must
end every path with `return` or with `give value`, which becomes the value of
the `catch` expression. When the payload is `void`, the block ends with a bare
`give`, as a `void` procedure ends with a bare `return`. A `void` call has no
value, so it stands only as its own statement: it cannot be bound, discarded
with `_ =`, passed as an argument, or given to `give` or `return`. Failure
propagation runs active deferred blocks. YSA has no exceptions and no implicit unwinding.

All paths that consume an option or error union must handle or propagate the
failure case. The compiler reports an unhandled value at its source use.

Public standard-library operations translate platform return codes immediately
into typed error unions. Ambient helpers such as `last_error`, `clear_error`,
and raw integer error conversion are not part of the supported facade. Raw
Linux syscall veneers own register ABI details. The file platform boundary
accepts slices and returns typed byte counts. Higher layers must capture an
operation's error before performing cleanup that could overwrite platform
state.

## Matching

`match` is the only branching construct. YSA has no `if`/`else`: a condition is a
`match` on `true` and `false`, and combined conditions use `and`/`or` (see
Evaluation order). `if` appears only as a guard on a match arm.

Patterns are tested in source order and the first matching arm executes. `_` is
the wildcard. Integer ranges use `start..<end` for an exclusive boundary and
`start..=end` for an inclusive boundary. Empty and reversed ranges are located
errors. Bindings introduced by a pattern exist only in that arm. A bare name in
a pattern always binds a new name, so it never compares with a constant of
that name; the shadowing error for `LIMIT => ...` suggests the guard
`other if other == LIMIT`.

Matches over closed domains must be exhaustive. Duplicate or subsumed arms are
unreachable and must be diagnosed. Exhaustiveness is implemented for booleans,
options, tags, errors, and target selectors; integer ranges still require `_`
because the integer domain is not inferred from a finite list of arms.
Patterns recurse through option payloads, tag and error-union payload slots, and
named struct fields. A guard follows the complete pattern with `if`; bindings
from every nested pattern are visible to that guard and its arm. Exhaustiveness
and unreachable-arm analysis use the same ordered recursive pattern tree as
compile-time execution, MIR, and native lowering.

An exhaustive match still checks its value at run time. A value that is none of
its type's variants, such as a represented tag that native code wrote out of
range through a pointer, matches an `_` arm if there is one; otherwise the
program stops with a located message.

## Memory, pointers, and aliasing

`^T` is a read-only pointer and `^mut T` permits writes to a valid referent.
Slices contain a pointer and length. Unknown-length array views contain a
pointer without a runtime length. Bounds checks are required when a length is
available.

`items[start..end]` is a view of the elements from `start` up to, but not
including, `end`. On a slice or unknown-length view it keeps the view's
mutability. On a fixed array it views the array in place, so the array must be
stored in a binding, field, or element; slicing a temporary array is a located
error. The view is writable only when the array place is writable. A view of
storage in the current frame cannot be returned, and cannot be stored through a
pointer, slice, or `[*]T` parameter, where the caller could reach it after the
procedure returns. This applies to procedures that nothing calls.

Array indices, slice bounds, and allocation lengths accept integer types, including `usize` and `isize`.
An inferred type follows the same rules as an explicit type.
Fixed-array and slice indexing checks the bounds before a read, write, or address operation, including in release builds.
Negative indices and indices at or beyond the length fail the check.
Native bounds failures report the containing statement's source location before terminating. Interpreter failures also include the source location.

A pointer is valid only while its allocation is live, correctly aligned, and
large enough for the accessed type. Dereferencing null, dangling, misaligned,
out-of-bounds, or provenance-invalid pointers is invalid. The language does not
grant C-style freedom to manufacture dereferenceable pointers from arbitrary
integers.

YSA source has no general unsafe mode. The compiler must reject an operation
that it cannot prove safe. A defined runtime check can trap when a static check
is not possible. Missing validation is a compiler defect, not undefined
language behavior.

Multiple read aliases are permitted. The compiler must reject conflicting
mutation and invalid lifetimes outside FFI. Optimizations must not assume
exclusive access that the compiler has not established.

Reference lifetimes are inferred; YSA has no lifetime annotation syntax. A
reference derived from a parameter can be returned, and the compiler records
that relationship across procedure calls. A reference to local storage cannot escape its procedure, enter longer-lived storage, or cross a
thread boundary.

A mutable reference requires exclusive access until its final use. Read-only
references can overlap, but they cannot overlap a mutable reference to the same
storage. Reassignment requires access compatible with all live aliases. A
conflict is reported at the access and names the binding that holds the live
borrow, as in "cannot write `value` while `view` borrows it".
Manual release and successful manual reallocation invalidate references into
the old storage. These are allocator ownership contracts; the compiler does
not infer them from method names. General custom-allocator ownership analysis
remains roadmap work. GC-backed reallocation preserves old storage.

## Pointer-backed slices

`@sliceFromPtr(pointer, length)` creates a slice view. `pointer` must have a
non-terminated `[*]T` type, and `length` must be a non-negative `u64`. The
result preserves the pointer's element type and mutability.
The operation does not allocate or copy elements. A non-empty slice with a
null pointer traps with a source location.

The caller must ensure that the pointer refers to at least `length` initialized,
properly aligned elements for the slice's lifetime. The MIR interpreter checks
known frame and string storage bounds. Slice views preserve their storage
identity through indexing, subranges, and pointer conversion. Native code cannot determine the bounds of a
pointer returned by foreign code; violating the foreign pointer's contract is
an FFI error.

## Allocation and collection

Allocation is explicit through an ordinary allocator value. APIs that allocate
accept that value and report allocation failure. Expressions, conversions, and
protocol dispatch do not create hidden allocations.

`std.mem.Allocator` re-exports the ordinary `Allocator` struct from `builtin`.
It contains a context pointer and
three callbacks. `alloc(T, count)` returns `std.mem.Error![]mut T` and zeroes
new storage. `realloc(T, values, count)` returns the same error union, preserves
the old prefix, and zeroes new elements. If it fails, the old allocation remains
valid. `free(T, values)` releases the allocation. The allocator computes the
size and alignment of `T`; the caller does not supply byte counts.
Typed operations support aggregates declared in another module, including
generated types. Specialization preserves their resolved identity for layout queries.
`Error.out_of_memory` reports backing allocation failure, and
`Error.size_overflow` reports an invalid element count.

Allocation callbacks receive an element count and a `std.mem.Layout` value.
The layout contains `size`, `alignment`, and an opaque `trace` entry point.
The returned byte slice must contain exactly `count * layout.size` bytes.
The allocator checks count overflow before calling the callback.
Use `std.mem.type_layout(T)()` to obtain a layout through an ordinary generic procedure.
The second call invokes the specialized procedure with no runtime arguments.
Forwarding allocators use `alloc_layout`, `realloc_layout`, and `free_layout`
to preserve this metadata. Terminal byte allocators use the size and alignment.

Byte-oriented implementation code can use `alloc_bytes` and `realloc_bytes`,
which also return an error union, and `free_bytes`. Manual allocators invalidate the
old slice after successful resize or release. GC-backed `free` defers release to
collection, and GC-backed `realloc` leaves the old allocation valid while it is
reachable.

An allocator implementation provides an `allocator()` method that returns
this value. Its context storage must remain at a stable address until every
consumer has released its allocations. A stateless implementation can use a
null context. `CBytesAllocator` uses C FFI and accepts alignments up to 16
bytes. Linux `MmapBytesAllocator` uses YSA syscall wrappers, works without
libc, and accepts alignments up to 4096 bytes. Both reserve one physical
byte for a zero-length result so it can be released.

`Vec(T)`, `Queue(T)`, `Map(K, V)`, `Set(T)`, `Buffer`, the text builder,
process and environment APIs, synchronization objects, and threaded I/O
accept the same allocator value. Containers take it on each operation that can
allocate, reallocate, or release storage; empty initialization requires none.
They do not store it. Collections use typed allocator operations. The allocator
computes element size and alignment in YSA, requests bytes, and creates typed
slices through `@sliceFromPtr`. Requests preserve the element's trace metadata.

`InitAllocator` wraps any allocator value and guards its operations during
initialization. Create an `InitPhase`, construct the wrapper, then call its
`allocator()` method. Keep both the wrapper and its phase alive at stable
addresses while consumers hold the returned value. After `seal()`, allocation,
reallocation, and release fail; existing allocations remain usable.

```ysa
backing :: std.mem.CBytesAllocator.{}
phase : mut std.mem.InitPhase = std.mem.init_phase()
phase_alloc : mut std.mem.InitAllocator = std.mem.init_allocator(backing.allocator(), ^phase)
alloc :: phase_alloc.allocator()
bytes :: alloc.alloc(u8, 4096) catch |_| { return }
phase_alloc.seal()
bytes[0] = 1
```

The wrapper checks the shared atomic phase before each operation. Another
allocator value can still bypass it, and an operation already past the check
can complete while another thread seals the phase. The TigerStyle build policy
still needs a whole-program proof. Allocators use ordinary struct methods,
procedure pointers, and calls. The compiler has no special allocator value
type or allocation instructions.

`@createGC()` returns the built-in `Gc` struct. Its ordinary `allocator()`
method returns `std.mem.Allocator`. The returned value stores the collector
handle as its context and uses GC-specific callbacks. Passing that value through
an API preserves its collector identity at runtime.

The C allocator requires explicit matching release. Arena storage lives until
the arena is released. GC storage is managed by YSA's exact nonmoving collector;
object addresses do not change during their lifetime. A collected pointer must
not be used afterward.

Lifetime inference does not change allocation policy. An allocation requested
from a GC allocator remains GC-managed even when the compiler proves that it is
used by only one procedure. The compiler does not silently promote it to stack
storage, and collection counts remain observable according to the explicit
allocator operations.

GC safepoints may occur only at compiler-designated operations. Native code
exposes exact roots through generated typed root frames. Interior and traced edges
must follow the collector rules documented by the runtime; conservative pointer
guessing is not part of the language.

## Procedures, function values, and protocols

Procedures have statically checked parameter and result types. Arguments are
passed by value unless their type is a pointer or view. Evaluation order remains
left to right regardless of the native ABI.

Every procedure value has one runtime representation: a code pointer and an
environment pointer. Named noncapturing procedures carry a null environment.
Captures are explicit; YSA has no implicit lexical capture or implicit closure
allocation. `@closure(code, environment)` accepts a named environment-taking
procedure, removes its first parameter from the resulting callable type, and
stores the supplied environment pointer:

```ysa
std :: @import("std")
Environment :: struct { offset: i32 }

add_offset :: proc(environment: ^mut Environment, value: i32) i32 {
    return environment^.offset + value
}

main :: proc() i32 {
    alloc :: std.mem.default_allocator()
    environment_storage :: alloc.alloc(Environment, 1) catch |_| { return 1 }
    defer { alloc.free(Environment, environment_storage) }
    environment :: ^environment_storage[0]
    environment^.offset = 40
    callback : proc(value: i32) i32 = @closure(add_offset, environment)
    return callback(2)
}
```

The caller chooses and owns environment storage and must keep it alive through
the callable's final use. Direct addresses into the current frame are rejected.
GC-owned environments participate in typed root tracking. Indirect calls,
threaded task values, and callback arguments
use the same two-pointer value. A C callback receives only the code pointer, so
a capturing callable is rejected at that boundary; stateful C callbacks use an
explicit userdata parameter plus a named noncapturing trampoline.

Protocol constraints use static dispatch by default. `@protocol(P)` constructs
the explicit dynamic type, and `@protocol(P, object_pointer)` erases a
conforming object behind that type. The runtime value is exactly two pointers:
the object and a compiler-generated immutable method table. Calls on the
dynamic value dispatch through declaration-order table slots; no static call is
silently converted to dynamic dispatch.

The object pointer remains caller-owned and must outlive every use of the
dynamic value. Direct addresses into the current frame are rejected. GC-owned
objects participate in typed root tracking. Dynamic protocol methods require
`Self` only in their first receiver
parameter; exposing the erased concrete type through another parameter or the
result is rejected. Dynamic implementations that use the GC are rejected at
MIR validation until the dynamic call ABI can carry the owning GC runtime.

## Compile time

Compile-time execution uses the same semantic types, control-flow rules, checked
arithmetic, and failure behavior as runtime execution. It may perform only
operations explicitly supported at compile time. Unsupported operations produce
located diagnostics; they do not fall back to a second evaluator.

A `comptime proc` runs only inside the compiler:

```ysa
Pair :: comptime proc(T: type) type {
    return struct { first : T, second : T }
}

bytes_for :: comptime proc(bits: i32) i32 {
    @assert(bits % 8 == 0)
    return bits / 8
}

Word :: comptime proc(bits: i32) type {
    @assert(bytes_for(bits) <= 8)
    return struct { value : u64 }
}
```

Compile-time code, meaning another `comptime proc` (a build script's `build`
included), can call it and use any result, as `Word` uses `bytes_for`. A
constant declared outside any procedure is compile-time code too: when its
initializer calls a `comptime proc` for a value, as in `WORD_BYTES :: bytes_for(16)`,
the compiler evaluates the whole initializer and the constant holds the result.
The result has the procedure's declared type, and the value must be one a
constant can hold: a number, boolean, string, array, option, type, tag variant
without a payload, or a struct that has no struct-typed fields. A struct
result needs a known type: the
constant's declared type, or the return type of the procedure that the
initializer calls directly. Elsewhere, other code can call a `comptime proc`
only where the result is compile-time-only: a `type`, as in
`point : Pair(i32) = ...` or `word : Word(16) = ...`, or a `Link` value for
`@link`. The compiler evaluates such a call once per distinct argument list; a
failed assertion inside it is a located compile error with the call stack. Any
other call, such as `bytes_for(16)` in a runtime procedure, is a located error,
because no runtime value exists for its result.
A constant that names a `comptime proc`, as in `Vec :: std.vec.Vec`, is
another name for it: `Vec(u8)` and `std.vec.Vec(u8)` are the same type.

Compile-time procedures support assignment to local bindings and struct fields.
Assignments in a selected match arm update enclosing bindings. The usual mutability and type rules apply.
Integer values retain their declared width and signedness through arguments,
returns, fields, tag payloads, arrays, and loop captures. Compile-time execution
supports checked, wrapping, saturating, and bitwise integer operations, including
the full unsigned 64-bit range. It also supports `@intCast` and `@truncate`.
Integer failures identify the operation's source location and stop execution
without running cleanup. Floating-point value execution remains unsupported,
including `@floatFromInt`, `@intFromFloat`, and `@floatCast`.
Compile-time `orelse` evaluates its right operand only when its left operand is `None`.
Array literals in compile-time procedures can initialize plain read-only slices (`[]T`) when every element has a compatible type.
The interpreter owns these sequence values. This rule does not create runtime pointers or extend runtime array lifetimes.

Primitive type names are type values in expressions, including compile-time
collections such as `types : []type = [i32, bool]`. Compile-time code compares
types with `==` and `!=`, which are true when both name the same type.
Local struct types created in different loop iterations have distinct identities.
Methods and constants in a generated struct capture factory locals when its
struct expression is evaluated. Captured integers retain their declared types
and values after the factory returns. Every other name in its members resolves
in the factory's module, not in the module that calls the factory.
A generated struct is declared in the module that calls the factory, so its
private members are visible there and in the factory's module, which wrote
them; other modules reach only the members the factory marks `pub`.

Compile-time loops use the supported expression and statement forms. Range bounds
and slice sources are evaluated once. A `while` condition is evaluated before
each iteration. Slice captures use `|item|` or `|index, item|`.
Each interpreter run permits 100,000 loop body iterations in total, including
nested loops and callees, and 32 active procedure calls. Exceeding either limit
produces a located compiler error without running cleanup. These fixed limits
protect compiler resources; they do not prove runtime loop bounds.

`@sizeOf(T)` and `@alignOf(T)` accept a single type argument and produce a
`usize` constant describing the target layout of `T`. Both require a fully
laid-out type; opaque handles, unsized sequences, and compile-time-only types
are located errors. Both also work in compile-time code, with the same layout,
so a type factory can check `@assert(@sizeOf(T) == 16, "...")`.

`@offsetOf(T, "field")` produces the byte offset of one named field in an
aggregate. Struct fields are laid out in declaration order with C alignment
rules: each field sits at the next multiple of its alignment, and trailing
padding rounds the size up to the struct alignment. This layout is part of
the language contract, so declarations that must match an external ABI can
assert their offsets with `@offsetOf` at compile time.

`@typeTrace(T)` accepts a fully laid-out runtime type and returns an opaque
`[*]u8` entry point. It needs no collector and performs no allocation.
Application code must not dereference this pointer as data. It can pass the
pointer through an allocation layout to a runtime that implements the visitor ABI.
The entry point is a runtime value, not a compile-time constant.

The native signature is `void trace(void *base, uintptr_t count, void *context,
void (*visit)(void *context, void *edge))`. It visits typed references in
`count` consecutive values of `T`. References include pointer and slice fields,
strings, closure environments, and protocol objects. Fixed arrays recurse into
their elements. Tagged values visit only the active payload. Scalar values and
byte buffers contain no edges. Null edges can reach the visitor callback.
When `count` is zero, the trace does not access `base`, which can be null.
The caller must supply initialized storage with the size and alignment of `T`.
It must also keep that storage alive throughout the trace.
Concurrent writes require runtime-controlled atomic access to reference fields
and discriminants. Other callers must prevent writes during the trace.

Compile-time evaluation must be deterministic for the same source, target, and
locked dependency graph. Compiler-owned filesystem, environment, network, and
process access is forbidden unless exposed by a documented builtin.

## Threads and atomics

Thread creation, joining, synchronization, and event waiting are explicit
standard-library operations. GC-aware threads must register before executing
managed code and unregister after leaving it.

`@atomic(T)` provides atomic storage for `bool`, integer, and pointer
values. Atomic storage is initialized explicitly before sharing:

```ysa
counter : mut @atomic(u64) = @atomicInit(u64, 0)
previous : u64 = @atomicFetchAdd(^counter, 1, .acq_rel)
current : u64 = @atomicLoad(^counter, .acquire)
```

The operations are `@atomicLoad`, `@atomicStore`, `@atomicExchange`,
`@atomicCompareExchange`, `@atomicFetchAdd`, `@atomicFetchSub`,
`@atomicFetchAnd`, `@atomicFetchOr`, and `@atomicFetchXor`. Compare-exchange
returns the value observed before the operation; replacement occurs when that
value equals `expected`. Fetch operations return the previous value. Integer
fetch-add and fetch-sub use fixed-width two's-complement wrapping, matching the
atomic modification performed by the target.

Every operation requires one of `.relaxed`, `.acquire`, `.release`, `.acq_rel`,
or `.seq_cst`. Loads reject release orderings, stores reject acquire orderings,
and compare-exchange failure ordering cannot contain release semantics or be
stronger than its success ordering. The compiler preserves the requested
ordering and never silently weakens it.

Each atomic object has a single modification order. A release operation
synchronizes with an acquire operation that observes it; synchronizes-with plus
sequenced-before forms happens-before. Sequentially consistent operations also
participate in one total order consistent with happens-before. Concurrent
conflicting non-atomic accesses, or mixed ordinary and atomic access to the
same storage, must produce a compile error or a defined runtime trap.
Initialization before the value is shared is not an atomic access.

`std.sync` exposes allocator-owned opaque `Mutex` and `Condition` handles. Their
lifecycle is explicit: `mutex_create(alloc)` / `mutex_destroy(alloc, mutex)`
and `condition_create(alloc)` / `condition_destroy(alloc, condition)`.
Both constructors return `std.io.Error!` handles and report `out_of_memory`.
Mutex lock/unlock and condition wait/signal/broadcast receive an
`Io` value and return `std.io.Error!void`. A successful condition wait atomically releases
the supplied mutex while blocked and reacquires it before returning; callers
must test their predicate in a loop because wakeups can be spurious. The Linux
platform stores each mutex and condition variable in private futex words behind
an opaque handle, so callers cannot copy initialized synchronization state.

GC-aware native threads are started directly from their owning collector:

```ysa
worker :: proc(arg: ^mut u8) ^mut u8 {
    gc :: @createGC()
    _ = gc.collect()
    return arg
}

gc :: @createGC()
handle : mut u64 = 0
status :: @gcSpawn(gc, worker, @null(^mut u8), ^handle)
std.thread.join(io, std.thread.Handle.{ id: handle }) catch |err| {
    return err
}
```

`@gcSpawn` accepts only a named `proc(arg: ^mut u8) ^mut u8` entry that uses
the owning GC. It waits until the new native thread is registered before it
returns. The trampoline enters managed execution before calling user code,
publishes an empty final root state after the entry returns, waits out any
active collection, and unregisters before `join` completes. The owner must join
every spawned handle before its `Gc` value leaves scope. `@gcJoin(gc, handle)`
joins a handle directly. Ordinary native calls
made by registered threads publish exact roots and leave managed execution even
when the immediate wrapper itself does not allocate through the GC.

## Volatile memory access

`@volatileLoad(ptr)` and `@volatileStore(ptr, value)` perform single accesses
that the optimizer must keep exactly where the source places them. They are
the tools for memory-mapped device registers and signal-shared flags; ordinary
variables do not need them.

The pointer must reference a scalar: a boolean, integer, flags value, float, or
pointer. Aggregates and atomic wrappers are rejected. Stores require a mutable
pointer. Both operations require native code; the MIR interpreter rejects them.
When the collector is enabled, pointer loads and stores also use acquire and
release ordering. Pointer stores publish through the collector barrier.
Volatile access alone does not synchronize ordinary data between threads.

## Memory block operations

`@memCopy(dst, src)`, `@memCopyN(dst, src, count)`, and `@memSet(dst, value)`
operate on whole slices instead of raw pointers. Both slice storage classes
must match, source bounds and (for `@memCopy`) overlap are checked at runtime,
and known-overlapping copies are compile errors. Byte slices fill with a
single machine memset; garbage-collected element copies run write barriers.
These builtins lower to LLVM memory intrinsics so implementing the system
layer's own `memcpy` or `memset` on top of them does not recurse into itself.

## Foreign function interface

FFI is the only YSA boundary that can depend on an external safety contract.
Safe YSA code cannot disable memory, lifetime, or race validation. A foreign
declaration must state its ABI and all supported ownership and callback rules.

Foreign declarations use an explicit ABI such as `.c`. Only signatures validated
for the selected target may reach code generation. ABI validation covers scalar
widths, aggregate layout, and calling convention. Pointer types do not encode
allocator ownership.

Ownership never transfers across FFI unless the declaration or wrapper says so.
Pointers are borrowed for the duration of a call by default. `.gc_unsafe`
permits explicitly call-borrowed managed storage and does not allow native code
to retain it after return.

A future Fil-C ABI will provide a checked foreign boundary. The Fil-C ABI is
planned and is not part of the accepted language.

Native dependency inputs are declared only through source-level `@link` values.
`@systemLibrary`, `@objectFile`, and `@libraryFile` are typed compile-time values;
target-specific selection imports `builtin` and matches fields on `builtin.target`.

Noncapturing procedures with C-compatible parameter and result types can be
passed explicitly as callbacks in an extern C signature. Native code calls a
callback through a C-ABI entry point that the compiler generates for it, so a
callback can take and return by-value structs with a supported C layout, under
the same rules as extern C declarations. A callback cannot use the YSA garbage
collector. A procedure value crosses the C ABI only this way, as an extern's
parameter: an extern's result, a struct field, and the parameters and result of
a callback or export cannot be procedure values, because YSA cannot call a C
function pointer. Every callback
parameter has one named lifetime binding. A synchronous callback declaration
uses `@callbackBorrowed("callback", "userdata")`; native code may invoke that
callback and borrow its optional userdata only during the dynamic call. An API
that stores both values uses `@callbackRetained("callback", "userdata")`.
Bindings name actual procedure-typed and pointer-typed parameters, so misspelled,
duplicate, missing, and mismatched policies are located declaration errors.

At a call, the callback must be a statically known named noncapturing procedure.
The compiler rejects a direct address into the current stack frame as retained
userdata. Retained userdata must use manually owned storage; this is an external
ownership contract that pointer types alone cannot prove. Its owner must keep storage alive
through the native API's final callback use and release it afterward. `.gc_unsafe`
continues to mean a dynamic call-only GC borrow; it never permits retention.
Ownership does not transfer implicitly, and YSA currently provides no native
ownership-transfer annotation.

### Recursion contracts

The optional `.non_recursive` extern option declares that native code does not
recurse or re-enter YSA except through its declared callback parameters.
`@extern` accepts it at most once:

```ysa
mmap :: @extern(.c, "mmap", proc(address: ^u8, length: u64) ^mut u8, .non_recursive)
```

The contract applies to recursion analysis only. It does not resolve the
boundary's other effects, so an assertion condition still rejects the call. The
compiler cannot verify the contract; it is an author declaration.

Declared callbacks still participate in recursion and effect analysis.
`.non_recursive` does not exempt their YSA code. Both borrowed and retained
callbacks can contribute synchronous recursion; a lifetime contract does not
prove a separate call stack. Unknown callback targets remain errors when
`checks.forbid_recursion` is enabled. A procedure-pointer call and a protocol
call have no declaration site, so they accept no contract.

`checks.forbid_recursion` accepts a boundary only when its declaration carries
`.non_recursive`. Without the option it reports the call site and names the
missing option.

A represented tag crosses the C ABI as its integer, alone or as a struct field
or array element. Native code can produce any integer, so every represented tag
that arrives by value is checked against its variants where it enters: in an
extern's result and in the arguments of a callback or export. A value outside
the variants stops the program with a located message naming the tag. A tag
that native code writes through a pointer is not checked when it is written; a
`match` on it checks it (see Matching).

Capturing closures are never converted to C callbacks implicitly. A module can
declare a representation-hidden handle with `pub Handle :: opaque`. Other
modules may use `^Handle` in typed pointer and C FFI signatures, but cannot
construct `Handle`, access fields, use it by value, or cast its pointers. The
defining module may cast its pointers to implement a native wrapper.

Native C exports are explicit top-level directives:

```ysa
@export(.c, "ysa_add", add)

add :: proc(left: i32, right: i32) i32 {
    return left + right
}
```

The third argument resolves to an ordinary local procedure by declaration
identity; it is not a string-based lookup. Export symbols and exported
procedures must be unique across the package. Export references participate in
definition, reference, rename, and semantic-token queries, and an exported
library procedure remains reachable without a `main` procedure.

An optional fourth argument controls the native symbol:

```ysa
@export(.c, "ysa_add", add, [
    .weak,
    .hidden,
    .section(".text.ysa_add"),
    .alias("ysa_add_compat"),
])
```

`.weak` lets a strong definition replace the symbol at link time. `.hidden`
prevents dynamic export outside the linked object or image. `.section("name")`
places the procedure body in the named object section. `.alias("symbol")`
adds another native name for the same procedure. Aliases inherit the primary
symbol's linkage and visibility. Each control can occur once, except `.alias`,
which can occur once per unique alias name.

An exported definition must be non-comptime. C enters it through a C-ABI
entry point that the compiler generates, so its parameters and result follow
the same rules as an extern C declaration's: scalars, flags, raw pointers,
unknown-length pointer arrays, represented tags, and structs with a supported C
layout, by value. Procedure values cannot appear in its signature. Exported
bodies cannot enable or expose the YSA garbage collector. Every rejected export
is reported at its source directive. YSA declaration names and unexported
layouts are not a stable C ABI.

Extern C declarations and exported definitions support by-value struct returns
on Linux x86_64 and AArch64. On x86_64, structs up to 16 bytes return in the
register classes required by the System V ABI. Larger structs use a hidden
result pointer. On AArch64, homogeneous structs of one to four `f32` or `f64`
members return in floating-point registers. Other structs up to 16 bytes return
in integer registers. Larger structs use a hidden result pointer. Empty structs
and fields without a supported C layout are rejected with a source diagnostic.

```ysa
Pair :: struct { left: i32, right: i32 }

@export(.c, "ysa_make_pair", make_pair)

make_pair :: proc() Pair {
    return Pair.{left: 20, right: 22}
}
```

### Freestanding executables

Exporting a procedure as `_start` switches the executable to freestanding
mode. C enters `_start` directly, without a C-ABI entry point, so its
parameters and result must be scalars or pointers. The program then owns
process startup: no host entry shim, no
`ysa_main_entry` wrapper, and no YSA runtime archive is linked, and the
executable is linked statically with `-nostdlib`. A freestanding `_start`
currently takes no parameters and returns nothing; startup state such as
argc, argv, envp, and auxv is read from the initial stack through inline
assembly. Any missing runtime symbols (allocator or garbage-collector calls)
are link errors, so freestanding code must provide its own replacements.

`ysa build --nolibc` is separate from a source-defined freestanding entry. It
keeps an ordinary `main` procedure and emits the YSA CRT `_start`. The default
output is static. `--dynamic-linker <absolute-target-path>` emits a dynamic PIE
with that path in `PT_INTERP`, while retaining the YSA CRT and omitting libc and
platform start files. The configured loader is an external target component;
YSA does not bundle or choose one implicitly.

```ysa
@export(.c, "_start", start)

start :: proc() void {
    @asm(
        [
            "movq $$60, %rax",
            "xorl %edi, %edi",
            "syscall",
        ],
        [
        ],
        ["rcx", "r11"],
        [.noreturn],
    )
}
```

## Global assembly

`@globalAsm` adds assembly lines to the current source module. The directive
accepts one array of string literals and is valid only at the top level. An
optional second array specifies options, currently `[.non_recursive]`.

```ysa
@globalAsm([
    ".text",
    ".globl ysa_answer",
    "ysa_answer:",
    "movl $42, %eax",
    "ret",
], [.non_recursive])

answer :: @extern(.c, "ysa_answer", proc() i32)
```

`.non_recursive` declares that the emitted code does not recurse or re-enter YSA.
`checks.forbid_recursion` accepts the directive only with that option, and the
contract applies to recursion analysis only.

The compiler joins the strings with newlines and passes the result to the LLVM
target assembler. The assembly is architecture-specific and is emitted only in
the object for the source module that declares it. Imported assembly is not
copied into an importing module. The MIR runtime cannot execute or validate
global assembly, so programs that depend on it require a native build. Invalid
instructions, duplicate symbols, and unresolved references are assembler or
linker errors.

## Inline assembly

`@asm` inserts typed inline assembly into a procedure body. It is inherently
architecture-specific: templates, registers, and instructions are validated and
assembled for the selected target only. The MIR runtime cannot execute inline
assembly, so `@asm` procedures require a native build.

```ysa
sum : mut i64 = 0
@asm(
    [
        "movq $1, $0",
        "addq $2, $0",
    ],
    [
        out ("rax") sum,
        in ("rdi") a,
        in ("rsi") b,
    ],
    ["memory"],
)
```

`@asm(instructions, operands, clobbers)` requires three compile-time arrays.
An optional fourth array specifies options: `[.noreturn]` and `[.non_recursive]`.
Each option is accepted at most once, and both may appear in one array.
Use `[]` when an operand or clobber array is empty.
Separate array entries and arguments with commas. Trailing commas are allowed.

The template is an array of instruction strings for the target
assembler, joined with newlines into one template. `$0`, `$1`, ...
refer to operands in declaration order; `$$` produces a literal `$`. Each
operand declares a direction and one pointer-width general-purpose register:

- `in ("reg") value` reads any scalar expression of pointer-width plain type.
- `out ("reg") place` writes an initialized mutable local after the assembly.
- `inout ("reg") place` reads the place before and writes it back after.

Operands are normalized to pointer-width integers in registers. Booleans widen
to zero and one; pointers and unknown arrays pass as their raw address.
Unknown arrays support `in`, `out`, and `inout` operands.
The clobber array names additional
destroyed registers or the `memory` pseudo-clobber so the optimizer knows what
the assembly may change. The `.noreturn` option states that control never returns; the
assembly then ends its basic block and code after it is unreachable.
The `.non_recursive` option states that the assembly does not recurse or
re-enter YSA. `checks.forbid_recursion` accepts the statement only with that option.

Registers are validated against the selected architecture (for example,
`rax`..`r15` on x86_64 and `x0`..`x30`, `xzr`, `sp` on AArch64), and template
references beyond the declared operand count are compile errors with source
locations. Assembly is unchecked beyond these rules: a valid register with an
instruction that misuses it traps or corrupts like equivalent hand-written
assembly linked into the program.

## Diagnostics and invalid programs

Invalid source must never crash the compiler. Every user-facing error or warning
has a source path and span when it originates in source. It explains the
violated rule. It can suggest a valid correction when one is unambiguous.

YSA has no undefined language behavior. The compiler must reject an invalid
program or emit a specified runtime trap. Only FFI can depend on rules that an
external implementation must satisfy.

Malformed internal MIR is rejected by validation before interpretation or code
generation. Internal invariant failures are compiler bugs, not language
behavior. The MIR runtime, x86_64 backend, and AArch64 backend must agree for
every case marked as part of the conformance corpus.
