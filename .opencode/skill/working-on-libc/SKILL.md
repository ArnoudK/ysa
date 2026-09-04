---
name: working-on-libc
description: >
  Use when implementing or extending YSA's own system layer (the libc
  replacement): syscall wrappers, memory, file/network IO, process, thread,
  time, or signal code in std/platform, or any compiler feature whose purpose
  is to make that layer possible (freestanding builds, layout
  guarantees, intrinsics, symbol controls).
---

# Working on the YSA system layer (libc replacement)

YSA does not bind to glibc or musl. It maps directly onto the kernel through
its own syscall layer, so the language controls its whole runtime story.
Windows support must slot in later without redesigning this layer, and
x86_64 and AArch64 are equally first-class.

General project rules in `AGENTS.md` always apply. This skill adds the
system-layer-specific ones.

## Design rules (non-negotiable)

1. **Type safety over raw ABI.** Public APIs take slices (`[]T`, `[*]T`) and
   typed views, never `^mut u8` plus a length pair. Raw pointers and integer
   registers exist only inside syscall veneers.
2. **Errors as values.** Kernel error codes become typed error-union returns
   (`!T`) at the public layer; options (`?T`) for absent values; tagged unions
   for multi-shape results. Never leak errno-style integers upward.
3. **All IO goes through the platform IO abstraction** (`std/platform`), so a
   blocking syscall backend can later be swapped for an async/event-loop one
   without touching callers. Code above the abstraction never issues syscalls
   directly.
4. **One implementation per feature**, selected by comptime
   `match builtin.target.os / .arch` following the existing
   `std/platform/current.ysa` dispatch pattern. Per-OS code lives in
   `std/platform/<os>/`; per-arch constants live in
   `std/platform/<os>/<thing>_<arch>.ysa`.
5. **Unsupported targets fail loudly**: `@compileError` for unimplemented
   OS/arch combinations — never a silently wrong fallback.
6. **No host libc symbols in kernel-direct output** (verify with `nm` on build
   artifacts: only YSA, GC/alloc runtime, and kernel boundaries allowed).
   Hosted implementations can use explicitly declared C or pthread APIs.
7. Every public API ships with docs and an executable example.

## Compiler prerequisites (do these before the layer needs them)

Each item blocks part of the layer. Mark done only when it has unit tests
plus e2e coverage on both architectures.

1. [x] **Freestanding / no-runtime builds**: exporting `_start` switches the
       build to freestanding — no `ysa_main_entry` wrapper, no host entry
       shim, no YSA runtime archive, linked with `-nostdlib -static`
       (`CodegenOptions.emit_entry_wrapper`, driver detection in
       `entry.rs::freestanding_start`). Milestone met: an empty `_start`
       links into a static binary alone on both arches. Still open:
       explicit argc/argv/envp parameters for `_start`.
2. [x] **Memory intrinsics + volatile**: `@memCopy`/`@memCopyN`/`@memSet`
       (slice-based, bounds- and overlap-checked) lower to LLVM memory
       intrinsics — byte `@memSet` is a single `llvm.memset`, so a YSA
       implementation of the libc mem* functions cannot recurse into itself.
       `@volatileLoad`/`@volatileStore` mark single accesses volatile and are
       native-only. Note: for large unknown sizes LLVM may still emit a call
       to external `memcpy`/`memset` symbols; the layer must provide those
       symbols itself (asm implementations) when linking `-nostdlib`.
3. [~] **Struct layout guarantees**: declaration-order fields with C
       alignment rules are the defined behavior, and `@offsetOf(T, "field")`
       lets declarations assert their offsets at compile time (e2e:
       `abi/struct_layout`). Scalar union members overlap at offset zero and
       use maximum size/alignment; unsupported non-scalar members are rejected.
       Still open: `packed` structs and non-scalar union representation.
4. [x] **Global assembly**: top-level `@globalAsm(["..."])` directives retain
       located source lines through sema and MIR, emit only in their declaring
       source module's object, and have native x86_64/AArch64 e2e coverage.
5. [x] **Symbol controls**: the optional `@export` control array supports
       `.weak`, `.hidden`, `.section("name")`, and `.alias("symbol")`; controls
       retain located diagnostics through sema/MIR, and emitted ELF symbols
       and sections are verified on x86_64 and AArch64.
