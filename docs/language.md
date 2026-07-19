# YSA Language Direction

The normative language contract is [reference.md](./reference.md). This file is
an introductory overview and does not override the reference.

YSA is being set up as a compiled language with:

- surface syntax influenced by Odin,
- type and compile-time ambitions influenced by Zig,
- default immutability influenced by Rust and functional languages,
- a staged compiler architecture that can later support REPL and LSP reuse.

The compiler stage plan for that architecture is documented in [compiler-architecture.md](./compiler-architecture.md).
The container model for modules and `struct` types is documented in [modules-and-containers.md](./modules-and-containers.md).
The compile-time declaration elaboration model is documented in [elaboration-and-comptime.md](./elaboration-and-comptime.md).
The design for `type`, type functions, and generated container types is documented in [type-functions-and-generated-types.md](./type-functions-and-generated-types.md).
The design for pointers, slices, arrays, sentinels, allocation, and GC integration is documented in [memory-and-sequence-types.md](./memory-and-sequence-types.md).
The cleanup direction for ambiguous or under-specified language rules is documented in [language-redesign.md](./language-redesign.md).
The current project manifest and project-level command model is documented in [projects-and-packages.md](./projects-and-packages.md).
Source-declared native dependencies are documented in [native-linking.md](./native-linking.md).

## Current source model

The scaffold supports:

- name-first declarations,
- `::` for non-reassignable bindings and item definitions,
- `:=` for reassignable bindings with inferred type,
- `: Type : value` for explicit non-reassignable nonmut typed bindings,
- `: Type = value` for explicit reassignable nonmut typed bindings,
- `: mut Type = value` for explicit mutable typed bindings,
- `struct` items,
- `error` items,
- `proc` items,
- `match` for branch control,
- `while`,
- `for` ranges,
- option values with `?T`,
- error unions with `E!T`,
- `try`, `catch`, and `orelse`,
- field access with `.` and field assignment,
- typed struct value literals with `Type.{ ... }`,
- builtins that always start with `@`,
- builtin imports through `@import("...")`,
- `;` comments until end of line,
- newline-delimited statements,
- `bool`, sized integers, pointer types, slice types, unknown-length array types, and `string`.

The intended next step is to tighten the language rules that are already taking
shape:

- one place-expression model for assignments, address-taking, fields, and indexes,
- exhaustive matching for closed domains,
- explicit failure handling for options and error unions,
- compiler-known effects for allocation, collection, FFI, comptime, and failure.

## Declaration shape

The language is intentionally name-first.

```ysa
value :: 1
counter := 1
typed_value : i64 = 1
constant_value : i64 : 1
point : mut Vec2 = input
self_ty :: @Self

main :: proc(
    input: mut Vec2,
) i64 {
    return input.x
}

Vec2 :: struct {
    x : i64,
    y : i64,
}
```

This keeps bindings, procedures, and types visually aligned around `name ...`.

Procedure parameters are immutable by default. A parameter must be marked explicitly if the procedure intends to mutate through it:

```ysa
translate :: proc(
    point: mut Vec2,
    dx: i64,
    dy: i64,
) {
    point.x = dx
    point.y = dy
}
```

## Mutability rule

Bindings are non-reassignable and nonmut by default.

YSA distinguishes reassignability, binding mutability, and pointer referent
mutability.
Reassignability controls whether a binding can receive a new whole value.
Binding mutability controls writes to owned value fields.
Pointer referent mutability controls writes through a pointer.
Slice and unknown-length array view mutability controls writes through indexes.

The binding rule applies to nested value access:

```ysa
point :: value
point.x = 1 ; rejected
```

Mutation must start from a mutable root binding:

```ysa
point : mut Vec2 = value
point.x = 1 ; allowed by the semantic model
```

If inference is incomplete or you want to be explicit without allowing reassignment, use:

```ysa
value : i64 : 1
```

If you want a typed binding that can be reassigned but cannot be mutated through,
use:

```ysa
value : i64 = 1
value = 2
value.field = 3 ; rejected
```

This is intentionally encoded in type checking already, so later MIR and borrow or alias rules do not need to rediscover it from syntax.

Pointer writes are checked through the pointer type:

```ysa
readonly : ^i32
writable : ^mut i32
```

Writing through `readonly` is rejected even if the binding itself is mutable.
Writing through `writable` still requires the expression being assigned through
to be a valid place.

Sequence element writes are checked through the view type:

```ysa
alloc :: @createAlloc(.c_alloc)
readonly_items : []i32 = alloc.alloc(i32, 4)
writable_items : []mut i32 = alloc.alloc(i32, 4)
unknown_items : [*]mut i32

readonly_items[0] = 1 ; rejected
writable_items[0] = 1 ; allowed
unknown_items[0] = 1 ; allowed
```

