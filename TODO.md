# YSA Alpha Milestone

YSA 0.1.0 meets the alpha acceptance gate for `x86_64-linux` and
`aarch64-linux`. The release gate also runs the `x86_64-windows` runtime matrix
under Wine. The [platform support matrix](README.md#platform-support) lists each
target's status.
Version 0 can still make breaking source and ABI changes.

The [language reference](docs/reference.md) defines the language. The
[compiler architecture](docs/compiler-architecture.md) describes the pipeline.
The [getting started guide](docs/getting-started.md) describes the supported
project workflow.

## Completed Work

- FFI is the only boundary that can depend on an external safety contract.
- Invalid lifetimes, bounds, alignment, provenance, and atomic operations are
  rejected or trapped.
- C FFI remains explicit. A checked Fil-C ABI is not part of this release.
- All four supported applications run through the example test suite.
- Invalid source and malformed MIR are covered by located diagnostics,
  regressions, and deterministic fuzzing. Remaining panics enforce internal or
  runtime invariants. Native checked-operation failures have located reports.

## Required Coverage

Each applicable change continues to require parser, diagnostic, semantic, MIR,
interpreter, native x86_64, and native AArch64 coverage.

Each corrected compiler panic requires a small regression and deterministic
fuzz seed. Each public standard-library API requires documentation and an
executable example.

## Kernel-Direct Standard Library

The standard library is becoming a libc replacement that talks to the kernel
directly through typed `@asm` syscall wrappers. Programs opt in per executable
with `ysa build --nolibc`; the driver skips the C entry shim and emits a
kernel-direct `_start` that calls the entry wrapper and terminates through
`exit_group`. Output is static by default. An explicit target dynamic-linker
path produces a PIE with the same YSA CRT and no implicit libc dependency.

Layering, bottom-up:

- `std/platform/linux/syscall_x86_64.ysa` and `syscall_aarch64.ysa` own every
  register choice and syscall number; failures are negative errno values in
  the result register, so thread-local errno state is gone. File reads and
  writes and socket byte transfers validate and convert those results once at
  the Linux platform boundary. They expose slices, host-order datagram
  addresses, and typed `std.io.Error` results above it.
- Current-process signal delivery validates signal numbers and converts the
  zero-or-negative `kill` result at the Linux platform boundary; `std.signal`
  no longer calls syscall veneers directly.
- Event polling accepts mutable slices and returns typed readiness counts and
  IO errors. Networking and DNS share this boundary and its kernel layout.
- IPv4 socket control accepts typed socket kinds and host-order endpoints.
  Creation, bind, listen, connect, accept, local-address queries, nonblocking
  changes, and close return typed errors. Failed setup releases descriptors,
  and socket sends suppress SIGPIPE so broken pipes remain errors as values.
- Terminal queries and updates use value-based settings and typed IO errors.
  Settings match the Linux kernel layout; raw mode configures one-byte reads
  without a timer, and explicit restoration remains available after cancellation.
- Mutexes and conditions use initialized atomic storage and return opaque handles
  directly. The Linux boundary checks futex results and returns typed errors;
  condition waits reacquire the mutex before returning a wait failure.
  AArch64 futex veneers initialize the timeout and unused argument registers,
  preventing stale-register `EFAULT` failures during contended GC-thread waits.
- Signal masks use typed per-thread query and update operations over direct
  `rt_sigprocmask`, returning the previous mask for explicit restoration.
- Current and parent process identities are validated at the Linux boundary;
  parent PID zero is represented as absence rather than a forged process ID.
- Process creation stages owned NUL-terminated argv storage before `fork`,
  keeps the child path to `execve` then `exit_group`, and waits for the exact
  typed child identity. Shell execution uses this same implementation.
- Environment lookup and mutation use a dedicated typed platform boundary.
  Lookup allocates and copies from one locked snapshot; mutation remains
  copy-on-write and invalid names or values return typed errors.
- IPv4 DNS lookup accepts validated hostnames and returns typed resolver errors;
  raw name pointers, status codes, query buffers, and DNS packet parsing remain
  inside the Linux resolver boundary. Queries use `getrandom` transaction IDs,
  connected UDP sockets, and validated response metadata.
- Internal Linux virtual memory uses a typed `Mapping` owner with bounded byte
  access, explicit protection state, and checked release. Kernel workers and
  io_uring own mappings rather than raw pointer/length pairs. A public mapping
  owner remains blocked on a representation that callers cannot forge.
- Clock reads and sleeps return typed platform results. Durations use monotonic
  absolute deadlines, timestamps retain their clock identity, and
  `clock_nanosleep` retries cannot accumulate relative-delay drift.
- `std/platform/linux/arch.ysa` dispatches on the target architecture at
  compile time; upper layers see target-independent signatures.
- `std/platform/linux/{file,time,terminal,event,net,process,sync,signal,dns,memory}.ysa`
  are converted. Networking uses socket/connect/bind/listen/accept4 with
  pure-ysa byte-order helpers and fcntl for non-blocking mode; process
  control uses fork/execve/wait4 with `/bin/sh -c` behind `run_shell`;
  mutexes and condition variables are futex-based; signal handlers install
  through rt_sigaction with an x86_64 sigreturn trampoline; DNS resolves via
  /etc/hosts first and then a UDP stub query parsed from the response wire
  format. Environment operations use a locked copy-on-write table without
  libc. Child processes inherit the current table. Threaded I/O uses pthreads
  in hosted builds and guarded clone threads in kernel-direct builds.
- The internal `std/platform/linux/iouring.ysa` backend owns its submission and
  completion mappings. It supports lifetime-safe NOP operations and synchronous
  READ and WRITE operations through ring-owned transfer mappings, with typed
  results and release/acquire tail publication. It reads ring masks and entry
  counts from mapped memory, matching current-kernel offset layouts.
- Inline-assembly-written locals may now escape their frame: assembly is the
  documented external-contract boundary alongside FFI, which lets syscall
  wrappers mint pointers from kernel results.
- Non-GC allocation works without libc through the ordinary Linux mmap
  allocator. Kernel mode provides the freestanding memory symbols needed by
  generated code.
- Every kernel-direct root object owns the complete freestanding memory-symbol
  family (`memset`, `memcpy`, `memmove`, `memcmp`, and `strlen`), including
  string-match support in non-GC and GC executables.
- GC allocation works without libc. The kernel GC uses mmap-backed allocation,
  futex-based stop-the-world coordination, clone-based registered threads, and
  typed root frames. Concurrent collection requests coalesce, and futex
  broadcasts use Linux's bounded 32-bit wake count.

## Manual Memory and Raw Capability

The roadmap for reaching C/Zig-grade low-level power lives in
[docs/roadmap-raw-and-nogc.md](docs/roadmap-raw-and-nogc.md). It tracks four
workstreams: manual-memory parity (zero-GC executables), an opt-in raw
capability layer with defined behavior, the performance work that falls out of
both, and their sequencing.

Open items feeding into that roadmap:

- The public virtual-memory mapping owner remains blocked on a representation
  that callers cannot forge; the raw pointer-minting builtin in the roadmap is
  its designated solution.
- Self-referential and intrusive data structures (linked lists, graphs) need
  either documented arena patterns or targeted compiler work; findings go to
  workstream A4.

## Assertions and Build-Controlled Checks

[docs/roadmap-tigerstyle.md](docs/roadmap-tigerstyle.md) tracks TigerStyle support.
`@assert` is implemented across native, interpreter, and compile-time execution.
All three execution modes identify each captured occurrence by source line and column, including skipped expressions.
Compile-time reports preserve exact expression text and locate call sites across imports.
Interpreter traces locate imported and generated frames from the source snapshot used during compilation.
Shared runtime effect summaries and known recursion groups are also implemented.
`build.ysa` supports recursion checks, Git dependency restrictions, source limits, and a check for written fixed-width integer types.
The fixed-width check permits inferred types, including array lengths and indices. Bounds checks remain independent of this policy.
Shadowing is an unconditional language error across the original AST, including primitive type names, unused code, and unselected tests.
The compiler and language server enforce these settings.
The remaining work includes:

- Complete native assertion unwinding and compile-time value types.
- Configure allocation restrictions, loop bounds, stack
  budgets, and additional source checks through `build.ysa`.
- External recursion contracts are implemented through the `.non_recursive` option on
  `@extern`, `@asm`, and `@globalAsm`. By-value callable targets now propagate
  through fields, fixed arrays, arguments, returns, closures, and protocol tables.
  Fixed arrays merge element targets without expanding array lengths. Reference
  aliases, slices, unknown-length views, and additional value representations remain open.
- Extend shared compiler and LSP enforcement with each additional check.
- Support custom standard libraries and allocators without special exemptions.
- Complete allocator ownership and external-effect contracts. STD, compiler
  fixtures, system examples, and native tests now use `std.mem.Allocator` or
  fixed arrays. The old raw allocator type, constructor, and specialized MIR
  operations are removed. Methods named `free` or `realloc` receive no special
  compiler treatment. `@createGC` returns the built-in `Gc` struct, whose
  ordinary `allocator()` method returns `std.mem.Allocator`. Heap tracing uses
  collector-supplied visitors for typed
  reference fields. Native stack roots use typed frames. Pointer and slice types
  have no allocator or GC ownership flags. Atomic pointer writes publish through
  the collector barrier. Shared allocator callbacks
  preserve element layout and trace metadata. GC release defers reclamation;
  resize preserves old
  references until collection.


Allocation and bound policies remain planned. The roadmap records unresolved
lifecycle and external-effect contracts, plus the required conformance work.

## Deterministic Application Testing

Planned work for applications that use TigerStyle:

- Provide explicit time, randomness, and I/O inputs for deterministic tests.
- Record the seed and event sequence so a failing run can be replayed.
- Support controlled short reads, timeouts, interrupted operations, and I/O
  failures without real network or clock dependencies.
- Exercise fixed-capacity exhaustion and allocation failure during startup.
  Custom libraries and allocators must be usable in these tests.
- Add an example that allocates storage during initialization, then processes
  bounded batches without further dynamic allocation.
- Exercise invariant failures and resource limits in the interpreter and each
  supported native target. Retain each corrected failure as a regression case.

## Release Gate

Run these commands before an alpha release:

```text
cargo fmt --all -- --check
cargo fmt --manifest-path crates/ysa-kernel-gc-runtime/Cargo.toml -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --manifest-path crates/ysa-kernel-gc-runtime/Cargo.toml --all-targets --target x86_64-unknown-linux-gnu -- -D warnings
cargo clippy --manifest-path crates/ysa-kernel-gc-runtime/Cargo.toml --all-targets --target aarch64-unknown-linux-gnu -- -D warnings
cargo run -p xtask -- test-all-platforms
cargo run -p xtask -- e2e-matrix --target x86_64-linux --release
cargo run -p xtask -- e2e-matrix --target aarch64-linux --release
cargo run -p xtask -- fuzz-front-end
cargo run -p xtask -- fuzz-mir
cargo run -p xtask -- gc-stress --target x86_64-linux
cargo run -p xtask -- gc-stress --target aarch64-linux
cargo run -p xtask -- benchmark
```

Build each release bundle with the versions in `release/toolchain.toml`. The
bundle command verifies its checksum, compiler, LSP, and bundled standard
library in an isolated directory.
