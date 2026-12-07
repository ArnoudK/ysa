# IO And Protocols

YSA uses explicit IO capabilities and structural protocols. The standard
library implements these features in YSA over a small platform layer with Linux
and Windows backends.

## Protocols

A protocol lists the methods that a concrete type must provide:

```ysa
Reader :: protocol {
    read :: proc(self: ^mut Self, io: Io, out: []mut u8) Error!u64
}
```

Use `@conforms(P)` on a compile-time type parameter for static dispatch:

```ysa
read_one :: proc(R: @conforms(Reader), io: Io, reader: ^mut R, out: []mut u8) Error!u64 {
    return reader^.read(io, out)
}
```

YSA checks conformance from method names and signatures. It does not use
separate implementation blocks.

Use `@protocol(P)` for an explicit dynamic protocol type. Use
`@protocol(P, object_pointer)` to erase a conforming object:

```ysa
AnyWriter :: @protocol(Writer)
writer :: AnyWriter = @protocol(Writer, file_pointer)
```

The dynamic value contains an object pointer and an immutable method-table
pointer. The caller owns the object and must keep it alive for every use.
The compiler rejects direct addresses into the current stack frame.
GC-owned objects participate in typed root tracking. Manual storage must remain
live until the dynamic value is no longer used.

## IO Modules

The `std.io` facade exports the capability, protocols, limits, clock types, and
constructors. Focused modules contain the generic implementations:

- `std.io.protocols` contains `Reader`, `Writer`, `Flusher`, `Seekable`, and
  `Closable`.
- `std.io.buffers` contains buffer-backed and buffered adapters.
- `std.io.transfers` contains transfer loops.
- `std.io.limits` contains bounded-count operations.
- `std.io.times` contains clock and timeout values.
- `std.io.context` contains futures, task groups, cancellation, and schedulers.

Create an IO capability with `std.io.sync()` or `std.io.threaded(alloc)`.
File, network, timer, sleep, and wait operations receive this value.
Allocation remains a separate explicit capability.

`Io.now(clock)` returns a timestamp that retains its clock identity. Duration
sleeps use `CLOCK_MONOTONIC`; zero completes immediately and negative durations
return `invalid_argument`. Deadline sleeps use `clock_nanosleep` with an
absolute real, awake, or boot timestamp. CPU-clock deadlines are rejected.
Interrupted sleeps check cancellation and retry the same absolute deadline.

`std.platform.event.poll(events, timeout_ms)` accepts a mutable `[]Event` slice
and returns `std.io.Error!u64`. The result counts descriptors with returned
events; zero means the timeout expired. Each event contains `fd: i32`,
`events: i16`, and `returned_events: i16`. Use the module's `POLL*` constants
to select and inspect event bits. Negative descriptors are ignored. Invalid
nonnegative descriptors report `POLLNVAL` in `returned_events`.

A zero timeout checks readiness immediately. Positive timeouts use milliseconds;
negative timeouts wait indefinitely. An empty slice waits without descriptors.
Kernel failures return typed errors, including `interrupted`; this platform
operation does not retry them. Networking and DNS use this shared boundary.
The executable `e2e/cases/stdlib/_support/event_typed_poll_shared.ysa` example covers
timeouts, ignored descriptors, socket readiness, and closed descriptors in
hosted and kernel-direct builds.

## Transfers And Buffers

Reads and writes can complete short. A zero-byte read means EOF when the reader
did not return other bytes.

`std.io.transfers` provides these generic operations:

- `read_exact`
- `read_all_alloc`
- `write_all`
- `copy`
- `discard`
- `flush`

`read_exact` reports `Error.broken_pipe` if EOF occurs before completion.
`write_all` reports the same error if a write stops making progress.
`read_all_alloc` receives an allocator and a `Limit` value.

Use a buffer adapter as follows:

```ysa
reader : mut std.io.buffers.BufferReader = std.io.buffer_reader(bytes)
try std.io.transfers.read_exact(
    std.io.buffers.BufferReader,
    std.io.sync(),
    ^reader,
    output,
)
```

The caller supplies storage to every buffered adapter. An operation that owns
new storage also receives an `Allocator`.

## Files And Paths

`std.file` contains concrete `File`, `Dir`, and `DirIterator` types. Their
blocking methods receive `std.io.Io`.

