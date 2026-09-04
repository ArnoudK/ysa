# YSA Alpha Milestone

YSA 0.1.0 meets the alpha acceptance gate for Linux on x86_64 and AArch64.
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
  runtime invariants and include explicit messages.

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
  inside the Linux resolver boundary.
- Clock reads and sleeps return typed platform results. Durations use monotonic
  absolute deadlines, timestamps retain their clock identity, and
  `clock_nanosleep` retries cannot accumulate relative-delay drift.
- `std/platform/linux/arch.ysa` dispatches on the target architecture at
  compile time; upper layers see target-independent signatures.
- `std/platform/linux/{file,time,terminal,event,net,process,sync,signal,dns}.ysa`
  are converted. Networking uses socket/connect/bind/listen/accept4 with
  pure-ysa byte-order helpers and fcntl for non-blocking mode; process
  control uses fork/execve/wait4 with `/bin/sh -c` behind `run_shell`;
  mutexes and condition variables are futex-based; signal handlers install
  through rt_sigaction with an x86_64 sigreturn trampoline; DNS resolves via
  /etc/hosts first and then a UDP stub query parsed from the response wire
  format. Environment operations use a locked copy-on-write table without
  libc. Child processes inherit the current table. Threaded I/O uses pthreads
  in hosted builds and guarded clone threads in kernel-direct builds.
- `std/platform/linux/iouring.ysa` maps the submission and completion rings
  directly and supports NOP, READ, and WRITE operations with release/acquire
  tail publication; it reads ring masks and entry counts from mapped memory,
  matching current-kernel offset layouts.
- Inline-assembly-written locals may now escape their frame: assembly is the
  documented external-contract boundary alongside FFI, which lets syscall
  wrappers mint pointers from kernel results.
- Non-GC allocation works without libc: kernel mode emits mmap-backed
  allocator symbols (`ysa_kernel_*`) from the backend, so `@createAlloc`
  policies need no runtime archive.
- GC allocation works without libc. The kernel GC uses mmap-backed allocation,
  futex-based stop-the-world coordination, clone-based registered threads, and
  frame-pointer stack walks over a retained LLVM stack-map section.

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
