# Collections, Bytes, And Text

YSA collections use an explicit `std.mem.Allocator` argument for operations that
can allocate, reallocate, or release storage. They do not retain an allocator.
Empty initialization and operations on existing storage need no allocator.
Reallocation and release require the allocator that owns the existing storage.
The [standard-library design](std-design.md) defines this convention.

## Collections

- `std.vec.Vec(T)` is contiguous growable storage. It accepts a
  `std.mem.Allocator` on `append(alloc, value)` and `deinit(alloc)`.
  `init()` creates empty storage without allocating. `items()` returns a
  read-only initialized slice, and `items_mut()` returns a mutable initialized
  slice. `append` returns `std.mem.Error!void`.
- `std.queue.Queue(T)` is a growable FIFO ring buffer. `init()` needs no
  allocator; `push(alloc, value)` returns `std.mem.Error!void`.
- `std.hash_map.Map(K, V)` and `std.hash_set.Set(T)` initialize with hash and
  equality procedures. `put(alloc, key, value)` and `insert(alloc, value)`
  return `std.mem.Error!void`. They grow at a 75 percent load threshold.
  Failed growth releases temporary allocations and preserves existing entries.
- `std.iter.Iterator(T)` iterates a slice without allocation.
- `std.sort.insertion` sorts a mutable slice with an explicit comparator.
  `std.sort.lower_bound` and `std.search.find` provide ordered and linear search.

Call `deinit(alloc)` when an owning collection is no longer needed. It releases
storage and resets the collection to empty. `Vec(T)` and `std.buffer.Buffer`
also provide `clear()`, which sets the length to zero and retains capacity.
`Queue(T)`, `Map(K, V)`, and `Set(T)` have no `clear()`.
Allocation failures leave containers valid. Capacity overflow returns
`std.mem.Error.size_overflow` before allocating or changing contents.

`std.buffer.init()` creates an empty byte buffer. `append(alloc, bytes)`,
`append_byte(alloc, byte)`, and `reserve(alloc, capacity)` return
`std.mem.Error!void`. `deinit(alloc)` releases storage.

## Bytes And UTF-8 Text

`[]u8` and `std.buffer.Buffer` are byte-oriented and impose no encoding.
`std.bytes` provides comparison and equality. `std.bytes.of_string(text)` views
a string's bytes as `[]u8` without copying; the view shares the string's storage.
`std.bytes.clone(alloc, source)` returns `std.mem.Error![]mut u8`; the caller
owns and frees the copy.

`std.text.validate(bytes)` is the explicit conversion from bytes to
`std.text.Text`. It rejects truncated encodings, invalid continuation bytes,
overlong forms, UTF-16 surrogate values, and values above U+10FFFF.
`std.text.scalars(text)` yields Unicode scalar values without allocation.

`std.text.builder()` creates an empty UTF-8 builder.
`append_scalar(alloc, scalar)` encodes one Unicode scalar and rejects surrogate
or out-of-range values. It reserves space before writing the scalar, so allocation
failure cannot leave a partial UTF-8 sequence. `std.text.append_text(out, alloc,
text)` appends an already validated `Text` value and returns allocation errors.
`std.text.built_text` returns a read-only view over the builder storage without
an implicit allocation. The builder remains the owner and must outlive that
view, and `deinit(alloc)` releases its storage.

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
caller-owned buffer. Writing helpers take an allocator after the output argument
and return allocation errors. They can leave a partial formatted result on error.

`std.log.append` appends a stable one-letter level prefix, caller-provided bytes,
and a newline to a caller-owned buffer. The caller then chooses where and how to
write that buffer. Logging takes an explicit allocator and returns allocation
errors; it does not perform I/O.
