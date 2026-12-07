# Portable OS API coverage

This checklist tracks the application-facing OS layer for Linux and Windows.
It covers every target in the [platform support matrix](../README.md#platform-support).
The Windows backend uses Win32, Winsock, and audited runtime shims.
OS-specific APIs remain separate where their behavior has no portable equivalent.

The checklist is incomplete. It does not claim coverage of every Linux syscall or Windows API.

| Area | Implemented shared operations | Remaining common operations |
| --- | --- | --- |
| Files | Open/create, read/write, positioned I/O, resize, seek, sync, metadata, duplicate, close | File locking, richer timestamps, allocation and sparse-file controls |
| Directories and paths | Open, enumerate, mkdir, remove, rename, relative operations | Current-directory paths, links, canonical paths, permission policy |
| Pipes | Create, byte transfer, EOF, duplication, process redirection | Nonblocking pipes and portable readiness/completion support |
| Networking | IPv4 TCP/UDP, DNS, nonblocking sockets, socket polling, half-close, boolean options | IPv6, peer addresses, multicast, configurable timeouts and keepalive timing |
| Processes | Spawn, stdio redirection, wait, poll, terminate, IDs, exit status | Per-child directory/environment, deadlines, automatic concurrent output capture |
| Memory | GC, arenas, hosted allocation | Shared virtual-memory mapping, protection, mapped-file synchronization |
| Time and threads | Clocks, deadlines, sleep, workers, joins, mutexes, conditions | Additional synchronization primitives as required by portable I/O |
| Randomness | OS cryptographic byte fill and explicit deterministic generators | Typed secure sampling helpers |
| Events | Socket readiness and threaded futures | Filesystem notifications and native asynchronous file/pipe completion |
| Signals and terminals | Linux signal masks, selected Windows signals, terminal detection/raw mode | Portable terminal events, console dimensions and richer terminal controls |

The next foundations are an IPv4/IPv6 address model and portable process launch options.
Portable virtual memory and filesystem operations follow those foundations.
Filesystem notifications and native asynchronous I/O need explicit lifetime and cancellation contracts.

[Native runtime tests](native-testing.md) run shared behavior checks in debug and release builds.
Windows checks run through Wine. Running them on native Windows is a manual step.
Wine results do not establish native Windows validation.
