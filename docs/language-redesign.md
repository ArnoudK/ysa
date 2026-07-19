# YSA Language Redesign Notes

This document records language points that should be tightened before YSA grows
more syntax. Version 0 can break source compatibility, so the right choice is to
remove unclear behavior instead of carrying compatibility shims.

The main direction is:

- one meaning for each surface construct,
- explicit effects for allocation, failure, and mutation,
- compiler-known source locations for every rejected case,
- no fallback interpretation when syntax could mean two things.

## Binding And Mutation

YSA should keep default field/value immutability, but the compiler model should
distinguish two facts:

- whether a binding can be reassigned,
- whether the value reached through that binding can be mutated.

The surface rule should be:

- `name :: value` creates a non-reassignable nonmut binding with inferred type.
- `name : Type : value` creates a non-reassignable nonmut binding with explicit type.
- `name := value` creates a reassignable binding with inferred type.
- `name : Type = value` creates a reassignable nonmut binding with explicit type.
- `name : mut Type = value` creates a mutable binding with explicit type.

For value types, mutating a field requires a mutable root binding. A
reassignable nonmut binding can be assigned a new whole value, but its fields
cannot be written through.

```ysa
point : mut Vec2 = input
point.x = 1
items : mut [3]i32 = [1, 2, 3]
items[0] = 7
```

For pointer types, mutability of the pointed-to value remains part of the pointer
type:

```ysa
readonly : ^i32
writable : ^mut i32
```

For slice and unknown-length array views, mutability of the elements reached
through the view is part of the sequence type:

```ysa
readonly_items : []i32
writable_items : []mut i32
precise_items  : [](.c_alloc)mut i32
unknown_items  : [*]mut i32
```

That gives the compiler one clean rule:

- reassignability controls assignment to the binding itself,
- binding mutability controls mutation of owned value fields,
- pointer referent mutability controls writes through a pointer,
- sequence view mutability controls writes through indexes,
- address-taking should preserve the mutability fact of the source place.

The compiler should reject attempts to write through immutable places with a
diagnostic at the assignment target, not at the whole statement. Diagnostics
should distinguish:

- assignment to a non-reassignable root,
- field or fixed-array index mutation through a nonmut root,
- writes through read-only pointer, slice, or unknown-length array views.

## Place Expressions

Assignments, address-taking, field writes, and index writes should all be checked
through one place-expression model.

Valid places are:

- local bindings,
- field chains rooted in a valid place,
- dereferences of writable pointers,
- indexes into writable slices, arrays, or unknown-length arrays.

Invalid places include:

- temporaries,
- procedure call results,
- fields reached from immutable roots,
- indexes into readonly views.

`[*]T` is not a pointer form. It is a distinct unknown-length array view and the
only operation it exposes is indexing.

Conversions between sequence shapes should use explicit builtins. `@ptrCast([*]T,
slice)` may drop a slice length when the element and mutability rules match.
The compiler should reject implicit `[]T` to `[*]T` conversion, `[*]T` to `[]T`,
and `[*]T` to `^T`.

This avoids separate special cases such as "field assignment works differently
from index assignment". If an expression cannot name storage, the compiler should
reject it directly.

## Control Flow

YSA should use a small set of control-flow constructs with statement-oriented
semantics first:

- `if` for simple boolean branching,
- `match` for destructuring and exhaustive branch control,
- `while` for condition loops,
- `for` for ranges and sequence iteration.
- `break` and `continue` for loop exits and skips,
- `defer` for block-scoped cleanup.

Deferred blocks run in last-in-first-out order when their enclosing block exits.
For `return`, the return expression is evaluated before active defers run.
Deferred blocks cannot transfer control with `return`, `try`, `break`,
`continue`, or `give`; cleanup must complete in the block that registered it.

Non-`void` procedures must return on every reachable path, and unreachable
statements are compile errors. Ordinary non-`void` values can only be discarded
with the explicit `_ = expression` statement. Error unions still require
`try`, `catch`, exhaustive `match`, or a compatible return.

`match` should become expression-capable later, but only after block typing is
stable. Until then, statement-level `match` is enough and should be exhaustive
for all closed domains:

- `bool`,
- option values,
- error unions,
- payloadless tag sets,
- future enum/tag types.

Open or hard-to-prove domains may use `_`, but `_` should not hide missing cases
for closed domains unless the user wrote it intentionally.

