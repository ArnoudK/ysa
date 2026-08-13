# Collections, Bytes, And Text

YSA collection storage is always owned by an explicit `Allocator`. Collection
initializers retain that allocator for growth and `deinit`. Operations never
select an allocator implicitly.

## Collections

- `std.vec.Vec(T)` is contiguous growable storage. `items()` returns a read-only
  initialized slice and `items_mut()` returns a mutable initialized slice.
- `std.queue.Queue(T)` is a growable FIFO ring buffer.
- `std.hash_map.Map(K, V)` and `std.hash_set.Set(T)` use caller-provided hash and
  equality procedures. They grow at a 75 percent load threshold.
- `std.iter.Iterator(T)` iterates a slice without allocation.
- `std.sort.insertion` sorts a mutable slice with an explicit comparator.
  `std.sort.lower_bound` and `std.search.find` provide ordered and linear search.

All owning collections require `deinit()` exactly once. `clear()` retains the
allocation. `deinit()` releases it.

## Bytes And UTF-8 Text

`[]u8` and `std.buffer.Buffer` are byte-oriented and impose no encoding.
`std.bytes` provides comparison, equality, and allocator-aware copying.

`std.text.validate(bytes)` is the explicit conversion from bytes to
`std.text.Text`. It rejects truncated encodings, invalid continuation bytes,
overlong forms, UTF-16 surrogate values, and values above U+10FFFF.
`std.text.scalars(text)` yields Unicode scalar values without allocation.

`std.text.builder(alloc)` creates an allocator-owned UTF-8 builder.
`append_scalar` encodes one Unicode scalar and rejects surrogate or out-of-range
values. `std.text.append_text` appends an already validated `Text` value.
`std.text.built_text` returns a read-only view over the builder storage without
an implicit allocation. The builder remains the owner and must outlive that
view, and `deinit` releases its storage.

The executable conformance example is
`e2e/cases/allocator/std_collections_foundation.ysa`.

## Small Data Foundations

`std.hash.fnv1a_32` hashes bytes deterministically. `std.hash.combine` combines
existing 64-bit hashes with wrapping arithmetic. `std.random.Random` is a
deterministic generator with explicit state. Seed zero maps to a documented
nonzero state. `below(0)` returns `None`. `std.math` contains integer helpers
with explicit domains. `std.binary` reads and writes little-endian integers.
It returns `short_buffer` instead of accessing outside a slice.

`std.format.append_u64` appends decimal text to an explicit buffer, while
`std.parse.u64_decimal` distinguishes empty input, invalid digits, and overflow.
`std.json` appends JSON nulls, booleans, and correctly escaped byte strings to a
caller-owned buffer. It does not allocate implicitly.

`std.log.append` appends a stable one-letter level prefix, caller-provided bytes,
and a newline to a caller-owned buffer. The caller then chooses where and how to
write that buffer, so logging neither selects an allocator nor hides I/O.
