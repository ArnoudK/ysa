# IO And Protocols

This document defines the intended YSA direction for interface protocols and
standard IO. It is based on the useful parts of Zig 0.16's `std.Io` design:
IO is an explicit capability value, concurrency behavior is chosen by the
supplied IO implementation, and readers/writers are small interfaces over
concrete resources.

YSA should not copy Zig's exact implementation strategy. Zig uses `anyopaque`
userdata and vtables in the standard library. YSA should expose a typed protocol
model, and the standard IO implementation should be ordinary YSA code. The
compiler should provide only the general language features needed to express it.

## Design Goals

- IO effects are explicit in signatures.
- Code that can block receives an `Io` value.
- Allocation remains explicit and separate from IO.
- Protocol dispatch is one feature, not a special IO-only mechanism.
- Protocol conformance is structural but checked at compile time.
- Dynamic protocol values are possible, but they must be explicit.
- Concurrency policy belongs to the `Io` implementation.
- File and directory handles live in `std.file`, not `std.io`.

## Protocol Syntax

Protocols describe required methods. `Self` names the conforming concrete type.

```ysa
Reader :: protocol {
    read :: proc(self: ^mut Self, io: Io, out: []mut u8) Error!u64
}

Writer :: protocol {
    write :: proc(self: ^mut Self, io: Io, bytes: []u8) Error!u64
    flush :: proc(self: ^mut Self, io: Io) Error!void
}
```

A concrete type conforms when it has methods with matching names and compatible
signatures. There is no separate `impl` block in the first design. If explicit
conformance declarations become useful later, they should only assert/check the
same structural rule, not create a second method system.

```ysa
file :: @import("./file.ysa")

copy_file :: proc(io: Io, from: ^mut file.File, to: ^mut file.File) Error!void {
    return Error.unsupported
}
```

## Protocol Parameters

Generic protocol parameters use `T: type` plus a protocol constraint.
This keeps dispatch static and lets the compiler inline through concrete types.

```ysa
copy :: proc(
    R: @conforms(Reader),
    W: @conforms(Writer),
    io: Io,
    reader: ^mut R,
    writer: ^mut W,
    scratch: []mut u8,
) Error!u64 {
    return Error.unsupported
}
```

The first implementation can require protocol constraints only on type
parameters. That gives YSA useful interfaces without needing dynamic
dispatch immediately.

## Dynamic Protocol Values

Dynamic dispatch should be explicit with a builtin type constructor:

```ysa
AnyReader :: @protocol(Reader)
AnyWriter :: @protocol(Writer)
```

`@protocol(P)` creates a dynamic protocol object type. Its value contains a
pointer to the concrete object plus a compiler-generated method table. This is
the only dynamic protocol erasure form.

```ysa
log_line :: proc(io: Io, out: AnyWriter, text: []u8) Error!void {
    _ := try out.write(io, text)
    _ := try out.write(io, "\n")
    try out.flush(io)
}
```

This keeps the default path static and makes dynamic polymorphism visible in the
type.

## IO Capability

`Io` is a capability value. It represents how operations that may block or run
concurrently should execute. The same file API in `std.file` can run on a
synchronous, threaded, or evented IO implementation by receiving a different
`Io` value.

```ysa
std :: @import("std")

main :: proc() i32 {
    io := std.io.sync()
    return 0
}
```

The important rule is that filesystem, network, timers, sleeping, waiting, and
locking operations receive `Io`. This mirrors allocator handles: code that
allocates receives `Allocator`; code that performs IO receives `Io`.

## Core Standard Types

The first standard IO surface should be small:

```ysa
Error :: error {
    unsupported,
    canceled,
    timeout,
    would_block,
    closed,
    broken_pipe,
    out_of_memory,
    unexpected,
}

Limit :: tag {
    unlimited : void,
    limited : u64,
}

Timeout :: tag {
    none : void,
    duration : Duration,
    deadline : Timestamp,
}
```

Core protocols:

```ysa
Reader :: protocol {
    read :: proc(self: ^mut Self, io: Io, out: []mut u8) Error!u64
}

Writer :: protocol {
    write :: proc(self: ^mut Self, io: Io, bytes: []u8) Error!u64
    flush :: proc(self: ^mut Self, io: Io) Error!void
}

Seekable :: protocol {
    seek_to :: proc(self: ^mut Self, io: Io, offset: u64) Error!void
    seek_by :: proc(self: ^mut Self, io: Io, offset: i64) Error!void
}

Closable :: protocol {
    close :: proc(self: ^mut Self, io: Io) void
}
```

Helper procedures belong in `std.io` and should be ordinary generic code over
protocols:

- `read_exact`
- `read_all_alloc`
- `write_exact`
- `write_all`
- `copy`
- `discard`
- `flush`

They should not be compiler builtins.

`std.io` also provides buffer-backed stream types that are useful for tests,
parsers, encoders, and in-memory adapters:

```ysa
BufferReader :: struct {
    bytes : []u8,
    cursor : u64,
}

BufferWriter :: struct {
    bytes : []mut u8,
    cursor : u64,
}
```

## `std.file`

Files and directories are ordinary concrete types in `std.file`. Their methods
receive `std.io.Io`, so the caller chooses the execution model.

```ysa
io :: @import("./io.ysa")

Dir :: struct {
    handle : DirHandle,

    open :: proc(self: ^mut Dir, io_value: io.Io, path: []u8, flags: OpenFlags) io.Error!File
    create :: proc(self: ^mut Dir, io_value: io.Io, path: []u8, flags: CreateFlags) io.Error!File
    close :: proc(self: ^mut Dir, io_value: io.Io) void
}

File :: struct {
    handle : FileHandle,

    read :: proc(self: ^mut File, io_value: io.Io, out: []mut u8) io.Error!u64
    write :: proc(self: ^mut File, io_value: io.Io, bytes: []u8) io.Error!u64
    flush :: proc(self: ^mut File, io_value: io.Io) io.Error!void
    close :: proc(self: ^mut File, io_value: io.Io) void
}
```

Buffered readers and writers should be concrete adapters, not hidden global
state:

```ysa
FileReader :: struct {
    file: File,
    buffer: []mut u8,
    start: u64,
    end: u64,
}

FileWriter :: struct {
    file: File,
    buffer: []mut u8,
    end: u64,
}
```

The buffer is supplied by the caller. If a helper needs owned memory, it must
also receive an `Allocator`.

## Concurrency

`Io` owns the concurrency policy, but it is still a standard-library value, not
a compiler-owned runtime object:

- `std.io.sync()` calls the platform layer directly.
- `std.io.threaded(alloc)` is a YSA scheduler over platform threads.
- `std.io.evented(alloc)` is a YSA event loop over platform event APIs.

The user-facing file and network APIs should not expose different sync and async
types. They receive an `Io`, and the implementation decides how to schedule the
operation.

Futures, cancellation, groups, timeouts, and clocks belong in `std.io`:

```ysa
io.cancel_requested() bool
io.sleep(timeout) Error!void
io.async(task) Error!Future
io.await(future) Error!void
io.cancel(future) void
io.group_async(group, task) Error!void
io.group_wait(group) Error!void
io.group_cancel(group) void
```

This should come after static protocols. The first implementation can start with
sync IO while preserving the `Io` parameter in every blocking signature. The
implementation still belongs in `std`, using explicit platform declarations.

## Platform Boundary

The platform boundary should be small and visible. `std.io` and `std.file`
should be written in YSA on top of explicit low-level declarations, for example
extern C calls or a future explicit syscall builtin. There should not be a
hidden compiler or runtime implementation of `std.io`.

Platform-specific files should provide the primitive operations:

- open, close, read, write, seek, and flush for `std.file`,
- monotonic/realtime clock reads,
- sleep or wait primitives,
- thread creation and joining,
- event polling for evented IO.

Everything above those primitives, including buffering, futures, groups,
cancellation, copy loops, `read_exact`, `write_all`, and scheduler policy, is
ordinary YSA standard-library code.

## Remaining Work

The goal is that `std.io` and `std.file` are ordinary YSA code over explicit
platform primitives. The compiler should not know how IO works.

Compiler features needed:

- Finish compile-time specialization hardening: preserve provenance for
  specialized proc bodies, and cover multiple specializations of the same proc
  in one reachable build graph.
