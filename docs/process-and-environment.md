# Process, Environment, Signals, And Terminals

`std.env` receives `std.io.Io` and accesses the process environment through
`string` names and values. `get(allocator, name)` scans the environment table.
It returns `.missing` or an owned `.found` byte slice that the caller frees.
The `set` and `unset` operations replace a locked copy-on-write snapshot.
Hosted and kernel-direct programs use the same implementation. Child processes
inherit the current snapshot.

`std.process.id` and `parent_id` receive `Io` and expose Linux process
identities. `run_shell` receives `Io`, invokes the platform shell, and returns a typed `Exit` containing the
raw wait status. `Exit.exited()` must be true before `code()` yields a value.
The shell interprets the command. Do not concatenate untrusted input. `exit`
and `abort` do not return in a valid program even though the
current C ABI surface spells their return type as `void`.

`std.process.command(executable, arguments)` builds a structured command with
an explicit executable path and caller-owned, zero-terminated arguments. Its
`run(io, allocator)` constructs the native argument vector with the supplied
allocator. It launches without shell parsing and inherits the current
environment. Then it waits and returns the same typed `Exit` status. The
executable and argument storage must remain alive until `run` returns.

`std.signal.raise` receives `Io`, sends a signal to the current process, and returns
`std.signal.Error!void`. Retained signal-handler installation is currently
available only in the explicit platform layer. The high-level facade does not
expose retained handlers because it cannot prove their callback lifetime.

`std.terminal` operations receive `Io`. `raw_mode` returns the original terminal
state in an explicit handle. Call `restore(io)` after use. No terminal mode
changes implicitly.
