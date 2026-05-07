# YSA Memory And Sequence Types

This document defines the intended direction for:

- pointer-like runtime types,
- sequence type spellings,
- heap allocation builtins,
- optional GC integration.

This is the source of truth for the surface model.
Implementation may arrive in stages, but the language should converge toward this shape rather than accumulating ad hoc special cases.

## Design goals

The design is constrained by a few rules:

- `[]` means slice, always.
- each sequence spelling should have one clear runtime representation.
- allocation must be explicit.
- GC integration must be explicit.
- later extensions must not force us to redefine old syntax.

The language should stay simple and unsurprising.
If a case is ambiguous, the design should reject it rather than guess.

## Sequence type family

YSA should reserve a small family of bracketed sequence spellings.

### `[]T` And `[]mut T`

`[]T` is a readonly slice view.
`[]mut T` is a writable slice view.

It stores:

- a pointer to the first element,
- a runtime length.

This is the default variable-length sequence view.
If code needs a counted sequence, it should use `[]T`.
If code needs to write elements through the view, it should use `[]mut T`.

Current intended field model:

- `.len`
- `.ptr`

The slice length is part of the value.
The pointer may be dangling when the length is zero, but reading elements through it is invalid.
Element assignment through `items[index]` requires a writable slice view.
Reassigning the slice binding itself is a separate binding property.

### `[*]T` And `[*]mut T`

`[*]T` is a readonly many-pointer.
`[*]mut T` is a writable many-pointer.

It stores:

- a pointer only,
- no length.

This is not a slice.
It is for cases where the caller or protocol owns the bounds separately.

Use it for:

- FFI buffers,
- manually bounded iteration,
- pointer-oriented runtime internals.

Do not give it slice-only operations that rely on stored length.
In particular, `[*]T` should not have `.len`.

### `[N]T`

`[N]T` is a fixed-length array.

It stores:

- inline storage for exactly `N` elements.

`N` is part of the type.
Two arrays with different lengths are different types.

This is the right type for:

- stack-friendly fixed data,
- compile-time known buffers,
- embedded inline storage inside structs.

An array may later coerce to a slice view, but that coercion should be explicit or tightly specified.

### `[:0]T`

`[:0]T` is a zero-terminated slice.

It stores:

- a pointer,
- a runtime length,
- and guarantees that element `len` is the terminator value.

For now, `:0` is the first and only reserved terminator form.
Later we can generalize sentinel syntax if needed, but we should not invent that before we need it.

This type is useful for:

- string-adjacent APIs,
- C interop,
- path and text buffers that need a terminator guarantee.

For byte-oriented text, `[:0]u8` is the natural building block.

## `string`

`string` remains a distinct builtin view type.

It is not syntax sugar for `[]u8` or `[:0]u8`.
Owned strings should live in `std`, so allocator policy stays explicit there.

That gives a clear split:

- builtin `string`: immutable text view,
- `[:0]u8`: explicit zero-terminated byte slice,
- `std.String(A)`: owned allocator-aware string storage built in normal YSA code.

No implicit coercions should be added between these forms.
Conversions should stay explicit and live in named functions.

## Pointer family

Today the implemented pointer spelling is `^T` and `^mut T`.
That remains the plain pointer form.

Pointers are addresses to values.
They are not slices.
They do not carry length.

The language should keep the conceptual split clear:

- pointer: address to one element or one value,
- slice: pointer plus length,
- many-pointer: pointer without length,
- array: inline fixed-size storage.

If these start to blur, the language gets harder to reason about.

## Precise and erased reference types

To support containers whose fields may use different allocation strategies, YSA should distinguish:

- precise reference types, which carry allocator policy in the type,
- erased reference types, which keep only the shape.

The intended precise surface spellings are:

- `^(A)T`
- `[](A)T`
- `[](A)mut T`
- `[:0](A)T`
- `[:0](A)mut T`
- `[*](A)T`
- `[*](A)mut T`
- `[*:0](A)T`
- `[*:0](A)mut T`

written without the space after `[]` in real code:

- `^(.c_alloc)i32`
- `^(.gc_alloc)Node`
- `[](.arena_alloc)u8`
- `[](.arena_alloc)mut u8`
- `[:0](.c_alloc)u8`
- `[*](.c_alloc)u8`
- `[*](.c_alloc)mut u8`
- `[*:0](.c_alloc)u8`

These are the compiler-visible reference kinds.
They should be the precise types produced by allocation builtins and carried through semantic analysis, MIR, and LLVM lowering.

The ergonomic surface spellings:

- `^T`
- `[]T`
- `[]mut T`

should be treated as erased reference types.
They preserve shape and mutability but do not commit to one allocator policy.

That means:

- precise types and erased types are distinct
- no implicit conversion should be assumed by default
- APIs that want a precise allocator-aware reference type should say so directly

This gives a clean model:

- allocator-sensitive code can stay precise,
- generic containers can choose whether to erase allocator policy,
- the compiler still has one principled representation underneath.

## Allocation model

Allocation should stay explicit.

The long-term direction is that allocation policy is passed explicitly as a compile-time argument to allocation builtins.

Initial allocator policies:

- `.c_alloc`
- `.arena_alloc`
- `.gc_alloc`
- `.stack`

The intended builtin surface is:

- `@create(A, T)`
- `@alloc(A, T, len)`
- `@realloc(A, items, new_len)`
- `@collect(A)` where the allocator policy supports collection

Current intended meaning:

- `@create(A, T)` allocates one zero-initialized `T`
- `@alloc(A, T, len)` allocates `len` zero-initialized elements
- `@realloc(A, items, new_len)` reallocates a slice and returns the replacement slice
- allocator policy `A` is comptime-known
- the result reference kind is derived from `A`

For example:

```ysa
value :: @create(.gc_alloc, i32)
items :: @alloc(.gc_alloc, i32, 10)
```

This produces a writable slice value of type `[](.gc_alloc)mut i32` with length `10`.

Current allocator policy behavior:

- `.c_alloc` uses libc-style heap allocation
- `.arena_alloc` uses the runtime arena allocator
- `.gc_alloc` uses the GC-managed allocation path
- `.stack` allocates in the current procedure frame

Current `.stack` restriction:

- `.stack` reference types are rejected in struct fields
- `.stack` reference types are rejected in procedure parameters
- `.stack` reference types are rejected in procedure return positions

This keeps `.stack` local to one procedure frame until the language grows a stronger escape analysis model.
It does not produce a fixed-length array type like `[10]i32`.

Allocator policy determines the resulting precise reference kind:

- `@create(.c_alloc, T)` returns `@ptr(T, .c_alloc)`
- `@alloc(.c_alloc, T, len)` returns `@slice(T, .c_alloc)`
- `@create(.arena_alloc, T)` returns `@ptr(T, .arena_alloc)`
- `@alloc(.arena_alloc, T, len)` returns `@slice(T, .arena_alloc)`
- `@create(.gc_alloc, T)` returns `@ptr(T, .gc_alloc)`
- `@alloc(.gc_alloc, T, len)` returns `@slice(T, .gc_alloc)`

Those precise types may then coerce to erased `^T` and `[]T` where a container or API intentionally does not want to commit to one allocator policy in its field type.

Only `.gc_alloc` produces GC-managed reference kinds.
Erased pointer and slice syntax does not by itself imply one allocator policy.

`@realloc` is intentionally explicit and replacement-oriented:

- it takes a slice input and returns a slice output,
- callers must assign the result,
- the returned slice may point at a different allocation,
- the preserved prefix is copied into the new storage,
- newly added elements are zero-initialized.

Current allocator-specific `@realloc` behavior:

- `.c_alloc`: allocate-copy-free through the allocator runtime
- `.gc_alloc`: allocate-copy, with old storage reclaimed later by GC
- `.arena_alloc`: rejected

This gives one explicit heap model without hidden allocation and without a hidden ambient allocator.

All allocation in YSA should remain explicit in the language.

That rule is not only for readability.
It is also a compiler requirement.

If allocation sites are explicit, the compiler can determine at compile time:

