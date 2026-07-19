# YSA LLVM Backend Direction

This document defines the backend shape for native code generation.

The immediate supported target set is intentionally small:

- Linux `x86_64`
- Linux `aarch64`

That matches the practical target set we want for the first real backend pass and keeps the ABI, layout, and cross-arch test surface bounded.

## Backend Boundary

The LLVM backend should remain a single isolated crate:

- [ysa-backend-llvm](/home/du/Code/ysa/crates/ysa-backend-llvm/src/lib.rs)

Its job is:

- lower YSA MIR to LLVM IR,
- own target triple and machine configuration,
- emit object files,
- later link executables,
- later optionally expose textual LLVM IR for debugging.

No other crate should talk directly to LLVM or Inkwell.

## First-Class Targets

The backend owns a first-class target model instead of taking free-form strings.

Today that model is:

- `Target::LINUX_X86_64`
- `Target::LINUX_AARCH64`

Each target must define at least:

- LLVM triple
- object and executable conventions
- pointer size
- external execution strategy for tests

This avoids target logic being spread across CLI flags, backend internals, and test scripts.

## Inkwell / LLVM Choice

The intended implementation stack is:

- Inkwell
- LLVM 21

That should be wired through one backend context that owns:

- LLVM context
- module
- builder
- target machine
- cached lowered types
- function map

The backend should not expose Inkwell types outside the crate.

## MIR Contract For Codegen

LLVM lowering should only consume MIR, never sema directly.

The current MIR direction already gives the right basis:

- typed locals
- explicit basic blocks
- `Goto`
- `Switch`
- `Rvalue::Binary`
- `Rvalue::AggregateStruct`
- `Rvalue::Call`
- projected places by field index

That means codegen can lower:

- locals to allocas or SSA values
- field projections to GEP/indexed access
- struct aggregates to inserts/stores
- direct calls by canonical function identity
- control flow through explicit block terminators

## Target Scope

For the first backend milestone, only support:

- integer and bool values
- string as its existing runtime view representation
- plain C-layout structs
- direct procedure calls
- returns
- `match`/switch control flow

Do not guess on unsupported features.
Emit explicit backend errors instead of partial lowering.

## Layout Source Of Truth

The semantic layout model remains the source of truth for:

- field order
- size
- alignment
- struct padding

LLVM lowering must not recompute layout independently.

That is especially important because plain `struct` is already defined as C-style layout by default.

## Cross-Architecture Test Strategy

We are developing on `x86_64`, but we want real `aarch64` execution coverage from the start.

The execution model for backend tests should be:

- host `x86_64` binaries run directly
- `aarch64` Linux binaries run through `qemu-aarch64 -L <sysroot>`

The backend crate now has an execution-plan abstraction for this:

- native target: run binary directly
- arm64 target: run `qemu-aarch64 -L <sysroot> <binary>`

That lets codegen tests share one execution path without embedding ad hoc shell logic in every test.

## Cross-Link Contract

Executable linking is intentionally explicit and toolchain-driven.

The config model should separate:

- build defaults,
- target selection,
- backend selection,
- source-declared native dependencies,
- runtime execution configuration.

The driver now resolves an internal model with:

- build target,
- backend,
- build profile,
- inferred linker toolchain,
- execution runner.

Host target linking defaults to:

- backend `llvm`
- profile `dev`
- `clang`
- direct execution on supported Linux hosts

Linux `aarch64` defaults to:

- `aarch64-linux-gnu-gcc`
- `qemu-aarch64 -L <sysroot>`

The sysroot path must point at an installed aarch64 Linux sysroot.

Today configuration can come from:

- project config in the nearest `ysa.toml`
- CLI flags like `--target`, `--backend`, `--profile`, `--release`, and `--runner`
- compiler-bundle or installed-toolchain discovery for the arm64 target runtime

The intended precedence is:

1. target/profile CLI flags
2. target-scoped backend/runtime project config in the nearest `ysa.toml`
3. project build defaults in the nearest `ysa.toml`
4. toolchain environment discovery
5. host inference

Config shape:

```toml
[build]
default_target = "x86_64-linux"
backend = "llvm"
profile = "dev"

[targets."aarch64-linux"]
backend = "llvm"

[targets."aarch64-linux".runtime]
runner = ["qemu-aarch64", "-L", "/opt/sysroots/aarch64-linux-gnu"]

[targets."aarch64-linux".llvm]
cpu = "generic"
features = []
relocation_model = "default"
code_model = "default"
```

The schema is strict. Linker executables, arbitrary linker arguments, and native
library requirements are not accepted as project configuration. YSA source uses
`@link(...)` for native dependencies; the driver discovers the target toolchain.
Runtime runners remain target-scoped execution configuration.
Canonical names are also strict. Use `x86_64-linux` or `aarch64-linux` for targets and `dev` or `release` for profiles.

Only backend `llvm` is implemented today.

If a required sysroot is still missing after toolchain resolution, the driver must fail with a clear error instead of trying to guess a toolchain or silently degrading to another execution path.

## Native GC Contract

The current native GC path is implemented for:

- Linux `x86_64`
- Linux `aarch64`

For GC-enabled code, the backend/runtime contract is:

- GC-enabled functions use LLVM `statepoint-example`
- GC-managed references lower to `addrspace(1)`
- release code runs the normal optimizer before `place-safepoints` and
  `rewrite-statepoints-for-gc`, so LLVM computes roots from the final optimized SSA graph
- GC allocation/reallocation wrappers stay uninlined so their `addrspace(1)` returns remain
  unambiguous base pointers during statepoint rewriting
- the native entry keeps its managed call uninlined so safepoints cannot move ahead of runtime
  creation and thread registration
- the runtime parses `.llvm_stackmaps` from the final ELF image
- generated GC frames retain frame pointers and unwind tables
- collection resolves every registered thread's full stack from recorded machine locations
- the initial and final root snapshots stop mutators briefly; marking runs concurrently between
  them, and snapshot sweeping finishes before the final stop is released
- traced heap loads/stores and traced bulk operations use atomic acquire/release edges and an insertion barrier
- ordinary native calls exit and re-enter managed execution explicitly
- native externs reject GC references unless declared with `.gc_unsafe`; that mode borrows references only for the dynamic call and excludes collection for that interval

This is an exact safepoint-based collector interface, not a conservative stack scan.
The collector is nonmoving and traces recursively generated layouts for GC
pointers, slices, aggregates, options, error unions, and fixed arrays.

## Test Layers

The backend test stack should grow in this order:

1. Target model tests
- triple mapping
- execution plan mapping
- pointer-size expectations

2. LLVM IR shape tests
- emitted module triple
- function signatures
- struct lowering shape
- switch lowering shape

3. Object emission smoke tests
- object bytes emitted for `x86_64`
- object bytes emitted for `aarch64`

4. End-to-end execution tests
- compile YSA source to native executable
- run directly on `x86_64`
- run through `qemu-aarch64` for arm64
- compare stdout / exit code

The driver e2e tests can be retargeted as a suite with
`YSA_NATIVE_E2E_TARGET`. The default is the host target. To run the same native
e2e tests through QEMU arm64:

```sh
YSA_NATIVE_E2E_TARGET=aarch64-linux \
cargo test -p ysa-driver
```

The arm64 run uses the normal `aarch64-linux-gnu-gcc` linker and the resolved
runner `qemu-aarch64 -L <sysroot>`. Tests that cover x86_64-only aggregate C
ABI behavior skip when the e2e target is not Linux `x86_64`.

5. Cross-target regression tests
- the same source should produce equivalent observable behavior on both targets

## First Backend Milestone

The first meaningful backend milestone should be:

- lower a single-file YSA program with direct calls and `match`
- emit an object file for Linux `x86_64`
- emit an object file for Linux `aarch64`
- link and run
- verify `aarch64` through `qemu-aarch64`

That is the point where the LLVM backend becomes real instead of a placeholder.

## Immediate Next Steps

1. Add a backend driver API that accepts `CodegenOptions` instead of raw target strings.
2. Add a textual LLVM IR emission path before object emission.
3. Wire Inkwell/LLVM 21 into `ysa-backend-llvm` behind the current target model.
4. Add end-to-end backend tests that compile and run a tiny YSA program on host and arm64-via-qemu.