Pattern bindings should stay explicit:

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

The compiler should not infer payload capture from a bare variant name.

## Failure Values

YSA already has option and error-union syntax in tests. The design should keep
these as values, not exceptions:

- `?T` is either none or a `T`.
- `E!T` is either an `E` error value or a `T`.
- `orelse` handles option fallback.
- `try` propagates an error union.
- `catch` handles an error union locally.

The key rule is that unhandled failure is a type error. A function that receives
`?T` or `E!T` must unwrap, match, propagate, or return that failure shape.

This preserves the project rule that unexpected behavior should be rejected with
a clear diagnostic rather than converted into hidden control flow.

## Effects

YSA should not add a broad effect system yet, but the compiler should track a
small builtin effect set internally:

- can allocate,
- can free or reallocate,
- can collect,
- can call foreign code,
- can propagate failure,
- can run at comptime only.

These facts should be known by semantic analysis and MIR lowering. They do not
need source annotations at first, but builtins and extern declarations should
record them explicitly.

This gives LSP and diagnostics enough information to answer questions such as:

- "this call can allocate",
- "this call can safepoint",
- "this comptime-only procedure cannot be called at runtime",
- "this failure value is not handled".

## Allocation

Allocation stays explicit and allocator-directed.

The preferred builtin surface remains:

```ysa
alloc :: @createAlloc(.c_alloc)
ptr   :: alloc.create(T)
gc :: @createGC()
items :: gc.allocator().alloc(T, len)
items = gc.allocator().realloc(items, new_len)
alloc.free(ptr)
```

`alloc.alloc(T, len)` returns a writable slice view because it creates fresh
storage:

```ysa
items : []mut T = alloc.alloc(T, len)
```

The allocator handle is authoritative. The compiler should reject mismatches
when a precise allocator policy is known:

- freeing GC-managed storage is invalid,
- freeing `.arena_alloc` storage per allocation is invalid,
- reallocating `.arena_alloc` or `.stack` storage is invalid,
- using `.stack` in escaping positions is invalid.

The language should not add hidden allocation through string concatenation,
array growth, coercions, or formatting. Those features should be library
procedures that take an allocator.

## Coercions

Implicit coercions should be rare and specified one at a time.

Allowed target direction:

- precise pointer or slice to erased pointer or slice when the API chooses to
  erase allocator policy,
- fixed array to slice only when the operation is explicitly specified,
- integer widening only when it cannot change value.

Rejected by default:

- integer narrowing,
- signedness-changing integer coercions,
- raw pointer to GC reference,
- GC reference to raw FFI pointer without an explicit builtin or library call,
- string to byte slice without a named conversion.

When in doubt, reject and require a named conversion.

## Imports And Visibility

Imports should remain ordinary declarations that bind module containers:

```ysa
std :: @import("std")
math :: @import("./math.ysa")
```

Bare import names are reserved for builtin modules. User modules should use
relative `.ysa` paths until a package system exists.

Visibility should default to private when it is added. Public API should require
an explicit marker so module boundaries remain visible in source and in LSP
metadata.

## Compile-Time Execution

Comptime should stay deterministic and compiler-controlled.

Allowed comptime effects should initially be limited to:

- computing values,
- returning `type`,
- registering generated declarations through the elaboration interface.

Comptime code should not perform arbitrary file IO, environment reads, network
access, or wall-clock reads. If those are ever needed, they should be explicit
builtins with documented reproducibility rules.

## Builtins

All builtins keep the `@` prefix.

Builtin names are reserved for operations that require compiler knowledge:

- source/module identity,
- allocation and collection,
- FFI declarations,
- compile-time reflection,
- target or ABI information.

Library features that can be written in YSA should live in `std`, not as
builtins. This keeps the builtin surface small and keeps language behavior
auditable.

## Diagnostics Requirements

Every language rule above should have a diagnostic with:

- the exact source span,
- the reason the construct is rejected,
- the type or mutability fact that caused the rejection when relevant,
- a suggested rewrite when there is one obvious fix.

Examples:

- immutable field write: point at `point.x`,
- allocator mismatch: point at the allocator argument and the value argument,
- missing match arm: point at the `match` head and list missing cases,
- unhandled failure: point at the expression producing `?T` or `E!T`.

These rules are part of the language design, not polish to add after codegen.