- which operations can allocate,
- which operations can safepoint,
- which references may point into GC-managed storage,
- which code paths need GC-aware lowering.

## Allocator policy

Allocator policy must remain explicit and compile-time known.

That means:

- allocation is explicit,
- allocator choice is explicit,
- the compiler can lower different allocation policies through different runtime paths,
- GC participation is selected by allocator policy rather than by hidden ambient state.

The language should treat allocator policy as a compiler-known builtin value, not as an ordinary runtime interface value.

Concretely, the intended semantic model is:

- `Allocator` is a builtin comptime type
- `.c_alloc`, `.arena_alloc`, and `.gc_alloc` are allocator policy values of type `Allocator`
- the leading `.` uses the same general member-style syntax we want for future enum-like value resolution

That means allocator policy should not be a string, a trait object, or an arbitrary runtime value.
It should be a typed comptime value that the compiler can resolve before MIR lowering.

Why:

- `.gc_alloc` changes reference kinds and LLVM lowering,
- whether a value participates in safepoints must be knowable before codegen,
- raw and GC-managed references must not collapse into one runtime-only abstraction.

This is deliberately not the same design as Zig's runtime allocator interface model.
For YSA, allocator choice affects types and GC behavior, so it must be comptime-visible to the compiler.

The current native `.gc_alloc` implementation:

- goes through one thread-safe native allocator runtime,
- guarantees zero-initialization,
- uses LLVM safepoints and exact stack-map roots,
- is supported on Linux `x86_64` and Linux `aarch64`,
- is non-moving today.

The current native `.c_alloc` and `.gc_alloc` implementations both support `@realloc` for slices.

## Allocator value resolution

Allocator literals should resolve like inferred enum members later, but the initial rule can stay narrow and explicit.

Initial intended resolution rule:

- when the compiler expects an `Allocator` value, `.c_alloc`, `.arena_alloc`, and `.gc_alloc` resolve as members of builtin `Allocator`
- outside an `Allocator`-expected context, a leading-dot allocator literal should be rejected with a clear error

Examples of valid contexts:

- `@create(.gc_alloc, T)`
- `@alloc(.c_alloc, T, len)`
- `@realloc(.gc_alloc, items, len)`
- `proc(comptime A: Allocator) { ... }`

Example of invalid context:

- `value :: .gc_alloc` without an expected `Allocator` type, until general member inference exists

This keeps the implementation narrow now while deliberately matching the future enum-resolution direction.

## Compiler-visible reference kinds

If YSA adopts LLVM statepoints for moving GC, the compiler must distinguish:

- raw pointers,
- GC-managed references.

This distinction must exist in the semantic model and IR.
It is not enough to recover it late in LLVM lowering.

The surface language may continue to expose erased spellings such as `^T` and `[]T`, but the compiler must carry the precise distinction internally.

That means:

- `&value` or ordinary address-taking should produce raw pointer semantics,
- `@create(.gc_alloc, ...)` and `@alloc(.gc_alloc, ...)` should produce GC-managed references,
- `@create(.c_alloc, ...)`, `@alloc(.c_alloc, ...)`, `@create(.arena_alloc, ...)`, and `@alloc(.arena_alloc, ...)` should produce raw references,
- slices over GC-managed storage should carry GC-managed element pointers internally,
- FFI-facing pointers should remain raw unless explicitly converted.

In other words, the compiler should classify references by kind before LLVM IR generation.

## Explicit allocation and type-driven GC classification

The language goal should be:

- every allocation is explicit,
- every allocator choice is explicit,
- every GC-managed reference can be identified from typed operations before codegen.

To make that hold, YSA should not treat GC-allocated references as "ordinary pointers discovered later".

Instead, the semantic model should attach a storage/reference kind to pointer-like and slice-like types.

Conceptually:

- `@ptr(T, .c_alloc)`
- `@ptr(T, .arena_alloc)`
- `@ptr(T, .gc_alloc)`
- `@slice(T, .c_alloc)`
- `@slice(T, .arena_alloc)`
- `@slice(T, .gc_alloc)`
- erased `^T`
- erased `[]T`