- Finish structural protocol conformance checking for `T: @conforms(P)` across
  direct calls and imported container-member calls.
- Add `@protocol(P)` dynamic protocol object types only after static protocol
  calls work.
- Lower dynamic protocol values as object pointer plus method table.
- Support `Self` in protocol method signatures as the conforming concrete type.
- Support generic return types for futures, eventually `Future(T)`, so async
  tasks can return values instead of only signaling completion.
- Support function values with captures or an explicit closure/task type.
  Current `proc() void` tasks are too small for real schedulers.
- Support a clean way to store task result/error state inside `Future`.
- Improve aliasing diagnostics around copying between overlapping slices.
- Make error aliases preserve identity across imports so `std.io.Error!T` and
  local aliases behave predictably with `try`.

Platform boundary needed:

- Define one explicit low-level platform module layout, for example
  `std/platform/linux.ysa`.
- Add platform declarations for open, close, read, write, seek, flush/fsync,
  clock, sleep/wait, thread spawn/join, and event polling.
- Decide whether platform calls use `@extern(.c, ...)` first or a dedicated
  explicit syscall builtin later.
- Add target-conditioned imports or comptime target selection so `std.file`
  chooses the right platform file.
- Map platform errors into `std.io.Error` in YSA code.
- Keep platform handles opaque but typed, so `std.file.FileHandle` and
  `std.file.DirHandle` cannot be mixed accidentally.

`std.io` work needed:

- Replace `Error.unsupported` in `now` with platform clock calls.
- Replace non-zero `sleep` with platform sleep/wait calls.
- Implement `read_all_alloc`.
- Implement buffered adapters for arbitrary `Reader` and `Writer`, not only
  in-memory buffers.
- Make cancellation observable by long-running helpers.
- Define precise short-read and short-write semantics.
- Define EOF representation. Either use `0` byte reads like POSIX-style APIs or
  add a distinct `end_of_stream` error; choose one rule and use it everywhere.
- Decide whether `flush` is required on every `Writer` or split it into a
  separate `Flusher` protocol.

`std.file` work needed:

- Move the current libc declarations behind an explicit platform module such as
  `std.platform.linux`.
- Replace coarse `Error.unexpected` syscall failures with explicit errno
  mapping.
- Re-enable cooperative cancellation checks once imported value-method and
  imported field resolution are reliable inside nested std modules.
- Make `std.file.File` satisfy `std.io.Reader` and `std.io.Writer` when reached
  through nested imports such as `std.file.File`.
- Add process-provided standard streams without hidden globals. They should come
  from explicit process/init state.
- Add path handling in `std.file` or a separate `std.path`.
- Make close idempotence and ownership rules explicit.

Concurrency work needed:

- Implement `threaded(alloc)` as a YSA scheduler over platform threads.
- Implement `evented(alloc)` as a YSA event loop over platform polling APIs.
- Define how `Future` stores completion, cancellation, and errors.
- Define `Group` as owned task aggregation, including cancellation and first
  error behavior.
- Define whether cancellation is cooperative only. If it is, every blocking std
  helper must check it at well-defined points.
- Add tests for sync-mode `async`, `await`, group completion, and cancellation.
- Add tests for scheduler behavior once platform thread primitives exist.

Verification work needed:

- Add positive std examples that compile and run buffer IO.
- Add positive std examples that compile and run sync file IO.
- Add positive examples for `write_all`, `copy`, `read_all_alloc`, and
  cancellation.
- Add LSP/diagnostic checks for failed protocol conformance with source spans
  and fix suggestions.
- Keep negative tests focused on compiler diagnostics, not on documenting
  intended language features.

The compiler should report protocol and platform-boundary errors at the use site
with source locations for the missing or incompatible method.

## Rules To Keep

- No implicit IO. Code that can block takes `Io`.
- No implicit allocation. IO helpers that allocate take `Allocator`.
- No implicit dynamic dispatch. Dynamic protocol objects use `@protocol(P)`.
- No protocol-specific fallback methods in the compiler. Defaults, if needed,
  are ordinary functions in `std`.
- No hidden global stdout/stdin. Standard streams come from process init or an
  explicit `Io` value.
- No hidden runtime for IO. The compiler does not know how `std.io` works.
