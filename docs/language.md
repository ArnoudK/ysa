# YSA Language Overview

The [language reference](reference.md) is the authoritative pre-1.0 contract.
This document gives a short map of the implemented language.

The [platform support matrix](../README.md#platform-support) lists the native
targets. Version 0 can change source and ABI rules without compatibility support.

## Source Model

YSA uses name-first declarations, explicit imports, and private declarations by
default. Prefix a declaration with `pub` to export it from its module. `pub` is
not a safety boundary: struct fields have no visibility and any file may import
any module (see the reference, "Source, declarations, and modules").

```ysa
std :: @import("std")

Point :: struct { x : i32, y : i32 }

pub main :: proc() i32 {
    point : mut Point = Point.{x: 1, y: 2}
    point.x = point.x + point.y
    return point.x
}
```

Bindings separately control reassignment and owned-value mutation. Pointers and
slices separately control mutation of their referents.

Control flow includes `match`, `while`, range `for`, labeled loops with
`break :name` and `continue :name`, and `defer`. Options and error unions
require explicit handling or propagation.
Every expression evaluates from left to right. Parentheses group
subexpressions, as in `(a + b) * c`, without changing that order.

Integer arithmetic is checked for overflow. Wrapping operators (`+%`, `-%`,
`*%`) and saturating operators (`+|`, `-|`, `*|`) make the overflow behavior
explicit at the use site.

## Types And Compile Time

Implemented types include integers (including the pointer-sized `usize` and
`isize`), floats, booleans, strings, arrays, slices,
pointers, structs, tags, unions of scalar plain data, flags, errors, options,
procedures, and protocols.

Generic procedure parameters are compile-time parameters. The compiler
specializes each runtime call with concrete types before MIR construction.
Compile-time execution uses the same semantic types and checked operations.
`@sizeOf(T)` and `@alignOf(T)` expose target layout as `usize` constants.

Protocols use structural conformance. `@conforms(P)` selects static dispatch.
`@protocol(P, pointer)` creates an explicit dynamic protocol value.

Procedure values contain a code pointer and an environment pointer. Use
`@closure(procedure, environment)` for an explicit capture environment.

## Memory And Threads

Allocation is explicit through the ordinary `std.mem.Allocator` API.
Manual and GC storage use the same pointer and slice types. Fixed arrays own
inline storage and require no allocator.

YSA source has no general unsafe mode. The compiler rejects unsafe memory and
thread operations or emits a specified runtime trap. FFI is the only boundary
that can depend on an external safety contract.

The native GC is exact, nonmoving, and concurrent. Typed root frames expose
live references. GC-aware native workers start through
`@gcSpawn(gc, entry, arg, ^handle)`. See
[GC-aware threads](reference.md#threads-and-atomics).

Atomic builtins support booleans, integers, and pointers. `std.sync`
provides opaque mutex and condition handles.

See [Memory and Sequence Types](memory-and-sequence-types.md) for pointer, slice,
array, sentinel, and allocation rules.

## Native Interoperation

Extern declarations state their ABI and GC policy. Source-level `@link` values
declare native libraries, object files, and library files.

The C ABI is the current foreign boundary. A checked Fil-C ABI is planned.

YSA supports noncapturing C callbacks, explicit callback lifetimes, opaque
handles, and explicit C exports. The compiler rejects an ABI
shape that the selected target cannot lower.

See [Native Linking](native-linking.md) for build inputs and target selection.

## Standard Library

The standard library uses explicit allocators and IO capabilities. These guides
describe the implemented public areas:

- [IO and protocols](io-and-protocols.md)
- [Collections, bytes, and text](collections.md)
- [Networking](networking.md)
- [HTTP](http.md)
- [Processes and environment](process-and-environment.md)
