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
- `ysa-db` owns incremental queries, project evaluation, and shared source loading.
- `ysa-mir` defines, builds, and validates MIR.
- `ysa-midend` optimizes validated MIR and computes runtime effects.
- `ysa-runtime` interprets MIR.
- `ysa-backend-llvm` emits native LLVM IR and object files.
- `ysa-driver` selects native build options and builds artifacts from shared project results.
- `ysa-lsp` serves IDE requests from `ysa-db`.
- `ysa-format` formats source.
- `ysa-diagnostics` owns source locations, diagnostic records, and assertion report limits.
- `ysa-target` owns target descriptions and backend-independent build selections.
- `ysa-alloc-runtime` implements the native GC and allocation shims.
- `ysa-kernel-gc-runtime` implements the libc-free Linux GC provider.
- `ysa-cli` exposes the compiler commands.

## IDE Queries

The LSP uses the same declared, elaborated, typed, and program-graph results as
the build pipeline. It does not run a separate semantic implementation.

The shared query layer provides diagnostics, completion, hover, definitions,
references, rename, semantic tokens, inlay hints, signature help, and code
actions.

## Assertion reports

MIR stores assertion operands and unresolved source metadata separately.
The database resolves the condition, capture labels, and location from the
original procedure source. Generated procedures retain their definition source.
The interpreter and native backend reject missing report metadata.

The native backend retains its assertion helpers by function identity.
An application symbol with the same name cannot replace a reporting helper.
Compile-time and interpreter reports share string escaping and formatting limits.
The native formatter emits equivalent operations in LLVM.

See [Assertions](reference.md#assertions) for the current behavior and limits.

## Runtime effect analysis

`Database::runtime_effects(source_id)` provides an incremental analysis query.
`ysa-midend::effects::analyze_runtime_effects` computes the result from validated MIR.
Source edits, imported code, target changes, and test selection invalidate dependent results.

Each procedure has direct effect sites, resolved calls, and a transitive effect set.
Effects include allocation, deallocation, collection, writes through references,
synchronization, threads, and assertion failures.
Native calls, unresolved procedure pointers, dynamic dispatch, and inline assembly
retain explicit unknown effects. Global assembly has a separate unknown flag.
The analysis does not infer effects from procedure or allocator names.

Known stack allocation remains separate from dynamic allocation.
A runtime-selected allocator contributes every possible backing strategy.
Bounds on stack requests still need proof. Local array updates do not count
as writes through references. The analysis excludes unreachable control-flow blocks.

Resolved worker entries propagate effects across thread boundaries.
Synchronous call cycles form separate recursion groups. Unknown callbacks and
assembly prevent a claim that all recursion is absent.
The graph algorithms use explicit work lists instead of recursive compiler calls.
The result provides shortest call paths to direct effect sites for future diagnostics.
Clients resolve function IDs through the program graph to preserve generated source provenance.

This analysis supports the [TigerStyle roadmap](roadmap-tigerstyle.md).
It does not prove memory, stack, or timing bounds.
Lifecycle boundaries and external effect contracts remain planned.

## Build-controlled checks

`std.build.Graph.checks.forbid_recursion` selects the first semantic build restriction.
The database stores `BuildChecks` as an incremental input for each output root.
Changing this input invalidates policy diagnostics without recomputing unchanged runtime effects.
Both MIR diagnostics and full editor diagnostics include the policy result.
Source-limit queries operate on original syntax, independently of semantic analysis.
The parser preserves procedure body spans; a separate raw parse query retains tests before entry selection.
Line checks count source columns. Body checks index physical line starts and use brace spans.
Source traversal applies each package's own limits and skips the compiler's standard library.
The driver includes source violations even when type errors prevent MIR construction.

The recursion check reports calls within synchronous recursion groups and rejects unresolved runtime boundaries.
It resolves operation spans through the program graph, including specialized and generated procedures.
Package source identities retain a separate physical path for policy diagnostics and assertion reports.
Global assembly diagnostics use the original semantic spans.

`ysa-db::project` evaluates build scripts and resolves project graphs for the driver and editor.
The shared source loader preserves open buffers and selects active target imports.
Project resolution rejects prohibited Git declarations before checkout and propagates the restriction through path dependencies.
After graph evaluation, source limits also check each build script and its local imports.
The editor reevaluates configuration after source changes and republishes diagnostics across open documents.
It checks declaration tests separately, then restores the ordinary source view.
Invalid build scripts remain errors even when policy analysis cannot run.

Native compilation runs policy checks before object-cache lookup.
Cache identities include effective checks and physical source paths.
The [project guide](projects-and-packages.md#semantic-checks) documents usage and current limits.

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
