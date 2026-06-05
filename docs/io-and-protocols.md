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
}

Flusher :: protocol {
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
    interrupted,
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

`Limit` is the standard way to bound operations that can consume an arbitrary
amount of input. `std.io` provides helpers for constructing, comparing, slicing,
and subtracting limits:

- `limit_unlimited`
- `limit_limited`
- `limit_min`
- `limit_min_int`
- `limit_to_int`
- `limit_subtract`
- `limit_slice`
- `limit_slice_mut`

Reader and writer calls use explicit short-operation semantics:

- `read` may return fewer bytes than requested.
- `read` returns `0` only for EOF when no bytes were read.
- `read_exact` treats EOF before the destination is full as `Error.broken_pipe`.
- `read_all_alloc` reads until EOF or `Limit.limited(n)`, grows with the
  caller-provided `Allocator`, and returns the initialized byte prefix.
- `write` may accept fewer bytes than provided.
- `write_all` keeps writing until all bytes are accepted.
- `write_all` treats a zero-byte write before completion as `Error.broken_pipe`.

Core protocols:

```ysa
Reader :: protocol {
    read :: proc(self: ^mut Self, io: Io, out: []mut u8) Error!u64
}

Writer :: protocol {
    write :: proc(self: ^mut Self, io: Io, bytes: []u8) Error!u64
}

Flusher :: protocol {
    flush :: proc(self: ^mut Self, io: Io) Error!void
}

Seekable :: protocol {
    seek_to :: proc(self: ^mut Self, io: Io, offset: u64) Error!void
    seek_by :: proc(self: ^mut Self, io: Io, offset: i64) Error!void
}

Closable :: protocol {
    close :: proc(self: ^mut Self, io: Io) Error!void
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

They should not be compiler builtins. Helpers that can loop or block check
`Io` cancellation before each operation attempt and return
`std.io.Error.canceled` without performing more work once cancellation is
requested.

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

    open :: proc(self: ^mut Dir, io_value: io.Io, path: string, flags: OpenFlags) io.Error!File
    create :: proc(self: ^mut Dir, io_value: io.Io, path: string, flags: CreateFlags) io.Error!File
    open_dir :: proc(self: ^mut Dir, io_value: io.Io, path: string) io.Error!Dir
    make_dir :: proc(self: ^mut Dir, io_value: io.Io, path: string) io.Error!void
    stat_path :: proc(self: ^mut Dir, io_value: io.Io, path: string) io.Error!Stat
    iterate :: proc(self: ^mut Dir, buffer: []mut u8) DirIterator
    close :: proc(self: ^mut Dir, io_value: io.Io) io.Error!void
}

File :: struct {
    handle : FileHandle,

    read :: proc(self: ^mut File, io_value: io.Io, out: []mut u8) io.Error!u64
    write :: proc(self: ^mut File, io_value: io.Io, bytes: []u8) io.Error!u64
    flush :: proc(self: ^mut File, io_value: io.Io) io.Error!void
    stat :: proc(self: ^mut File, io_value: io.Io) io.Error!Stat
    close :: proc(self: ^mut File, io_value: io.Io) io.Error!void
}
```

Directory iteration is explicit-buffer based. `Dir.iterate(buffer)` creates a
`DirIterator` over an open directory handle. `DirIterator.next(io, scratch)`
returns `Error!Entry`; `Entry.name` points into caller-provided `scratch`, and
`Entry.eof` marks end of stream. No allocation is hidden in iteration.

`std.file.process()` returns explicit process IO state with `stdin`, `stdout`,
and `stderr` file handles. Standard streams are not hidden globals; code that
uses them asks for process state and still passes `std.io.Io` to blocking
operations.

`std.file.File` is part of the `std.io` protocol surface. It conforms to
`Reader`, `Writer`, `Flusher`, `Seekable`, and `Closable`, so generic helpers
such as `std.io.read_exact`, `std.io.write_all`, and `std.io.flush` work on
files without a file-specific duplicate API. File methods check cancellation
before blocking platform calls and report `Error.closed` for closed handles
before making platform calls. `close` is not idempotent: closing an already
closed file or owned directory returns `Error.closed`, and platform close
failures are reported instead of being discarded.

`std.path` owns pure path operations that do not touch the filesystem:
`basename`, `dirname`, `extension`, and `join_needs_separator`. These operate on
byte slices so they can work with string literals and allocated path buffers
without introducing an owning string type.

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
io.async(task: proc() Error!void) Error!Future
io.async_value(T, task: proc() Error!T, out: ^mut FutureValue(T)) Error!Future
io.await(future) Error!void
io.await_value(T, future, out: ^mut FutureValue(T)) Error!void
io.cancel(future) void
io.group_async(group, task: proc() Error!void) Error!void
io.group_wait(group) Error!void
io.group_cancel(group) void
```

`Future` is the completion handle. `FutureValue(T)` is caller-owned typed
payload storage for `async_value`: it stores completion state plus optional
typed value and error pointers. The scheduler allocates the value or error cell
from the `Io` allocator and writes it into the supplied storage. `Future` still
tracks scheduling state, cancellation, and joins; `FutureValue(T)` carries only
the typed result state.

In sync mode, `async` and `async_value` execute the task immediately and store
completion plus the first task error in the returned `Future`. `await` returns
`Error.canceled` for canceled futures, propagates the stored task error for
failed futures, and returns normally for completed successful futures.
`await_value` first applies those same `Future` rules, then validates the typed
payload storage and propagates its stored error when present. `group_async`
records task completion and preserves the first task error in the group;
`group_wait` propagates that first error.

In threaded mode, `async` and `async_value` allocate task state with the
allocator passed to `std.io.threaded(alloc)`, spawn a platform thread, and
record completion plus the first task error in shared future state. Typed tasks
also fill their supplied `FutureValue(T)`. `await` joins the platform thread
once, copies the shared state into the public `Future`, and then applies the
same cancellation and error propagation rules as sync mode. `group_async`
links task states into the `Group`; `group_wait` joins each unjoined task once,
updates completion count, preserves the first task error, and then applies the
same cancellation and error propagation rules as sync mode.

In evented mode, `async` and `async_value` allocate task state with the
allocator passed to `std.io.evented(alloc)` and queue the task in a YSA-owned
event loop. Typed tasks fill their supplied `FutureValue(T)` when the queued
task runs. `await` drives the loop through the platform event poll surface
until the requested future is complete. `group_async` links queued task states
into the `Group`; `group_wait` drives the same loop until each group task
completes, updates completion count, preserves the first task error, and then
applies the same cancellation and error propagation rules as sync mode.

## Platform Boundary

The platform boundary should be small and visible. `std.io` and `std.file`
should be written in YSA on top of explicit low-level declarations, for example
extern C calls or a future explicit syscall builtin. Concrete OS declarations
live under modules such as `std.platform.linux`; higher std code depends on
selected platform surfaces such as `std.platform.file`. There should not be a
hidden compiler or runtime implementation of `std.io`.

Platform selection is a compile-time module boundary. Public surface modules
such as `std.platform.file`, `std.platform.time`, `std.platform.thread`, and
`std.platform.event` bind through `std.platform.current`, which currently
selects the Linux backend modules because the implemented native targets are
Linux `x86_64` and Linux `aarch64`. Once declaration discovery is target-aware,
`std.platform.current` should contain the `@target()` match and unsupported
targets must produce a compile-time diagnostic with `@compileError`; it must
not silently choose another platform.

OS-specific declarations are split by capability under modules such as
`std.platform.linux.file`, `std.platform.linux.time`,
`std.platform.linux.thread`, and `std.platform.linux.event`. This keeps the
raw platform ABI narrow: `std.file` does not import thread declarations, and
`std.io` time code does not import file syscalls.

Platform-specific files provide the current primitive operations:

- open, close, read, write, seek, and flush for `std.file`,
- monotonic/realtime clock reads,
- sleep primitives,
- current-thread identity, thread equality, raw pthread create/join
  declarations,
- `poll` declarations and a typed `std.platform.event.poll` wrapper.

The raw thread declarations are platform boundary pieces, not a scheduler.
`std.io.threaded` owns its task storage, cancellation state, and joining
semantics in YSA code on top of those declarations.

Everything above those primitives, including buffering, futures, groups,
cancellation, copy loops, `read_exact`, `write_all`, and scheduler policy, is
ordinary YSA standard-library code.

## Remaining Work

The goal is that `std.io` and `std.file` are ordinary YSA code over explicit
platform primitives. The compiler should not know how IO works.

Compiler features needed:

- Let target-selected module values participate in early declaration discovery,
  so `std.platform.current` can use `@target()` for backend selection.
- Add `@protocol(P)` dynamic protocol object types only after static protocol
  calls work.
- Lower dynamic protocol values as object pointer plus method table.
- Support function values with captures or an explicit closure/task type. Plain
  top-level `proc(...)` values can already be passed and called, but real
  schedulers need task state.
- Allow generated cross-module structs to contain imported aggregate fields by
  making layout validation include imported struct heads.

Platform boundary needed:

- Keep platform handles opaque but typed, so `std.file.FileHandle` and
  `std.file.DirHandle` cannot be mixed accidentally.
- Use `@null(T)` only at explicit platform/FFI boundaries that require a null
  pointer value.

Concurrency work needed:

- Extend evented scheduling from queued tasks to file-descriptor readiness once
  std networking or nonblocking file descriptors exist.

Verification work needed:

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
