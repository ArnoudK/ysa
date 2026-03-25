# YSA Modules And Containers

This document defines how modules and `struct` containers work in YSA.

It is the source of truth for:

- file-level modules,
- `struct` containers,
- member lookup,
- the relationship between fields and members,
- `@Self` inside type containers,
- canonical container identity and mangling.

The design goal is Zig-like uniformity:

- source files act as containers,
- `struct` declarations also act as containers,
- both use `.` member access,
- tooling can resolve them through one container model.

## Core Rule

YSA has one container model with two container kinds:

- module containers,
- type containers.

A module container comes from a source file.
A type container currently comes from a `struct` declaration.

Both kinds can contain declarations.
Both kinds are accessed with `.`.

This means these two shapes are intentionally parallel:

```ysa
math.add
Vec2.zero
```

The compiler should treat both as container member lookup, not as unrelated features.

## File Modules

Each source file defines one module container.

The file top level is the body of that module container. Top-level declarations are members of the file's module:

```ysa
Vec2 :: struct {
    x : isize,
    y : isize,
}

length_squared :: proc(
    value: Vec2,
) isize {
    return value.x
}
```

In this file, `Vec2` and `length_squared` are members of the file module.

YSA does not need an explicit `module {}` surface form to start. The source file already provides the module container.

## Struct Containers

A `struct` introduces:

- a concrete named type,
- a type container attached to that type.

That means `struct` members can include:

- fields,
- nested declarations,
- future associated procedures,
- future nested types.

The important distinction is:

- fields belong to values of the struct type,
- container members belong to the struct container itself.

These use the same `.` syntax at the surface, but they are different semantic lookups.

## One Syntax, Two Lookups

YSA uses `.` for both:

- container member lookup,
- value field lookup.

Examples:

```ysa
math.add
Vec2.zero
point.x
```

These are resolved in different semantic spaces:

- `math.add` resolves `add` as a member of the `math` module container,
- `Vec2.zero` resolves `zero` as a member of the `Vec2` type container,
- `point.x` resolves `x` as a field on the value `point`.

This separation should be explicit in the compiler:

- container members are looked up from a `ContainerId`,
- fields are looked up from a `TypeId`.

That gives LSP, REPL, and semantic analysis one clean lookup model without conflating fields and namespace members.

## Top-Level And Nested Declarations

The current direction is:

- top-level declarations are module members,
- nested declarations inside `struct` bodies are type members.

Examples of intended future shape:

```ysa
Vec2 :: struct {
    x : isize,
    y : isize,

    zero :: proc() Vec2 {
        return Vec2{}
    }
}
```

This should later allow:

```ysa
origin :: Vec2.zero()
```

Nested container members are part of the long-term design, even if the parser or semantic layer has not fully implemented them yet.

## Modules Are Not Runtime Values

Modules and structs are intentionally similar, but they are not identical.

Module containers:

- are namespaces,
- are not runtime values,
- are not instantiable.

Struct containers:

- name real types,
- may be instantiable,
- may also provide container members.

This distinction keeps the language coherent while still giving modules and types one consistent member-access model.

## `@Self`

`@Self` is type-only.

It resolves to the nearest enclosing type container.

That means:

- inside a `struct`, `@Self` is that struct type,
- inside a file/module with no enclosing type container, `@Self` is invalid.

This is intentionally narrower than "nearest module or type".

The reason is simple:

- `@Self` should always produce a type,
- module containers are namespaces, not types.

That keeps builtin meaning crisp for type checking, completions, hover, and later compile-time evaluation.

## Imports

The intended import model should follow the same container idea:

- importing a source file yields its module container,
- members are then accessed with `.`.

That keeps imports aligned with the rest of the language:

```ysa
math.add
```

The exact surface syntax for imports is still open. The semantic model is not:

- imports should produce module containers,
- module containers participate in the same member lookup system as type containers.

The current implemented builtin import form is:

```ysa
std :: @import("std")
debug :: std.debug
```

This currently resolves builtin modules first. The imported module keeps its own canonical identity regardless of the local alias.

For non-builtin imports, the current rule is:

- the import string must start with `.`
- the import string must end with `.ysa`

Examples:

- `@import("./math.ysa")`
- `@import("../shared/math.ysa")`

Bare import names are reserved for builtin modules such as `std`.

## Compiler Model

The compiler should represent containers explicitly.

The recommended semantic shape is:

- `ContainerId`
- `ContainerKind::Module`
- `ContainerKind::Struct`

And distinct lookup paths:

- `members(container_id)`
- `fields(type_id)`

That separation matters for:

- type checking,
- compile-time lookup,
- hover,
- go-to-definition,
- completion,
- future imports and nested declarations.

## Canonical Identity And Mangling

Container identity should not depend on the entry file that happened to start the build.

The compiler should use three layers:

- semantic IDs such as `ModuleId`, `ContainerId`, and `DeclId`,
- a canonical path for stable textual identity,
- local source names and import aliases for user-facing lookup.

The canonical path shape is:

- module key,
- nested container or declaration segments,
- optional instantiation suffix for comptime-generated entities.

Examples:

- `src/math.ysa::Vec2`
- `src/math.ysa::Vec2::zero`
- `builtin:std::mem`
- `repl:cell:12::Result`
- `src/array.ysa::Array::specialized_hash`

The important rule is that import aliases do not define canonical identity.

For example, both of these should resolve to the same imported module identity:

```ysa
std :: @import("std")
core_std :: @import("std")
```

The canonical module key should come from the imported module itself, not from the local binding name.

### Module Keys

The compiler should distinguish module origins explicitly:

- source modules: normalized source path or package-relative path
- builtin modules: reserved keys such as `builtin:std`
- synthetic modules: REPL cells, generated units, or other compiler-created modules

### Comptime-Generated Containers

Comptime-generated containers and declarations should keep the canonical path of their origin and append a deterministic instantiation suffix.

That suffix should be derived from canonicalized comptime inputs, not from pretty-printed source text.

This keeps identity stable across:

- formatting changes,
- import alias changes,
- different entrypoints building the same module graph,
- LSP and REPL sessions using the same compiler core.

## Current Implementation Status

The current compiler already has:

- file top-level declarations,
- `struct` declarations,
- field lookup on struct values,
- reserved `@Self` builtin syntax.

It does not yet fully implement:

- nested declarations inside `struct`,
- module imports,
- container-member semantic lookup,
- `@Self` semantic resolution tied to enclosing type containers.

Those should be implemented against this document rather than added ad hoc.
