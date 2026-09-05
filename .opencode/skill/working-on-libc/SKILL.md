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

## Workflow

1. Read `TODO.md` and inspect the current implementation before selecting work.
   Do not duplicate status or implementation inventories in this skill.
2. Identify the lowest missing prerequisite for the requested system feature.
   Implement that prerequisite first.
3. Trace every caller of a raw syscall wrapper before changing its signature.
   Migrate all callers in the same change or keep the wrapper private.
4. Keep runtime strata separate unless a stable shared ABI already exists.
   Source standard-library modules, compiler-generated helpers, and native
   runtime crates must not depend on each other through accidental symbols.
5. Do not expose a resource owner whose representation callers can forge.
   Keep the capability internal until the language can enforce its invariants.
6. Remove unsafe or obsolete public paths instead of retaining parallel legacy
   APIs. Record deferred design work in `TODO.md`.
7. Add focused tests for invalid input, kernel failure decoding, cleanup, and
   repeated lifecycle operations. Add native e2e coverage for public behavior.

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
- [ ] Rust test commands use no more than 10 test threads and build jobs.
