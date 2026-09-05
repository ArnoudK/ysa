# Process, Environment, Signals, And Terminals

`std.env` receives `std.io.Io` and accesses the process environment through
`string` names and values. `get(io, allocator, name)` performs one locked
lookup and returns `.missing` or an owned `.found` byte slice allocated by the
supplied allocator. The `set` and `unset` operations replace a locked
copy-on-write snapshot. Empty values are present values with zero bytes. Empty
names, `=` or NUL in names, and NUL in values return `invalid_argument`.
Hosted and kernel-direct programs use the same typed implementation. Child
processes inherit the snapshot held at `fork`.

Hosted foreign code must not mutate `environ` concurrently with `std.env` or
mix libc environment mutation with YSA mutation after YSA owns a replacement
snapshot. The YSA lock cannot synchronize direct libc access.

`std.process.id` returns a validated nominal `ProcessId`. `parent_id` returns a
typed parent result because Linux reports zero when the parent is outside the
current PID namespace. Both receive `Io`. `run_shell` receives `Io` and an
allocator, invokes the platform shell, and returns a typed `Exit` containing
the raw wait status. `Exit.exited()` must be true before `code()` yields a value.
The shell interprets the command. Do not concatenate untrusted input. `exit`
and `abort` do not return in a valid program even though the
language currently spells their return type as `void`.

`std.process.command(executable, arguments)` builds a structured command with
an explicit executable path and caller-owned string arguments. Its
`run(io, allocator)` stages owned NUL-terminated executable and argument
storage before spawning and rejects embedded NUL bytes. It launches without
shell parsing and inherits the current environment snapshot. The child
performs only `execve` and `exit_group(127)` after `fork`; the parent waits for
that exact typed process identity and returns the same typed `Exit` status.

`std.signal.raise` receives `Io`, sends a validated signal number to the current
process, and returns `std.io.Error!void`. Signal numbers outside `1..64` return
`invalid_argument` without entering the kernel. `resume` sends Linux `SIGCONT`
and is safe when the process is already running. Retained signal-handler
installation is currently available only in the explicit platform layer. The
high-level facade does not expose retained handlers because it cannot prove
their callback lifetime.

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
The executable `e2e/cases/stdlib/terminal_typed_shared.ysa` example exercises
these operations on a pseudo-terminal in hosted and kernel-direct builds.
