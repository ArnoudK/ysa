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

## Current source model

The scaffold supports:

- name-first declarations,
- `::` for non-reassignable bindings and item definitions,
- `:=` for reassignable bindings with inferred type,
- `: Type : value` for explicit non-reassignable typed bindings,
- `: mut Type : value` for explicit mutable typed bindings,
- `struct` items,
- `proc` items,
- `match` for branch control,
- field access with `.` and field assignment,
- typed struct value literals with `Type.{ ... }`,
- builtins that always start with `@`,
- builtin imports through `@import("...")`,
- `;` comments until end of line,
- newline-delimited statements,
- `bool`, sized integers, pointer types, slice types, and `string`.

The intended next step is to add:
- richer match patterns,
- call lowering through MIR,
- fuller control-flow constructs on the same CFG foundation.

## Declaration shape

The language is intentionally name-first.

```ysa
value :: 1
counter := 1
typed_value : isize : 1
point : mut Vec2 : input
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

Bindings are immutable by default.

That rule currently applies to nested access as well:

```ysa
point :: value
point.x = 1 ; rejected
```

Mutation must start from a mutable root binding:

```ysa
point : mut Vec2 : value
point.x = 1 ; allowed by the semantic model
```

If inference is incomplete or you want to be explicit without allowing reassignment, use:

```ysa
value : isize : 1
```

This is intentionally encoded in type checking already, so later MIR and borrow or alias rules do not need to rediscover it from syntax.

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

## Match

`match` is currently a statement-level branch control form.

The supported pattern set today is:

- `true` / `false`
- integer literals
- string literals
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

For now, a `match` must include `_` unless it is exhaustive for `bool`.

## Struct Values

Runtime struct values use a typed literal form distinct from anonymous `struct { ... }` type expressions:

```ysa
point : Vec2 : Vec2.{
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

## Struct Layout

Plain `struct` uses C-style layout by default:

- fields stay in source order,
- padding is inserted according to field alignment,
- overall size is rounded up to the struct alignment.

The current implemented default target model is `x86_64`, so pointers, `isize`, and `usize` are 8-byte values with 8-byte alignment.

## Modules And Structs

YSA is moving toward one container model:

- each source file is a module container,
- each `struct` is a type container,
- both are accessed with `.`,
- fields and container members share surface syntax but use different semantic lookup rules.

That design is specified in [modules-and-containers.md](./modules-and-containers.md).
