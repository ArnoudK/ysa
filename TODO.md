# YSA Active Milestone: Language And Systems Completion

Compiler correctness, full runtime-capable x86_64/AArch64 conformance,
fuzz/stress infrastructure, private-by-default visibility, declaration-level
tests, recursive match patterns, explicit atomics, C-compatible noncapturing
callbacks, and the basic `std.thread` lifecycle API are implemented. Native
AArch64, sanitizer, and stress gates remain mandatory in CI; QEMU is
supplemental.

The implemented language is documented in [`docs/reference.md`](docs/reference.md).
Compiler invariants and error propagation are documented in
[`docs/compiler-architecture.md`](docs/compiler-architecture.md). This file lists
only active work in the current milestone.

## Function And Protocol Values

- Represent every callable value as a code pointer plus environment pointer.
  Noncapturing procedure values carry a null environment.
- Add explicit capture lists and caller-selected environment allocation. Reject
  implicit captures and implicit allocation with located diagnostics.
- Use the same callable representation in direct calls, indirect calls,
  threaded tasks, evented tasks, and C callback validation.
- Add `@protocol(P)` dynamic values as an object pointer plus immutable method
  table. Keep protocol-constraint calls statically dispatched.

## Atomics And Threads

- Add `std.sync` mutex and condition-variable APIs over the Linux platform
  layer.
- Register spawned threads with the owning GC before managed execution and
  unregister them after their final root state is published.

## Opaque Handles And C FFI

- Add module-owned opaque types. Outside their defining module, reject field
  access, construction, size queries, and casts; allow typed pointer use.
- Reject C-variadic YSA procedure definitions and require `@cVarArg`
  conversions for every variadic C-call argument.
- Add explicit exported-symbol declarations and validate the selected target's
  C ABI before MIR construction.
- Diagnose ownership, borrow duration, GC retention, and callback lifetime
  violations at the FFI declaration or call boundary.

## Compile-Time Parity

- Keep the semantic ordered match decision tree shared by comptime and MIR.
- Support every ordinary field, option, error, payload, recursive-pattern, and
  supported-call operation in the comptime VM. Any unsupported operation must
  produce one located diagnostic; no alternate evaluator is permitted.

## Required Coverage

Each change must include parser, malformed-input diagnostic, semantic, MIR,
interpreter, native x86_64, and native AArch64 coverage where applicable. Every
fixed compiler panic also requires a minimal regression and deterministic fuzz
seed. Public standard-library APIs require documentation and an executable
example.

## Acceptance Gate

A parallel build-style workload and callback-heavy C integration must compile
without application-specific compiler hooks and behave identically in the MIR
runtime and native x86_64/AArch64 execution. Formatting, strict Clippy, the full
workspace suite, fuzz seeds, sanitizers, and repeated native threaded GC stress
must remain green.