6. [x] **Aggregate C-ABI returns**: extern calls and exported C definitions
       return by-value structs through x86_64 System V and AArch64 AAPCS64
       register or hidden-result conventions. Unit tests and bidirectional
       Clang integration cover small integer, split, homogeneous-float, mixed,
       and large indirect returns on both architectures. Aggregate parameters
       on exported definitions remain unsupported.
7. [x] **Linker integration**: shared outputs carry a default or configured
       SONAME. Kernel-direct executables remain static by default or embed an
       explicit target-visible dynamic-loader path in `PT_INTERP`. Dynamic
       output uses PIC/PIE and the same generated x86_64/AArch64 YSA CRT, with
       no implicit libc dependency. ELF metadata, undefined symbols, static
       regression behavior, and runtime startup are tested on both targets.
8. [ ] **Thread-local storage**: threads are implemented, but general TLS still
       needs one ABI shared by static startup, dynamic startup, low-level clone
       workers, and the GC runtime before source-level TLS can be exposed.

## Layer checklist (build bottom-up)

Every item = per-arch syscall veneer + typed wrapper + e2e case.

1. [~] **Syscall veneers**: both architectures have direct `@asm` veneers and
       per-arch numbers. Linux file and socket byte transfers now cross one
       validated errno decoder and expose slice-based typed platform operations;
       datagram addresses are host-order values rather than kernel out-pointers.
       Still open: move the remaining operations onto that typed boundary.
2. [~] **Memory**: mmap, munmap, and mprotect support allocators, GC, workers,
       and io_uring. Still open: one target-dispatched typed mapping owner API.
3. [~] **mem/str**: backend and GC runtime fragments provide several required
       symbols. Still open: one canonical owner for the complete family,
       including memcmp, in every kernel-direct output mode.
4. [~] **Filesystem + IO**: file operations, typed IO protocols, ppoll, and
       io_uring exist. Still open: route concrete operations through a
       swappable IO backend instead of calling the Linux backend directly.
5. [~] **Process & signals**: process creation stages argv before `fork`, keeps
       the child path to `execve` then `exit_group`, and validates typed exact-
       child wait results. Shell execution shares that implementation.
       Environment access has its own typed boundary with atomic lookup and
       locked copy-on-write mutation; fork inherits the locked snapshot.
       Current-process delivery is typed and no longer bypasses the platform
       boundary. Per-thread masks use typed `rt_sigprocmask` query/update
       operations. Current and parent identities are nominal values, including
       explicit parent absence. Still open: retained high-level signal-handler
       lifetimes and broader process controls.
6. [x] **Time**: typed clock reads and absolute `clock_nanosleep` support real,
       monotonic, and boot deadlines. Duration sleeps use monotonic deadlines;
       interruption retries preserve the original target time.
7. [~] **Threads**: hosted pthread and kernel clone workers support join.
       Still open: general TLS, detach, and one public typed spawn API.
8. [~] **Sockets/net and terminal**: TCP, UDP, readiness, and terminal modes
       exist. IPv4 DNS lookup validates length-bearing names and keeps packet
       parsing behind a typed resolver boundary. Still open: route readiness
       through one shared IO/event backend.
9. [~] **Startup**: generated `_start` extracts argc/argv/envp and calls main.
       Still open: auxv handling, general TLS setup, and explicit parameters
       for a source-owned freestanding `_start`.

## Per-change checklist

Before finishing any change to this layer or its compiler prerequisites:

- [ ] Builds and passes e2e on x86_64-linux AND aarch64-linux
      (`cargo run -p xtask -- e2e-matrix --target ... --release`); add
      `targets = [...]` in the case TOML only if genuinely arch-specific.
- [ ] New e2e case added if user-visible; native-only cases set
      `interpreter = false` with an `interpreter_reason`.
- [ ] `nm` on produced objects shows no unexpected host-libc symbols.
- [ ] Public surface uses slices/errors/options; no raw pointer + length
      pairs, no integer error codes.
- [ ] Syscall-touching code lives below the IO abstraction.
- [ ] Windows/unimplemented targets hit explicit `@compileError`, not wrong
      behavior.
- [ ] `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets
      -- -D warnings` pass.
