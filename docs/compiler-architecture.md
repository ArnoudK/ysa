# Compiler Architecture

YSA uses one incremental compiler core for the CLI, LSP, REPL, interpreter, and
native backend. Each user-facing diagnostic keeps its source path and span.

## Pipeline

The compiler uses this pipeline:

```text
source registry
  -> syntax
  -> declared modules
  -> compile-time registration requests
  -> elaborated declarations
  -> typed headers and demanded bodies
  -> reachable program graph
  -> validated and optimized MIR
  -> MIR interpreter or LLVM backend
```

`ysa-db` stores the source inputs and target. Salsa tracks dependencies between
queries and invalidates only the affected results.

Declaration discovery does not require every procedure body. Body analysis is
demand-driven for diagnostics, IDE queries, specialization, and reachable MIR.

Compile-time code emits structured registration requests. Elaboration gives
each generated declaration a canonical identity and source provenance. Imported
and generated declarations use the same semantic tables.

The program graph resolves imports, generic specializations, entry points, and
exports. MIR construction analyzes only reachable runtime procedures.

MIR validation runs before interpretation and LLVM lowering. Invalid MIR
becomes a structured error with source information when a source span exists.

## Crates

- `ysa-syntax` parses source and retains spans.
- `ysa-sema` declares, elaborates, and checks semantic modules.
- `ysa-db` owns incremental compiler and IDE queries.
- `ysa-mir` defines, builds, and validates MIR.
- `ysa-midend` optimizes validated MIR.
- `ysa-runtime` interprets MIR.
- `ysa-backend-llvm` emits native LLVM IR and object files.
- `ysa-driver` resolves projects and builds native artifacts.
- `ysa-lsp` serves IDE requests from `ysa-db`.
- `ysa-format` formats source.
- `ysa-diagnostics` owns source locations and diagnostic records.
- `ysa-target` owns target descriptions.
- `ysa-alloc-runtime` implements the native GC and allocation shims.
- `ysa-kernel-gc-runtime` implements the libc-free Linux GC provider.
- `ysa-cli` exposes the compiler commands.

## IDE Queries

The LSP uses the same declared, elaborated, typed, and program-graph results as
the build pipeline. It does not run a separate semantic implementation.

The shared query layer provides diagnostics, completion, hover, definitions,
references, rename, semantic tokens, inlay hints, signature help, and code
actions.

## Error Boundaries

Parser and semantic errors are ordinary diagnostics. Backend failures keep the
source span and partial LLVM IR when available.

FFI is the only boundary that can depend on external safety rules. All other
invalid operations must become diagnostics or defined runtime traps.

Internal table corruption and impossible MIR states are compiler bugs. They do
not define language behavior and must not trigger a fallback implementation.

## Verification

The workspace uses unit tests, discovered end-to-end cases, front-end fuzzing,
MIR fuzzing, sanitizers, benchmark budgets, and repeated threaded-GC stress.
Native validation runs on Linux x86_64 and AArch64.

See [LLVM Backend](llvm-backend.md) for native lowering. See
[Getting Started](getting-started.md) for project commands.