Filesystem failures use shared errors on Linux and Windows: `not_found`,
`already_exists`, `permission_denied`, `not_directory`, `is_directory`,
`directory_not_empty`, `no_space`, and `read_only_filesystem`.
Typed futures preserve these errors when an operation runs on a worker thread.

`File` conforms to `Reader`, `Writer`, `Flusher`, `Seekable`, and `Closable`.
The generic transfer operations work without a duplicate file API.

`Dir.iterate(buffer)` creates an iterator over an open directory. Each
`DirIterator.next(io, scratch)` result borrows its name from `scratch`.
The result uses `Entry.eof` to mark the end of the directory.

`std.file.process()` returns explicit handles for standard input, output, and
error. A second close of a file or owned directory returns `Error.closed`.

`std.path` contains pure byte-path operations. `append_join` writes to a
caller-owned `std.buffer.Buffer`. An absolute right path replaces the left path.

## Concurrency

`std.io.sync()` runs an asynchronous task immediately.
`std.io.threaded(alloc)` assigns each asynchronous task to a platform thread.
Each task receives a child `Io` value.

Threaded task callbacks use the low-level native worker ABI. They must not use
the managed garbage collector or retain managed pointers. Use `@gcSpawn` for a
managed callback. Every threaded future must be passed to `await`,
`await_value`, `cancel`, or `cancel_value`. Every threaded task group must be
passed to `group_wait`. The wait releases the worker stack and task storage.

Use `async` when immediate completion is acceptable.
Use `concurrent` when the caller must continue before the task completes.
The synchronous mode returns `Error.concurrency_unavailable` for `concurrent`.

Void tasks return `TaskFuture`. Value tasks return `Future(T)`.
Use `async_value` or `concurrent_value` to start a value task.
Use `await_value` to get the typed result.

`cancel` and `cancel_value` request cancellation and wait for the task.
Cancellation points read the atomic cancellation token from the child `Io`.
The functions are idempotent after the future completes.

Task groups use the same scheduler and cancellation rules.
`await` and `group_wait` return the first stored task error.
Threaded waits join each platform thread once.

Network readiness uses explicit `wait_readable` and `wait_writable` operations.
YSA does not provide an evented scheduler.

## Platform Boundary

