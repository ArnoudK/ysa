# YSA Language Direction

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
- `bool`, sized integers, pointer types, slice types, and `string`.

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
typed_value : isize = 1
constant_value : isize : 1
point : mut Vec2 = input
self_ty :: @Self

main :: proc(
    input: mut Vec2,
) isize {
    return input.x
}

Vec2 :: struct {
    x : isize,
    y : isize,
}
```

This keeps bindings, procedures, and types visually aligned around `name ...`.

Procedure parameters are immutable by default. A parameter must be marked explicitly if the procedure intends to mutate through it:

```ysa
translate :: proc(
    point: mut Vec2,
    dx: isize,
    dy: isize,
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
Slice view mutability controls writes through slice indexes.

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
value : isize : 1
```

If you want a typed binding that can be reassigned but cannot be mutated through,
use:

```ysa
value : isize = 1
value = 2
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

Slice element writes are checked through the slice view type:

```ysa
readonly_items : []i32 = @alloc(.c_alloc, i32, 4)
writable_items : []mut i32 = @alloc(.c_alloc, i32, 4)

readonly_items[0] = 1 ; rejected
writable_items[0] = 1 ; allowed
```

All assignment targets should be checked through one place-expression model.
That model covers local bindings, fields, dereferences, and indexes. Temporaries
and call results are not valid assignment targets.

## Trailing commas

Trailing commas are always allowed in multiline lists such as:

- struct fields,
- procedure parameter lists.

The intended formatting rule is: if a list uses trailing commas, each element lives on its own line.

For procedure parameters, mutability is written on the type side:

```ysa
main :: proc(
    input: mut isize,
) isize {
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
- `for` ranges.

`if` remains a good future addition for simple boolean branching, but `match`
already covers the current implemented branch model.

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

Heap allocation is intended to stay explicit and allocator-directed:

```ysa
make :: proc(comptime A: Allocator) {
    single :: @create(A, i32)
    many :: @alloc(A, i32, 4)
}
```

- allocator policy is passed as a comptime-known argument
- `Allocator` is a builtin comptime type
- allocator policies are currently `.c_alloc`, `.arena_alloc`, `.gc_alloc`, and `.stack`
- `@create(A, T)` allocates one zero-initialized `T`
- `@alloc(A, T, len)` allocates `len` zero-initialized items
- `@realloc(A, items, new_len)` reallocates a slice and returns the replacement slice
- `@alloc(A, T, 10)` means "allocate a slice of 10 `T` values", not "create a `[10]T` fixed array"
- `.gc_alloc` produces GC-managed reference kinds
- `.c_alloc`, `.arena_alloc`, and `.stack` produce raw reference kinds
- `@collect(.gc_alloc)` is valid
- `@realloc(.arena_alloc, ...)` and `@realloc(.stack, ...)` are rejected
- `@free(.c_alloc, value)` is valid
- `.stack` is currently local-only: it is rejected in struct fields, procedure parameters, and procedure return types
- the leading `.` is intended to line up with future enum-like member resolution, with allocator members initially resolving only in `Allocator`-expected contexts

Precise allocator-aware reference types use bracketed surface syntax:

```ysa
heap_items : [](.c_alloc)mut i32 = @alloc(.c_alloc, i32, 4)
managed    : [](.gc_alloc)mut i32 = @alloc(.gc_alloc, i32, 4)
local_ptr  : ^(.stack)i32 = @create(.stack, i32)
ztext      : [:0]u8
cbytes     : [*:0](.c_alloc)mut u8
```

Owned strings should live in `std`, not as magical builtin owning objects.
Builtin `string` remains the view type, and explicit zero-terminated byte slices use `[:0]u8`.
- `@collect(.gc_alloc)`

The current native implementation is an exact stop-the-world collector driven by LLVM safepoints and stack maps on Linux `x86_64` and Linux `aarch64`.

Deallocation should also stay explicit and allocator-directed:

- `@free(.c_alloc, value)` should be the per-allocation deallocation builtin
- `@free(.gc_alloc, value)` should be rejected because GC owns lifetime
- `@free(.arena_alloc, value)` should be rejected because arena lifetime is bulk-managed rather than per-allocation

Reallocation should also stay explicit and return a replacement value:

- `@realloc(.c_alloc, items, new_len)` returns a replacement slice and frees the old raw allocation
- `@realloc(.gc_alloc, items, new_len)` returns a replacement slice and leaves the old allocation for GC
- callers must assign the result back; the old slice value must be treated as invalid after successful reallocation

Generated types can now accept allocator-valued comptime arguments too.
But container design should not force one allocator for the whole type.

Fields may intentionally erase allocator policy in their declared type:

- `items: []T` can hold storage created with `.c_alloc`, `.arena_alloc`, or `.gc_alloc`
- the explicit allocator argument on `@realloc(A, ...)` and `@free(A, ...)` is then the authoritative operation policy
- this lets one container hold multiple fields with different allocation strategies

The intended precise type constructors are:

- `@ptr(T, A)`
- `@slice(T, A)`

with `^T` and `[]T` acting as erased pointer/slice forms.
That gives YSA a clean way to support both:

- policy-specific fields when the exact allocator matters,
- erased fields when a container wants to store values from multiple allocation strategies.

Current limitation:

- methods declared inside a returned anonymous struct are not yet a clean supported pattern
- today, container operations like `append` should still live as separate procedures or inline code until generated-container methods are implemented cleanly

## Memory And Sequence Types

YSA reserves a family of sequence spellings with distinct meanings:

- `[]T` is a slice: pointer plus runtime length.
- `[*]T` is a many-pointer: pointer without stored length.
- `[N]T` is a fixed-length array: inline storage for `N` elements.
- `[:0]T` is a zero-terminated slice: slice semantics plus sentinel guarantee.

`[]` should always mean slice.
Future sequence forms should extend this family, not redefine it.

The detailed source-of-truth design is in [memory-and-sequence-types.md](./memory-and-sequence-types.md).

## Struct Layout

Plain `struct` uses C-style layout by default:

- fields stay in source order,
- padding is inserted according to field alignment,
- overall size is rounded up to the struct alignment.

The current implemented native targets are Linux `x86_64` and Linux `aarch64`.
On both of those targets, pointers, `isize`, and `usize` are 8-byte values with 8-byte alignment.

## Modules And Structs

YSA is moving toward one container model:

- each source file is a module container,
- each `struct` is a type container,
- both are accessed with `.`,
- fields and container members share surface syntax but use different semantic lookup rules.

That design is specified in [modules-and-containers.md](./modules-and-containers.md).