All assignment targets should be checked through one place-expression model.
That model covers local bindings, fields, dereferences, and indexes. Temporaries
and call results are not valid assignment targets.

Assignment diagnostics should name the rule that failed and point at the
assignment target:

- non-reassignable root assignment suggests declaring with `:=` or `: Type =`,
- field or fixed-array index mutation through a nonmut root suggests
  `name : mut Type = value`,
- writes through read-only pointers, slices, or unknown-length array views
  suggest a `mut` pointer, slice, or unknown-length array view.

## Trailing commas

Trailing commas are always allowed in multiline lists such as:

- struct fields,
- procedure parameter lists.

The intended formatting rule is: if a list uses trailing commas, each element lives on its own line.

For procedure parameters, mutability is written on the type side:

```ysa
main :: proc(
    input: mut i64,
) i64 {
    return input
}
```

The current formatter command is:

```text
ysa fmt <file.ysa>
```

## Control Flow

YSA uses statement-level control flow today:

- `match`,
- `while`,
- `for` ranges,
- `break` and `continue`,
- `defer` cleanup blocks.

`if` remains a good future addition for simple boolean branching, but `match`
already covers the current implemented branch model.

`defer` registers a block to run when the current block exits. Deferred blocks
run in last-in-first-out order. On `return`, the return value is evaluated first,
then active deferred blocks run, then the function returns the captured value.
Control transfer from inside a deferred block is rejected: `return`, `try`,
`break`, `continue`, and `give` cannot escape cleanup code.

```ysa
resource : mut Resource = acquire()
defer {
    resource.release()
}
```

A non-`void` procedure must return on every reachable path. Statements after a
guaranteed `return`, exhaustive terminating `match`, or non-breaking
`while true` loop are errors rather than silently omitted during lowering.

Expression statements may only have type `void`. Discarding any other ordinary
value must be written explicitly:

```ysa
_ = compute_value()
```

An error union cannot be discarded this way. It must be handled with `catch` or
an exhaustive `match`, propagated with `try`, or returned as a compatible error
union.

## Match

`match` is currently a statement-level branch control form.

The supported pattern set today is:

- `true` / `false`
- integer literals
- string literals
- option and error-union variants such as `.some`, `.none`, `.ok`, and `.err`
- tag variants such as `.name`
- payload capture with `|name|`
- `_`

Arms currently use explicit blocks:

```ysa
match value {
    true => {
        return 1
    }
    _ => {
        return 0
    }
}
```

For now, a `match` must include `_` unless it is exhaustive for the matched
closed domain. Closed domains include `bool`, options, error unions, and
payloadless tags.

Payload capture is explicit:

```ysa
match result {
    .ok |value| => {
        return value
    }
    .err |err| => {
        return 0
    }
}
```

The compiler should not infer a payload binding from a bare variant pattern.

## Options And Error Unions

Failure is represented with values, not exceptions.

```ysa
maybe : ?i32 = Some(7)
value := maybe orelse 2
```

`?T` is an optional value. Code must handle the missing case with `orelse`,
`match`, propagation, or by returning an optional result itself.

```ysa
MyError :: error {
    not_found,
}

parse :: proc(flag: bool) MyError!i32 {
    match flag {
        true => {
            return 7
        }
        false => {
            return MyError.not_found
        }
    }
}
```

`E!T` is an error union. Code must handle or propagate the error side with
`try`, `catch`, `match`, or by returning a compatible error union.

Unhandled option and error-union values are type errors.

## Struct Values

Runtime struct values use a typed literal form distinct from anonymous `struct { ... }` type expressions:

```ysa
point : Vec2 = Vec2.{
    x: 1,
    y: 2,
}
```

## Builtins

Builtin names always start with `@`, similar to Zig.

```ysa
self_ty :: @Self
```

`@Self` is the intended spelling for the nearest enclosing type container.
It is type-only: inside a `struct`, it names that struct type; at plain file/module scope it should be invalid.

Builtin module imports currently use:

```ysa
std :: @import("std")
debug :: std.debug
```

The local binding name is only an alias. Canonical module identity comes from the imported module key, not from the alias.

Non-builtin imports must use a relative `.ysa` path:

```ysa
math :: @import("./math.ysa")
parent :: @import("../shared/math.ysa")
```

Bare names are reserved for builtin imports such as `std`.

Arithmetic operators are explicit about the value domain:

```ysa
count : i32 = a + b          // checked integer add, panics on overflow
wrapped : i32 = a +% b       // explicit wrapping integer add
scaled : f32 = x *. factor   // floating-point multiply
close : bool = scaled <. max // floating-point ordered comparison
mask : u32 = bits bAnd 255   // explicit bitwise operation
```

