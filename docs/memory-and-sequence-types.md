# Memory And Sequence Types

YSA has one pointer spelling:

```ysa
readonly : ^T
writable : ^mut T
precise  : ^(.c_alloc)mut T
local    : ^(.stack)T
maybe    : ?^mut T
```

`^` is a pointer. `mut` controls writes through the pointer. `?` wraps the
pointer in an option. Allocator precision is optional and appears on the
pointer type only when code needs to state a concrete allocation policy.

Slices are sequence views with a runtime length:

```ysa
items          : []T
writable_items : []mut T
heap_items     : [](.c_alloc)mut T
text           : [:0]u8
```

`[]T` is a slice. `[:0]T` is a zero-terminated slice. Slice mutability controls
writes through indexes. Slices are not pointer spellings; they carry length.
`slice.len` has type `u64`; `slice.ptr` has type `[*]T` or `[*]mut T` matching
the slice mutability.

Fixed arrays are owned inline storage:

```ysa
items : [3]i32 : [1, 2, 3]
scratch : [3]i32 = [0, 0, 0]
scratch[1] = 7
```

`[N]T` stores exactly `N` elements as part of the value. Fixed arrays do not use
type-level `mut`; writes through indexes require a mutable root binding.

Unknown-length arrays are sequence views without a runtime length:

```ysa
items          : [*]T
writable_items : [*]mut T
c_items        : [*](.c_alloc)mut T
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
    alloc :: @createAlloc(.c_alloc)
    items :: alloc.alloc(i32, 4)
    use_items(@ptrCast([*]mut i32, items))
}
```

`@ptrCast([*]T, slice)` drops the length from a slice view. The reverse direction is
invalid because `[*]T` carries no length. Converting `[*]T` to `^T` is also
invalid because `[*]T` is not a pointer type.

YSA source has no unchecked pointer operation. A pointer conversion must keep
the required lifetime, alignment, provenance, and storage size. The compiler
must reject an unproven conversion or emit a defined runtime check.

Allocation is explicit:

```ysa
alloc :: @createAlloc(.c_alloc)
ptr   :: alloc.create(T)
items :: alloc.alloc(T, len)
items = alloc.realloc(items, new_len)
alloc.free(ptr)
```

`@createAlloc(policy)` is the only source form that turns a raw allocator policy
tag into an allocator handle. The raw allocator policy tags are:

- `.c_alloc`
- `.arena_alloc`
- `.stack`

Those leading-dot policy tags need an expected allocator-policy context. They
are not standalone values, and they do not have methods.

GC allocation is reached through a GC value:

```ysa
@withGC()
gc :: @createGC()
alloc :: gc.allocator()
ptr :: alloc.create(T)
items :: alloc.alloc(T, len)
items = alloc.realloc(items, new_len)
collected :: gc.collect()
```

GC-managed storage is not freed per allocation. The GC owns reclamation.

Current reference rules:

- `alloc.create(T)` returns `^mut T`
- `alloc.alloc(T, len)` returns `[]mut T`
- `alloc.realloc(items, new_len)` returns a replacement slice
- `.arena_alloc` and `.stack` do not support per-allocation reallocation
- `.stack` references cannot appear in struct fields, procedure parameters, or procedure returns
- allocation counts and slice lengths are language-level `u64` values

The compiler infers reference lifetimes without source annotations. References
to local and `.stack` storage cannot escape the current procedure. A returned
view can borrow from an input parameter, and that relationship is propagated
through direct procedure calls.

Multiple read-only views can coexist. A mutable view must be exclusive until
its final use. The compiler rejects owner access or another overlapping view
that conflicts with a live mutable view. `free` and `realloc` invalidate every
alias of the old allocation; only the value returned by `realloc` refers to the
replacement allocation.

Inference is a safety check, not an allocation optimization. Storage requested
from a GC allocator stays in the GC even when its lifetime fits in one
procedure. YSA does not silently replace explicit GC allocation with stack
allocation.

The compiler keeps allocator information in semantic types when it is known,
but source code should rely on the smallest precise annotation needed for the
contract. Local values should usually infer their pointer and slice types from
the allocator operation.

FFI is the only boundary that can rely on an external pointer contract. The
foreign declaration must state the ABI and supported ownership rules.
