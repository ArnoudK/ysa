# YSA Type Functions And Generated Types

This document defines how YSA should support compile-time type construction.

It is the source of truth for:

- the builtin meta-type `type`,
- type-valued parameters,
- procedures that return `type`,
- anonymous `struct { ... }` type expressions,
- deterministic instantiation of generated types,
- how generated types become canonical containers during elaboration.

The main goal is to support patterns like:

```ysa
ArrayList :: comptime proc(
    T: type,
) type {
    return struct {
        items: []T, ; capacity-sized storage
        len: usize, ; current usage
    }
}
```

and then use them as normal types:

```ysa
IntList :: ArrayList(i32)
```

## Core Rule

`type` is a real builtin type.

Values of type `type` are compile-time type values.

That means all of these can eventually be values of type `type`:

- builtin scalar types such as `i32`,
- named user types such as `Vec2`,
- pointer and slice types such as `^u8` and `[]T`,
- generated anonymous container types such as `struct { ... }`.

This is not syntax sugar.
It is a semantic part of the language.

## Type Parameters

A procedure parameter declared as `name: type` is a compile-time-only type parameter.

Example:

```ysa
ArrayList :: comptime proc(
    T: type,
) type {
    ...
}
```

Rules:

- `T` is available in comptime and type-producing contexts,
- `T` is not a runtime value,
- calls to such procedures must be resolved during elaboration when a resulting type is needed,
- the argument passed for `T` must itself be a type value.

## Return Type `type`

A procedure returning `type` is a type function.

Example:

```ysa
ArrayList :: comptime proc(
    T: type,
) type {
    ...
}
```

Rules:

- the procedure body is evaluated in comptime mode,
- the result must be a valid value of type `type`,
- the procedure does not produce a runtime callable body in the normal sense,
- its result is reified into canonical semantic compiler objects during elaboration.

The important distinction is:

- a normal proc returns runtime values,
- a type function returns a type value,
- a type function call may cause generated declarations and containers to appear in the elaborated graph.

## Anonymous Struct Type Expressions

YSA should allow anonymous `struct { ... }` expressions in type-producing contexts.

Example:

```ysa
return struct {
    items: []T,
    len: usize,
}
```

This is not a value literal.
It is a type expression that produces a container type.

Rules:

- it is valid only where a `type` value is expected,
- its fields may reference compile-time type parameters such as `T`,
- it does not become a declaration merely by existing in syntax,
- it becomes a canonical generated type only when elaboration reifies it.

## Generated Type Reification

When a type function returns an anonymous `struct { ... }`, elaboration must:

1. compute a deterministic instantiation key,
2. create a canonical generated container identity,
3. create a canonical generated struct declaration,
4. insert that generated type into the elaborated declaration graph,
5. let final typing use that generated type like any other type.

That means `ArrayList(i32)` should not remain an unstructured anonymous type blob.
It must become a canonical generated type container with stable identity.

## Instantiation Identity

Generated type identity must be deterministic.

For a type function call such as:

```ysa
ArrayList(i32)
```

identity should be derived from:

- the originating declaration, here `ArrayList`,
- the canonicalized compile-time arguments, here `i32`,
- the module/container context if relevant.

It must not depend on:

- source formatting,
- local aliases,
- whichever file happened to start the build,
- temporary compiler allocation order.

Conceptually the canonical path should look like:

```text
src/collections.ysa::ArrayList::<i32>
```

or an equivalent hashed canonical form.

## Canonical Result Shape

The result of elaborating a type function call should be:

- a generated struct declaration head,
- a generated struct container,
- provenance pointing back to the originating type function call,
- an instantiation key.

That generated type then participates in the compiler exactly like a source-written type:

- it can appear in type positions,
- it can be hovered in the LSP,
- it can be navigated to through semantic provenance,
- it can later carry members through the same container model.

## Semantic Model

YSA should move toward these semantic additions:

- builtin meta-type:
  - `Type::Type`
- compile-time values:
  - `Value::Type(...)`
- anonymous struct type expression:
  - semantic expression kind for type-producing struct literals
- type function call instantiation:
  - deterministic `InstantiationKey`
- generated type provenance:
  - origin decl
  - origin module
  - origin span
  - type arguments

The compiler should not keep raw syntax around as the identity of a generated type.

## Elaboration Flow

Type function support should use the existing semantic phase split:

1. Declared
   - collect the source head of `ArrayList`
   - record that it accepts `T: type`
   - record that it returns `type`

2. Registration Request Collection
   - identify places where a type function must be evaluated
   - compute or schedule the comptime call

3. Elaborated
   - reify the returned anonymous struct into generated declarations and containers
   - attach canonical identity and provenance

4. Typed
   - final body typechecking sees `ArrayList(i32)` as a normal canonical type

This is why generated types must be created before final typechecking rather than during or after MIR lowering.

## Restrictions For The First Implementation

The first implementation should stay narrow.

Recommended initial support:

- top-level procs returning `type`,
- parameters of type `type`,
- anonymous `struct { ... }` return expressions,
- field types built from:
  - builtin types,
  - named types,
  - `[]T`,
  - `^T`
- deterministic canonical identity based on origin proc plus type arguments.

The first implementation should not try to support:

- arbitrary loops or complex control flow in type functions,
- arbitrary runtime side effects,
- generated method bodies,
- arbitrary user-defined declaration mutation,
- full generic metaprogramming all at once.

The initial target is enough to make `ArrayList(T)` and similar type builders real and correct.

## Interaction With Containers

Generated types follow the same container model as source types.

That means a generated anonymous struct type still becomes:

- a generated struct declaration,
- a generated struct container.

Future nested members or associated procs should attach to that generated container through the same elaboration path used for source-written `struct` containers.

## Interaction With LSP

The LSP should observe generated types from the elaborated graph.

That means:

- hover on `ArrayList(i32)` should resolve to the generated canonical type,
- go-to-definition should at minimum resolve to the originating type function and generated provenance,
- completion should see generated members once they exist,
- diagnostics should point back to both the call site and originating type function when needed.

This only works if type function instantiation is part of normal elaboration.

## Elaboration Path

Generated types should come from one mechanism only:

- `type` values,
- comptime procedure evaluation,
- anonymous `struct { ... }` type expressions,
- deterministic elaboration and reification.

There should be no separate compiler-reserved declaration-registration surface for users. If a generated declaration exists, it should exist because comptime evaluation produced it and elaboration reified it into the semantic graph.

## Recommended Next Implementation Order

1. Add builtin `type` to the type system.
2. Allow proc parameters and returns to use `type`.
3. Add semantic support for anonymous `struct { ... }` type expressions.
4. Add a minimal comptime evaluator for type-returning procs.
5. Reify returned anonymous structs into generated struct/container registrations.
6. Resolve type function calls through elaboration before final typing.

That is the minimal correct path to make examples like `ArrayList :: comptime proc(T: type) type` a real part of YSA.