Plain `+`, `-`, `*`, `/`, and `%` are integer operators. They check overflow
or invalid arithmetic and panic with a source location at runtime. `+%`, `-%`,
and `*%` are the explicit wrapping forms. Floating-point arithmetic must use
`+.`, `-.`, `*.`, `/.`, and `%.`; floating-point comparisons must use `==.`,
`<.`, `<=.`, `>.`, and `>=.`. Bitwise operators keep word-like spellings:
`bAnd`, `bOr`, `bXor`, `bShl`, `bShr`, `bRotL`, and `bRotR`.
Shift counts must be smaller than the integer bit width. Invalid constant counts
are compile errors; invalid runtime counts trap with a source location. Rotates
retain their modulo-width behavior because their spelling is explicitly a
rotation operation.

Explicit conversions use purpose-specific builtins:

```ysa
small : u8 = @intCast(u8, value)      // checked, traps out of range
low   : u8 = @truncate(u8, value)     // explicit low-bit truncation
view  :: @ptrCast([*]mut i32, items)  // explicit pointer/view shape change
```

There is no generic cast builtin. Numeric conversions that can change value must
use `@intCast` or `@truncate`; slice-to-unknown-array conversion must use
`@ptrCast`.

`@intCast(T, value)` requires an integer target type and an integer value. It
preserves the numeric value. If the value does not fit in `T`, runtime execution
traps with a source location.

`@truncate(T, value)` requires an integer target type that is narrower than the
source integer type. It keeps the low bits that fit in `T`. For signed targets,
the kept bit pattern is interpreted as a signed two's-complement value; for
example `@truncate(i8, 255u64)` produces `-1`.

`@ptrCast([*]T, slice)` drops the slice length and returns an unknown-length
array view over the same storage. It does not create storage and does not make
the reverse conversion possible, because `[*]T` has no length.

Memory builtins are explicit and typed:

```ysa
@memCopy(dst, src)       // copy all of src into dst, no overlap
@memCopyN(dst, src, n)   // copy n elements from the left
@memSet(dst, value)      // fill a mutable slice with value
```

`@memCopy` and `@memCopyN` require matching slice element types and a mutable
destination slice. Runtime execution traps when the source or destination is too
short. Non-empty overlapping copies trap instead of producing unclear behavior.
`@memSet` requires a mutable destination slice and a value compatible with the
slice element type.

Heap allocation is intended to stay explicit and allocator-directed:

```ysa
make :: proc() {
    alloc :: @createAlloc(.c_alloc)
    single :: alloc.create(i32)
    many :: alloc.alloc(i32, 4)
}
```

- `@createAlloc(.c_alloc)` creates an allocator handle from a raw policy tag
- raw allocator policies are currently `.c_alloc`, `.arena_alloc`, and `.stack`
- raw allocator policies only appear where an allocator policy is expected
- `alloc.create(T)` allocates one zero-initialized `T`
- `alloc.alloc(T, len)` allocates `len` zero-initialized items
- `alloc.realloc(items, new_len)` reallocates a slice and returns the replacement slice
- `alloc.alloc(T, 10)` means "allocate a slice of 10 `T` values", not "create a `[10]T` fixed array"
- `gc.allocator()` produces GC-managed reference kinds
- `.c_alloc`, `.arena_alloc`, and `.stack` produce raw reference kinds
- `gc.collect()` is valid
- `.arena_alloc` and `.stack` handles do not support per-allocation reallocation
- `.c_alloc` handles support per-allocation free
- `.stack` is currently local-only: it is rejected in struct fields, procedure parameters, and procedure return types
- the leading `.` is inferred-member syntax and allocator policy members resolve only in allocator-policy-expected contexts

Precise allocator-aware reference types use bracketed surface syntax:

```ysa
alloc :: @createAlloc(.c_alloc)
heap_items : [](.c_alloc)mut i32 = alloc.alloc(i32, 4)
gc :: @createGC()
managed    : []mut i32 = gc.allocator().alloc(i32, 4)
stack_alloc :: @createAlloc(.stack)
local_ptr  : ^(.stack)i32 = stack_alloc.create(i32)
ztext      : [:0]u8
cbytes     : ^(.c_alloc)mut u8
unknown    : [*]u8
```

`[*]T` is an unknown-length array view, not a pointer. It can be indexed, but it
has no `.len`, no `.ptr`, and no dereference operation. Diagnostics should call
this out directly so users do not confuse `[*]T` with `^T`.

Slice-to-unknown-length-array conversion is explicit:

```ysa
alloc :: @createAlloc(.c_alloc)
items :: alloc.alloc(i32, 4)
unknown :: @ptrCast([*]mut i32, items)
```

The reverse conversion is rejected because `[*]T` has no length.

Owned strings should live in `std`, not as magical builtin owning objects.
Builtin `string` remains the view type, and explicit zero-terminated byte slices use `[:0]u8`.
- `gc.collect()`