The exact internal spelling is an implementation detail.
What matters is that the compiler can answer, at MIR construction time, whether a value participates in safepoint relocation.

That is the design which matches LLVM statepoints best while still letting user-defined containers erase policy where that is the right abstraction.

## LLVM 21 statepoint design constraints

LLVM 21's GC statepoint model imposes a few hard constraints on the frontend.

### Function GC strategy

Statepoint lowering is tied to functions with a GC strategy.

The LLVM statepoints design describes `RewriteStatepointsForGC` as applying to functions whose GC strategy opts into RS4GC, and the builtin strategies documented for this path are `statepoint-example` and `coreclr`.

For YSA, the design implication is:

- a proc that uses `.gc_alloc` must lower to an LLVM function marked with a GC strategy,
- code that cannot use `.gc_alloc` must not enter the statepoint pipeline by accident.

### GC-managed pointer identification

LLVM's documented `statepoint-example` strategy identifies GC-managed pointers via `addrspace(1)`.

That does not mean YSA must expose address spaces in source.
It does mean YSA needs a deliberate internal mapping from:

- semantic GC-managed reference

to

- LLVM GC-managed pointer representation.

The frontend should not rely on guessing from arbitrary `ptr` values during LLVM lowering.

### `gc-live` bundle completeness

LLVM 21 LangRef says a `"gc-live"` operand bundle is only valid on `gc.statepoint`, and that it must contain every pointer to a garbage collected object which may need updating.

Design implication:

- YSA must know exactly which live values are GC-managed references at each safepoint.

This is one of the strongest reasons to make GC-managed references explicit in semantic IR.

### Use relocated pointers after safepoints

LLVM's statepoint design requires using relocated values after a safepoint rather than continuing to use the original possibly-moved pointer.

Design implication:

- YSA MIR or LLVM-lowering IR must represent which operations may safepoint,
- values live across such points must be treated as relocatable GC references,
- downstream lowering must replace post-safepoint uses with relocated values.

This should be a compiler invariant, not an optimization accident.

### Pass pipeline order

LLVM's statepoints documentation says:

- `PlaceSafepoints` inserts polls and is expected to run before `RewriteStatepointsForGC`,
- `RewriteStatepointsForGC` must run after SSA construction,
- in practice RS4GC should run late in the pipeline after most optimization.

So the intended YSA LLVM pipeline for GC-enabled code should be:

1. build normal SSA-form LLVM IR,
2. run normal optimizations,
3. run `PlaceSafepoints`,
4. run `RewriteStatepointsForGC`,
5. continue with final code generation.

That pipeline should only be enabled for GC-enabled functions or modules.

### Statepoint IDs

LLVM's statepoints documentation says RS4GC uses a default statepoint ID and allows overriding it with the `"statepoint-id"` attribute.

If YSA wants a fixed `statepoint(1)` policy, that should be specified as:

- the frontend emits the appropriate call-site attribute value,
- RS4GC then materializes the resulting `gc.statepoint` with that ID.

This is more precise than treating `statepoint(1)` as a direct source-language primitive.

## YSA compiler design derived from LLVM 21

Based on LLVM 21's model, YSA should adopt these compiler rules:

1. Allocator policy at an allocation site is comptime-known.
2. `.gc_alloc` uses a dedicated semantic/MIR path for allocation and safepoint-capable calls.
3. The semantic model classifies references as raw or GC-managed before LLVM lowering.
4. Only GC-managed references participate in `"gc-live"` and relocation.
5. LLVM statepoint passes are run only for code that can use `.gc_alloc`.
6. All allocations that can produce GC-managed storage are explicit in source.

This is the clean path that matches the language goal and LLVM's statepoint requirements.

## Current native implementation notes

The current native path follows that design in bootstrap form with these concrete rules:

1. Only `.gc_alloc` currently produces GC-managed reference kinds.
2. Code that uses `.gc_alloc` is lowered through the GC-aware MIR and LLVM path.
3. GC-enabled functions use LLVM's `statepoint-example` strategy.
4. GC-managed references lower to `addrspace(1)`.
5. The LLVM pipeline runs `mem2reg`, `place-safepoints`, and `rewrite-statepoints-for-gc`.
6. Native collection stops registered mutator threads at safepoints, parses `.llvm_stackmaps`, and resolves exact live roots from the recorded machine locations.

