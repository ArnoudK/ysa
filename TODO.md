# TODO

This file tracks active work only. Completed implementation history belongs in
commit history and focused design docs, not in the TODO list.

## LSP Next

Goal: build `ysa lsp` on the same parse, sema, comptime, import, and MIR query
pipeline used by build/check. There must not be an LSP-only resolver.

- Add tolerant semantic mode for incomplete editor buffers:
  - keep parse recovery stable,
  - keep unresolved names as diagnostics plus `Unknown`,
  - skip or degrade comptime only when required inputs are invalid,
  - never panic during hover/completion/diagnostic requests.
## Error And Diagnostics

- Keep all compiler diagnostics source-located and suitable for LSP display.

## IO And Platform

- Make `std.platform.current` target-match with `@target()` once declaration
  discovery is target-aware. Public platform facades already bind through
  `std.platform.current`.

## Concurrency

- Implement `threaded(alloc)` as a YSA scheduler over platform threads.
- Implement `evented(alloc)` as a YSA event loop over platform polling APIs.
- Define `Future(T)` storage for completion, cancellation, values, and errors.
- Define `Group` ownership, cancellation, completion, and first-error behavior.
- Define cooperative cancellation points for blocking std helpers.

## GC

The current collector is exact stop-the-world marking/sweeping after a
background worker requests a safepoint. True concurrent collection still needs:

- Dirty-card scanning and clearing.
- Write barrier coverage for aggregate GC views.
- Concurrent gray queue and object mark bits.
- Exact stack-map roots feeding the concurrent mark phase.
- Mutator resume after initial root snapshot while marker drains work.
- Deferred sweep safety and reclaimed-byte accounting.
- Final dirty-card rescan before sweep.
- Allocation threshold tuning and benchmarking.

## Later

- Dynamic protocol objects with explicit `@protocol(P)`.
- Function values with captures or an explicit closure/task type.
- Dedicated syscall/platform builtins if `@extern(.c, ...)` is not enough.
- REPL on top of the same query graph as build and LSP.