The native implementation is an exact, nonmoving concurrent mark/sweep collector
driven by LLVM statepoints and stack maps on Linux `x86_64` and Linux `aarch64`.
Collection uses short initial and final safepoint rendezvous; mutators run while
the marker drains the gray set. Heap GC edges use atomic acquire/release access
and an insertion barrier.

Deallocation should also stay explicit and allocator-directed:

- `alloc.free(value)` is the per-allocation deallocation operation for `.c_alloc` handles
- `gc.allocator().free(value)` is invalid because GC owns lifetime
- `arena.free(value)` is invalid because arena lifetime is bulk-managed rather than per-allocation

Reallocation should also stay explicit and return a replacement value:

- `alloc.realloc(items, new_len)` returns a replacement slice and frees the old raw allocation for `.c_alloc`
- `gc.allocator().realloc(items, new_len)` returns a replacement slice and leaves the old allocation for GC
- callers must assign the result back; the old slice value must be treated as invalid after successful reallocation

Generated types can now accept allocator-valued comptime arguments too.
But container design should not force one allocator for the whole type.

Fields may intentionally erase allocator policy in their declared type:

- `items: []T` can hold storage created with `.c_alloc`, `.arena_alloc`, or `gc.allocator()`
- the allocator handle used for `realloc` or `free` is then the authoritative operation policy
- this lets one container hold multiple fields with different allocation strategies

Precise allocator-aware references use the same surface type family with an
allocator annotation, such as `^(.c_alloc)T`, `[](.c_alloc)T`, and
`[*](.c_alloc)T`. The erased forms are `^T`, `[]T`, and `[*]T`.
That gives YSA a clean way to support both:

- policy-specific fields when the exact allocator matters,
- erased fields when a container wants to store values from multiple allocation strategies.

Current limitation:

- methods declared inside a returned anonymous struct are not yet a clean supported pattern
- today, container operations like `append` should still live as separate procedures or inline code until generated-container methods are implemented cleanly

## Memory And Sequence Types

YSA reserves a family of sequence spellings with distinct meanings:

- `[]T` is a slice: pointer plus runtime length.
- `[N]T` is a fixed-length array: inline storage for exactly `N` elements.
- `[*]T` is an unknown-length array view: indexable storage without runtime length.
- `[:0]T` is a zero-terminated slice: slice semantics plus sentinel guarantee.

`[]` should always mean slice.
`^` should always mean pointer.
Fixed arrays use value mutability: `items : [3]i32 = [1, 2, 3]` permits
`items[0] = 7`, while `items : [3]i32 : [1, 2, 3]` does not.

The detailed source-of-truth design is in [memory-and-sequence-types.md](./memory-and-sequence-types.md).

## Protocols And IO

Protocols are the intended interface mechanism for YSA. A protocol declares the
methods a concrete type must provide:

```ysa
Writer :: protocol {
    write :: proc(self: ^mut Self, io: Io, bytes: []u8) Error!u64
    flush :: proc(self: ^mut Self, io: Io) Error!void
}
```

Protocols can be used as static constraints on type parameters:

```ysa
copy :: proc(W: @conforms(Writer), writer: ^mut W) void {
}
```

Generic proc parameters are compile-time parameters. When runtime code calls a
generic proc, it must pass concrete compile-time type arguments, and the
compiler specializes the proc before MIR/backend lowering. There are no
unspecialized runtime generic values.

Dynamic protocol values should be explicit with `@protocol(Writer)`.

Standard IO should follow the same explicit-capability rule as allocation:
code that allocates receives an `Allocator`, and code that performs IO receives
an `Io`. Files, sockets, timers, sleeps, waits, and locks should receive `Io`
so the caller can choose synchronous, threaded, or evented execution.
File and directory handles live in `std.file`; `std.io` owns concurrency,
timeouts, cancellation, futures, and stream protocols.
The implementation belongs in YSA std code over explicit platform primitives;
there is no hidden compiler or runtime implementation of `std.io`.
Reads may complete short, and `0` bytes means EOF when no bytes were read.
Writes may complete short. Exact/all helpers loop until complete and report
`std.io.Error.broken_pipe` when the stream reaches EOF or stops making progress
before the requested operation is complete.

The detailed source-of-truth design is in [io-and-protocols.md](./io-and-protocols.md).

## Struct Layout

Plain `struct` uses C-style layout by default:

- fields stay in source order,
- padding is inserted according to field alignment,
- overall size is rounded up to the struct alignment.

The current implemented native targets are Linux `x86_64` and Linux `aarch64`.
On both of those targets, pointers, `i64`, and `u64` are 8-byte values with 8-byte alignment.

## Modules And Structs

YSA is moving toward one container model:

- each source file is a module container,
- each `struct` is a type container,
- both are accessed with `.`,
- fields and container members share surface syntax but use different semantic lookup rules.

That design is specified in [modules-and-containers.md](./modules-and-containers.md).