This is an exact safepoint-based collector design, not a conservative collector.
It is also intentionally one clean implementation: the native GC path always goes through the YSA allocator runtime when `.gc_alloc` is selected. Today that means `@create(.gc_alloc, T)`, `@alloc(.gc_alloc, T, len)`, `@realloc(.gc_alloc, items, new_len)`, and `@collect(.gc_alloc)`.

## Consequence for future surface design

Because YSA wants "all allocations are explicit" and wants compile-time knowledge of GC-managed references, the language should avoid:

- hidden heap allocation,
- implicit promotion of raw pointers into GC references,
- APIs that may or may not allocate depending on optimizer decisions.

If an operation can allocate GC-managed storage, it should be visible in source or in a builtin the compiler recognizes directly.

That keeps the language understandable and gives the compiler the information LLVM's statepoint pipeline requires.

## Long-term direction for allocation names

The current builtin names are acceptable for bootstrapping, but they tie allocation and policy together.

The language should converge on this split:

- allocation primitive
- allocator policy

The intended direction is:

- `@create(A, T)`
- `@alloc(A, T, len)`
- `@realloc(A, items, new_len)`
- `@collect(A)` where the allocator supports collection

The important point is this:

allocator policy should describe management strategy, not the existence of heap allocation itself.

The sequence model stays the same:

- single item allocation returns pointer-like storage
- multi-item allocation returns slice-like storage

So:

- `@create(A, T)` returns `^mut T`
- `@alloc(A, T, len)` returns `[]T`
- `@realloc(A, items, new_len)` returns `[]T`

with the internal reference kind derived from `A`.

## Initial allocator set

The first allocator policies should be:

- `.c_alloc`
- `.arena_alloc`
- `.gc_alloc`

Current intended semantics:

- `.c_alloc` means libc allocation semantics such as `malloc`/`calloc`
- `.arena_alloc` means allocation from an explicit arena policy
- `.gc_alloc` means allocation managed by the YSA allocator runtime's GC subsystem

`@collect(.gc_alloc)` is valid.
`@collect(.c_alloc)` and `@collect(.arena_alloc)` should be rejected.

## Deallocation

Deallocation should follow the same rule as allocation:

- it is explicit,
- allocator policy is explicit,
- the compiler rejects combinations whose ownership model does not support per-allocation free.

The intended surface is:

- `@free(A, value)`
- `@realloc(A, items, new_len)`

Initial policy rules:

- `@free(.c_alloc, value)` is valid for pointers and slices that were allocated through `.c_alloc`
- `@free(.gc_alloc, value)` is invalid because the GC owns reclamation
- `@free(.arena_alloc, value)` is invalid because arena allocation is bulk-managed rather than individually freed
- `@realloc(.c_alloc, items, new_len)` is valid for `.c_alloc` slices
- `@realloc(.gc_alloc, items, new_len)` is valid for `.gc_alloc` slices
- `@realloc(.arena_alloc, items, new_len)` is invalid

The important semantic rule is that `@free` is allocator-directed, not type-directed.
The compiler should not guess how to free memory from the pointer type alone.

This also means the operation should reject mismatched policy at compile time whenever the allocation policy is statically knowable.

Longer term, arena management should use arena values with explicit lifetime operations such as create/reset/destroy.
Per-allocation `@free(.arena_alloc, ...)` should remain invalid even then.

An allocator policy must be comptime-known.
Passing allocator policy as an ordinary runtime value should be rejected.

The leading `.` is intentional.
The design goal is that allocator policies later resolve through enum-like member inference rather than special-cased bare names.

## Allocator-parametric containers

The intended direction is allocator-parametric generated types such as:

```ysa
ArrayList :: comptime proc(T: type, A: Allocator) type {
    return struct {
        size: usize,
        items: []T,
    }
}
```