Public platform modules select the Linux or Windows implementation for the
build target. The [platform support matrix](../README.md#platform-support) lists
the targets. Capability-specific modules contain file, time, thread, event, network,
process, signal, and terminal declarations.

The raw syscall veneers are the only file or socket byte-transfer layer that
accepts a pointer and length. `std.platform.file.read` and `write` and
`std.platform.net.recv`, `send`, `receive_from`, and `send_to` accept slices and
return typed errors and byte counts. Datagram receives return the source IPv4
address and port in host order instead of exposing mutable kernel address
outputs. One Linux result decoder validates the kernel error range and each
successful byte count. Cleanup cannot overwrite the error from the failed
operation. The compiler does not contain an alternate IO implementation.

The internal Linux memory owner wraps anonymous mappings used by kernel workers
and io_uring. Mapping, protection, and release failures pass through the same
validated result decoder. It is not public until YSA can hide resource
representations and prevent forged mapping state.

The internal io_uring owner exposes typed NOP completion handling and
synchronous READ and WRITE operations. Transfer bytes live in ring-owned
mappings until the kernel completion is consumed.

Current-process signal delivery also crosses this boundary. The platform
validates signal numbers and converts the zero-or-negative Linux status into a
typed `std.io.Error!void` result.

Signal-mask queries and updates expose nominal values and typed errors. Raw
kernel mask pointers and the fixed eight-byte ABI size remain in the Linux
syscall layer; masks apply to the calling thread.

Clock reads return `Timespec` values and absolute sleeps return typed status at
the platform boundary; mutable output pointers and raw errno integers remain in
the architecture-specific syscall veneers.

`std.sync` is separate from `std.io`. It exposes allocator-owned opaque mutex
and condition handles. Lock, unlock, wait, signal, and broadcast receive `Io`.
`mutex_create(alloc)` and `condition_create(alloc)` return `std.io.Error!`
handles and report `out_of_memory` when allocation fails.
Lock, unlock, wait, signal, broadcast, and mutex destruction return
`std.io.Error!void`. Condition destruction returns `void`.

An unlock of an unlocked mutex, a wait with an unlocked mutex, and destruction
of a locked mutex return `invalid_argument`. The caller must own a mutex before
unlocking it or passing it to a condition wait. Ownership is not tracked per
thread. Destroy handles only after all users have stopped accessing them.

Linux storage contains explicitly initialized atomic words. Futex errors are
decoded at the platform boundary. Interrupted waits and changed sequence words
allow another predicate check; other wait and wake failures return typed errors.
A condition wait reacquires the mutex before returning a wait failure. If that
reacquisition fails, it returns the lock error. Always test the condition in a
loop while holding the mutex, because
[futex waits can wake spuriously](https://man7.org/linux/man-pages/man2/FUTEX_WAIT.2const.html).
Lock and wait check cancellation before starting. Unlock, signal, and broadcast
remain available during cleanup after cancellation.
The executable `e2e/cases/stdlib/_support/sync_typed_shared.ysa` example covers these
contracts with contended workers in hosted and kernel-direct builds.


## Positioned file I/O

`File.read_at(io, buffer, offset)` and `File.write_at(io, bytes, offset)` use an explicit `u64` byte offset.
They return the transferred byte count and preserve the sequential file position.
Transfers can be partial. A read at end-of-file returns zero.
Offsets above `i64::MAX` return `invalid_argument`.
Positioned writes reject append-mode handles with `invalid_argument`.
This prevents Linux append semantics from silently overriding the requested offset.

`File.resize(io, length)` truncates or extends a writable file.
`File.position(io)` returns the current byte position.
`File.seek_from_end(io, offset)` accepts a signed offset and returns the new position.
`File.duplicate(io)` returns another owned handle with the same sequential file position.
Closing either handle leaves the other handle usable.

On Windows, positioned I/O reopens the retained file object with an independent overlapped handle.
Each operation waits for completion before releasing its buffer or handle.
It does not reopen a stored pathname or temporarily move the original file position.

## Socket controls

`TcpStream.shutdown(io, direction)` accepts `Shutdown.read`, `Shutdown.write`, or `Shutdown.both`.
Write shutdown sends end-of-stream after queued output. The stream can still receive a response.
Shutdown does not close the owned socket. Call `close` to release it.

`TcpStream.set_no_delay(io, enabled)` controls TCP_NODELAY.
`TcpStream.set_keep_alive(io, enabled)` controls SO_KEEPALIVE.
The corresponding `no_delay` and `keep_alive` methods return the current boolean values.
Keepalive timing uses the OS defaults.
`UdpSocket.set_broadcast(io, enabled)` controls SO_BROADCAST. `broadcast(io)` returns its current value.
Socket options retain their OS defaults until explicitly changed.

The native getters validate the returned option-buffer length before decoding a boolean.
The [Winsock contract](https://learn.microsoft.com/en-us/windows/win32/api/winsock2/nf-winsock2-getsockopt)
reports the initialized byte count through `optlen`.

## Secure random bytes

`std.random.fill(io, buffer)` fills a mutable byte slice from the OS cryptographic random source.
It handles short reads and interruptions. Empty buffers succeed after the cancellation check.
Linux uses `getrandom`. Windows uses `BCryptGenRandom` with the system-preferred provider.
An OS failure returns an error. The function does not substitute a seeded generator.
After an error or cancellation, part of the buffer can contain new bytes.

`std.random.seeded(seed)` remains a deterministic, noncryptographic generator.
Do not use its output for keys, secrets, or security tokens.

## Pathname strings

File and directory operations accept `string`, including the platform layer.
Callers do not add a trailing NUL or cast the string pointer.
Embedded NUL bytes return `invalid_argument` without performing the operation.

Linux copies the string into a stack buffer and adds the required NUL.
Paths of 4096 bytes or more return `invalid_argument`.
The [Linux pathname contract](https://man7.org/linux/man-pages/man7/pathname.7.html)
requires the terminator and forbids embedded NUL bytes.
Windows receives `path.ptr` and `path.len` and validates the complete string.

File data uses `[]u8` or `[]mut u8`.
Native Windows file buffers use `[*]u8` or `[*]mut u8` with an explicit length.
Linux file, socket, socket-option, and random syscall buffers use these types too.
Raw Linux pathname syscall parameters use `[*]u8` and require a trailing NUL.
The platform file layer handles this requirement for string callers.
