# Memory And Sequence Types

YSA has one pointer spelling:

```ysa
readonly : ^T
writable : ^mut T
maybe    : ?^mut T
```

`^` is a pointer. `mut` controls writes through the pointer. `?` wraps the
pointer in an option. The allocator is an ordinary value passed to operations
that need storage.

Slices are sequence views with a runtime length:

```ysa
items          : []T
writable_items : []mut T
text           : [:0]u8
```

`[]T` is a slice. `[:0]T` is a zero-terminated slice. Slice mutability controls
writes through indexes. Slices are not pointer spellings; they carry length.
`slice.len` has type `u64`; `slice.ptr` has type `[*]T` or `[*]mut T` matching
the slice mutability.

Fixed arrays are owned inline storage:

```ysa
items : [3]i32 : [1, 2, 3]
scratch : mut [3]i32 = @splat([3]i32, 0)
scratch[1] = 7
```

`[N]T` stores exactly `N` elements as part of the value. Fixed arrays do not use
type-level `mut`; writes through indexes require a mutable root binding.

Unknown-length arrays are sequence views without a runtime length:

```ysa
items          : [*]T
writable_items : [*]mut T
zitems         : [*:0]u8
```

`[*]T` is not a pointer spelling. It is an unknown-length array view. The only
operation the language allows on it is indexing. It has no `.len`, no `.ptr`,
and no dereference operation. Bounds are the caller's contract because the type
does not carry a length.

Sequence shape changes are explicit. A slice can be passed to an unknown-length
array API only through `@ptrCast`:

```ysa
use_items :: proc(items: [*]mut i32) void {
    items[0] = 1
}

main :: proc() void {
    storage : mut [4]i32 = @splat([4]i32, 0)
    items :: @sliceFromPtr(@ptrCast([*]mut i32, ^storage[0]), 4)
    use_items(@ptrCast([*]mut i32, items))
}
```

`@ptrCast([*]T, slice)` drops the length from a slice view. The reverse direction is
invalid because `[*]T` carries no length. `@ptrCast` can convert between a
non-terminated `[*]T` view and `^T` explicitly. The conversion preserves
mutability and requires compatible element types or a byte-storage boundary.

YSA source has no unchecked pointer operation. A pointer conversion must keep
the required lifetime, alignment, provenance, and storage size. The compiler
must reject an unproven conversion or emit a defined runtime check.

Allocation uses the ordinary `std.mem.Allocator` value. Its methods accept the
element type and return an error or a value:

```ysa
std :: @import("std")

main :: proc() void {
    alloc :: std.mem.default_allocator()
    items : mut []mut i32 = alloc.alloc(i32, 4) catch |_| { return }
    defer { alloc.free(i32, items) }
    items[0] = 42
    items = alloc.realloc(i32, items, 8) catch |_| { return }
}
```

Allocation failure leaves ownership with the caller. A successful manual
reallocation replaces the storage; references into its previous storage are
invalid. The compiler does not infer invalidation from a method name. General
ownership and external-effect contracts remain roadmap work.

GC allocation uses the same value type:

```ysa
main :: proc() void {
    gc :: @createGC()
    alloc :: gc.allocator()
    items :: alloc.alloc(i32, 4) catch |_| { return }
    items[0] = 42
    _ = gc.collect()
}
```

GC-backed release defers reclamation to collection. Reallocation copies into
new storage and keeps old references valid until collection. Native typed
reference slots participate in exact root tracking. Pointer and slice types do
not contain allocator policy or GC ownership flags. The collector retains only
allocations that it owns.

Allocation counts and slice lengths have type `u64`. Fixed arrays own their
storage inline and do not require an allocator. `@splat([N]T, value)` evaluates
`value` once and copies it into each element.

The compiler infers reference lifetimes without source annotations. A returned
view can borrow from an input parameter, and direct calls propagate that
relationship. Multiple read-only views can coexist. A mutable view must be
exclusive until its final use.

Inference is a safety check, not an allocation optimization. YSA does not
silently replace explicit GC allocation with stack storage.

The MIR interpreter supports local storage, slices, and immutable strings.
Native allocator callbacks that call foreign functions require native execution.
FFI and assembly rely on declared external pointer contracts.
