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
with `ysa build --nolibc`; the driver then links `-nostdlib -static`, skips the
C entry shim, and emits a kernel-direct `_start` that calls the entry wrapper
and terminates through `exit_group`.

Layering, bottom-up:

- `std/platform/linux/syscall_x86_64.ysa` and `syscall_aarch64.ysa` own every
  register choice and syscall number; failures are negative errno values in
  the result register, so thread-local errno state is gone.
- `std/platform/linux/arch.ysa` dispatches on the target architecture at
  compile time; upper layers see target-independent signatures.
- `std/platform/linux/{file,time,terminal,event,net,process,sync,signal,dns}.ysa`
  are converted. Networking uses socket/connect/bind/listen/accept4 with
  pure-ysa byte-order helpers and fcntl for non-blocking mode; process
  control uses fork/execve/wait4 with `/bin/sh -c` behind `run_shell`;
  mutexes and condition variables are futex-based; signal handlers install
  through rt_sigaction with an x86_64 sigreturn trampoline; DNS resolves via
  /etc/hosts first and then a UDP stub query parsed from the response wire
  format. Threads and the environment table still call libc (threads route
  through the GC runtime).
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

Remaining work:

- Move thread creation onto clone3/clone so std.thread stops routing through
  the GC runtime archive, and capture envp at kernel-direct startup so the
  environment table can drop its libc setenv/getenv dependency.
- Make the garbage-collected runtime libc-free (mmap growth, futex waiters,
  clone-based threads, unwind-free stack maps) so GC programs can use
  `--nolibc`; today that combination reports a linker error naming the
  missing runtime symbols.
- Kernel-direct startup supports both `main()` and `main(args: []string)`;
  the assembly stub forwards argc/argv/envp into `ysa_kernel_main`, which
  builds the slice through the kernel allocator and records the environment
  base in `ysa_kernel_environ` for future environment support.

## Release Gate

Run these commands before an alpha release:

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p xtask -- test-all-platforms
cargo run -p xtask -- e2e-matrix --target x86_64-linux --target aarch64-linux --release
cargo run -p xtask -- fuzz-front-end
cargo run -p xtask -- fuzz-mir
cargo run -p xtask -- gc-stress --target x86_64-linux
cargo run -p xtask -- gc-stress --target aarch64-linux
cargo run -p xtask -- benchmark
```

Build each release bundle with the versions in `release/toolchain.toml`. The
bundle command verifies its checksum, compiler, LSP, and bundled standard
library in an isolated directory.