This is the model the compiler should support because:

- `Allocator` is a builtin comptime type,
- `.c_alloc`, `.arena_alloc`, and `.gc_alloc` are comptime allocator values,
- generated struct types already accept mixed type and comptime-value arguments in principle.

Generated types can now accept allocator-valued comptime arguments.

The more important design rule is that allocator policy should not be forced onto the whole container type.
A struct may have multiple fields with different allocation strategies.

If a field wants to require one exact allocator policy, it should use a precise type constructor such as `@ptr(T, A)` or `@slice(T, A)`.

That means an erased field like:

```ysa
items: []T
```

may hold storage originally created with `.c_alloc`, `.arena_alloc`, or `.gc_alloc`.
When a field intentionally erases allocator policy this way:

- assignment into that field accepts allocator-specific slices of the same element type,
- `@realloc(A, field_value, new_len)` uses the explicit allocator argument as the operation policy,
- `@free(A, field_value)` uses the explicit allocator argument as the operation policy.

Current limitation:

- methods nested inside the returned anonymous `struct { ... }` are not yet a clean supported surface,
- so a first `ArrayList` should keep operations like `append` as separate procedures or inline code for now,
- once generated-container methods are implemented cleanly, `@alloc` and `@realloc` already provide the needed storage operations for growth.

## Mutability rules for sequences

Mutability should stay rooted in the existing language rule:

- mutation requires a mutable path to the target value.

For sequence types, that means:

- `[]T` is a readonly slice view,
- `[]mut T` is a writable slice view,
- `[](A)T` is a precise readonly slice view,
- `[](A)mut T` is a precise writable slice view,
- `[*]T` and `[*](A)T` are readonly many-pointers,
- `[*]mut T` and `[*](A)mut T` are writable many-pointers.

The `.ptr` field preserves view mutability:

- `([]T).ptr` has type `^T`,
- `([]mut T).ptr` has type `^mut T`.

`@alloc(A, T, len)` returns writable storage because the allocation creates new
owned elements. Code may explicitly pass that value to APIs expecting a readonly
erased view when mutation is not needed.

## Representation summary

The intended runtime representations are:

- `^T`: pointer
- `[]T`: `{ len, ptr }`
- `[*]T`: `{ ptr }`
- `[N]T`: inline `N` elements
- `[:0]T`: `{ len, ptr }` with a sentinel guarantee

This is a language design statement, not a promise that every internal compiler stage must store the data in exactly that shape today.
But if an implementation deviates, it should preserve these observable semantics.

## Safety and invariants

The language should enforce these invariants:

- indexing a slice requires bounds checking unless explicitly unsafe later,
- a many-pointer has no implicit bounds,
- a zero-terminated slice must actually have the terminator guarantee,
- arrays always have their declared length,
- zero-length slices are valid values,
- dereferencing a dangling or invalid pointer is an error.

When behavior is invalid, the compiler or runtime should produce a clear error rather than rely on unclear fallback behavior.

## What this means for future GC work

If YSA later grows a precise moving GC, the compiler should avoid conflating:

- raw pointers,
- GC-managed references,
- sequence views over GC-managed storage.

Surface syntax does not need to expose all of that immediately, but the internal compiler model should leave room for it.

That is especially important for:

- thread-safe collection,
- relocation,
- write barriers,
- FFI boundaries,
- interior pointers.

## Near-term implementation guidance

The near-term order should be:

1. Stabilize `[]T` as the counted slice type.
2. Keep allocation explicit and zero-initialized.
3. Introduce comptime allocator-policy arguments with `.c_alloc`, `.arena_alloc`, and `.gc_alloc`.
4. Add `@create(A, T)` for one item, `@alloc(A, T, len)` for slices, and `@realloc(A, items, new_len)` for slice growth.
5. Add allocator-parametric generated container types on top of those builtins.
6. Add `[*]T`, `[N]T`, and `[:0]T` as distinct types rather than special cases of `[]T`.
7. Only after that, grow more advanced GC/runtime semantics.

That sequencing keeps the language simple while leaving room for the stronger runtime model you want later.
