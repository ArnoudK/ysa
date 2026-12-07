# Process, Environment, Signals, And Terminals

`std.env` receives `std.io.Io` and accesses the process environment through
`string` names and values. `get(io, allocator, name)` performs one locked
lookup and returns `.missing` or an owned `.found` byte slice allocated by the
supplied allocator. On Linux, `set` and `unset` replace a locked
copy-on-write snapshot. Empty values are present values with zero bytes. Empty
names, `=` or NUL in names, and NUL in values return `invalid_argument`.
Linux hosted and kernel-direct programs use the same typed implementation. Child
processes inherit the snapshot held at `fork`.
The Linux standard library owns replacement storage through the runtime's
ordinary allocator. It releases the previous owned snapshot under the same
lock. The native shim exchanges the table pointer and byte length; it does
not select or call an allocator.

Linux hosted foreign code must not mutate `environ` concurrently with `std.env` or
mix libc environment mutation with YSA mutation after YSA owns a replacement
snapshot. The YSA lock cannot synchronize direct libc access.

On Windows, environment operations use the native process environment and preserve Unicode names and values.
Child processes inherit that environment. Empty values remain distinct from missing values.

`std.process.id` returns a validated nominal `ProcessId`. `parent_id` returns a
typed parent result because Linux reports zero when the parent is outside the
current PID namespace. Both receive `Io`. `run_shell` receives `Io` and an
allocator, invokes the platform shell, and returns a typed `Exit` containing
the raw process status. It returns `out_of_memory` if argument storage cannot
be allocated. `Exit.code()` returns `?u32` and preserves all 32 bits of a Windows exit code.
On Linux, `Exit.exited()` must be true before `code()` yields the eight-bit exit code.
The shell is `/bin/sh -c` on Linux and `cmd.exe /C` on Windows.
The shell interprets the command. Do not concatenate untrusted input. `exit`
and `abort` do not return in a valid program even though the
language currently spells their return type as `void`.

`std.process.command(executable, arguments)` builds a structured command with
an executable path and caller-owned string arguments. Arguments accept UTF-8
and reject embedded NUL bytes. The command inherits the current environment.
`run(io, allocator)` starts the child and waits for its exit.
A missing executable returns `launch_failed` on both platforms.

`Command.spawn(io, allocator)` returns a `Child` without waiting for its exit.
`Child.wait(io)` waits for that child and releases its process resources.
A second wait on the same `Child` returns `invalid_argument`.
Child values represent ownership: do not copy them or wait through their raw IDs.
Each successfully spawned child requires a wait or a completed poll, including after an I/O error.
Waiting does not terminate the child or impose a timeout.

`Child.try_wait(io)` returns `Poll.running` or `Poll.exited{Exit}` without blocking.
An exited result releases the process resources and consumes the wait operation.
Further waits or termination calls on that `Child` return `invalid_argument`.
`Child.terminate(io)` requests forced termination. It does not release the process resources.
After termination, wait or poll until the child exits.
Linux uses SIGKILL. Windows uses native process termination.
Exit status representation follows the target: a Linux signal exit has no numeric exit code.

The `stdin`, `stdout`, and `stderr` command fields have type `?std.file.FileHandle`.
Each field defaults to `None`, which inherits the corresponding standard stream.
`Some(handle)` redirects that stream to an open file or pipe end.
Spawn duplicates the handles. The caller retains ownership of the original handles.
Closed handles cause spawn to fail.

`std.file.pipe(io)` returns a `Pipe` with `reader` and `writer` fields of type `File`.
Pipes carry bytes in one direction. Reads block until data or end-of-file is available.
After all writers close, reads return zero once the remaining data is consumed.
After all readers close, writes return `broken_pipe`.
Pipe writes can be partial. `std.io.transfers.write_all` writes the complete slice.
Pipes do not support file seeking or file synchronization.

For child output capture:

```ysa
output : mut std.file.Pipe = try std.file.pipe(io_value)
command : mut std.process.Command = std.process.command(executable, arguments)
command.stdout = Some(output.writer.handle)
child : mut std.process.Child = try command.spawn(io_value, alloc)
try output.writer.close(io_value)
; Read output.reader until read returns zero.
; Then close output.reader and call child.wait(io_value).
```

After spawn, close each parent copy of a pipe end that only the child uses.
After writing all child input, close the parent writer to send end-of-file.
Before waiting for exit, drain the child output.
If a child writes substantial data to both stdout and stderr, drain both pipes concurrently.
If a child produces output while it consumes input, read and write concurrently.
Otherwise, either process can block because a pipe buffer is full.
The [process I/O test](../tests/native/process_io.ysa) shows a complete exchange with separate output pipes.

Linux creates pipes with close-on-exec and duplicates redirection handles before `fork`.
This preserves stream mappings even when a source uses a standard-stream descriptor.
The child uses raw syscalls to redirect streams and call `execve`.
An internal close-on-exec pipe reports redirection or execution errors to the parent.
Failed children are reaped before spawn returns an error.
Windows uses non-inheritable pipes and duplicates selected handles through the native process API.
Windows standard streams use native byte I/O without Rust output buffering.

Linux file writes temporarily block SIGPIPE on the calling thread.
They consume a newly generated SIGPIPE after a broken-pipe write, then restore the mask.
Previously pending signals and caller-blocked SIGPIPE remain unchanged.
Windows polling currently supports sockets only. It cannot poll these pipe handles.

`std.signal.raise` receives `Io`, sends a validated signal number to the current
process, and returns `std.io.Error!void`. Signal numbers outside `1..64` return
`invalid_argument` without entering the kernel. `resume` sends Linux `SIGCONT`
and is safe when the process is already running. Retained signal-handler
installation is currently available only in the explicit platform layer. The
high-level facade does not expose retained handlers because it cannot prove
their callback lifetime.

Windows supports raising interrupt, abort, and terminate signals. Other signal numbers return `unsupported`.
Windows has no POSIX thread signal masks. Its `current_mask` and `update_mask` operations return `unsupported`.

`std.signal.Mask` is a validated 64-bit Linux signal set. `current_mask`
queries the calling thread, and `update_mask` blocks, unblocks, or replaces its
mask while returning the previous value for restoration. Signal 64 is valid.
Linux silently removes SIGKILL and SIGSTOP from effective masks. Unblocking a
pending signal may deliver it before the update returns.

`std.terminal` operations receive `Io`. `raw_mode` returns the original terminal
state in an explicit handle. Call `restore(io)` after use. No terminal mode
changes implicitly.

Terminal operations return `std.io.Error` values. `is_terminal(io, fd)` returns
false for an open nonterminal descriptor and `closed` for an invalid descriptor.
`raw_mode` reports `not_terminal` when the descriptor does not support terminal
settings. Detection and raw-mode entry check cancellation before the syscall.
Restoration runs even when IO is canceled, so cleanup can restore the terminal.
Restoration failures remain visible to the caller.

`std.platform.terminal.get_settings(fd)` returns a `Settings` value.
`set_settings(fd, settings)` applies it immediately and returns `Error!void`.
`make_raw(settings)` returns a modified copy with one-byte minimum reads and no
read timer. The Linux settings value follows the kernel `TCGETS`/`TCSETS`
[termios layout](https://github.com/torvalds/linux/blob/master/include/uapi/asm-generic/termbits.h),
including 19 control characters. It does not contain libc speed fields.
The executable `e2e/cases/stdlib/_support/terminal_typed_shared.ysa` example exercises
these operations on a pseudo-terminal in hosted and kernel-direct builds.

On Windows, terminal settings contain a console mode value. Raw mode disables processed, line, and echo input.
The terminal backend supports standard input, output, and error console handles.
