---
name: working-on-libc
description: >
  Use when implementing or extending YSA's own system layer (the libc
  replacement): syscall wrappers, memory, file/network IO, process, thread,
  time, or signal code in std/platform, or any compiler feature whose purpose
  is to make that layer possible (freestanding builds, variadics, layout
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
6. **No host libc symbols anywhere** in the layer (verify with `nm` on build
   artifacts: only YSA, GC/alloc runtime, and kernel boundaries allowed).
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
       `abi/struct_layout`). Still open: `packed` structs and union members
       beyond scalars — union storage is a single integer in codegen today,
       so aggregate/array members need their own representation change.
4. [ ] **Variadic procedure definitions** + va_list builtins (printf family).
5. [ ] **Global assembly** (the `GlobalAsm` AST node exists, parser/sema do
       not) for crt stubs and symbol aliases.
6. [ ] **Symbol controls**: weak, alias, section placement, hidden visibility.
7. [ ] **Aggregate C-ABI returns** (by-value struct returns across FFI).
8. [ ] **Linker integration**: soname, dynamic-linker path, crt replacement
       when executables link against this layer instead of glibc.
9. [ ] **Thread-local storage** once threads are real.

## Layer checklist (build bottom-up)

Every item = per-arch syscall veneer + typed wrapper + e2e case.

1. [ ] **Syscall veneers**: raw `@asm` stubs (x86_64: number in `rax`,
       `syscall`; AArch64: number in `x8`, `svc #0`), per-arch syscall number
       tables as comptime data, `-errno` → error-union mapping in one place.
2. [ ] **Memory**: `mmap`/`munmap`/`mprotect` backend; nothing below this
       line may depend on the GC.
3. [ ] **mem/str**: memset/memcpy/memmove/memcmp/strlen family in pure YSA.
4. [ ] **Filesystem + IO** through the platform IO abstraction: open/read/
       write/close/stat first; poll/epoll (and later IOCP on Windows) as the
       swappable backend behind it.
5. [ ] **Process & signals**: fork/exec/wait, signal mask/handlers.
6. [ ] **Time**: clock_gettime/clock_nanosleep mappings.
7. [ ] **Threads**: clone-based spawn, TLS setup, join/detach.
8. [ ] **Sockets/net** and **terminal** behind the same IO abstraction.
9. [ ] **Startup**: `_start` extracts argc/argv/envp from the initial stack,
       walks auxv, sets up TLS, calls main.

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
