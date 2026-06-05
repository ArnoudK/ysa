# TODO

This file tracks active work only. Completed implementation history belongs in
commit history and focused design docs, not in the TODO list.

## Error And Diagnostics

- Keep all compiler diagnostics source-located and suitable for LSP display.

## IO And Platform

- Make `std.platform.current` target-match with `@target()` once declaration
  discovery is target-aware. Public platform facades already bind through
  `std.platform.current`.

## GC

The current collector is exact stop-the-world marking/sweeping after a
background worker requests a safepoint. True concurrent collection still needs:

- Dirty-card scanning and clearing.
- Write barrier coverage for aggregate GC views.
- Concurrent gray queue and object mark bits.
- Exact stack-map roots feeding the concurrent mark phase.
- Mutator resume after initial root snapshot while marker drains work.
- Deferred sweep safety and reclaimed-byte accounting.
- Final dirty-card rescan before sweep.
- Allocation threshold tuning and benchmarking.

## Compiler Memory And IR Size

Goal: reduce structural allocations and repeated cloning across syntax, sema,
MIR, midend, backend, and LSP without adding parallel implementations.

Done:

- Replaced `DeclTable.by_id` with a dense `Vec<Option<DeclInfo>>`.
- Changed `CanonicalPath.instantiation` to shared `Arc<str>`.
- Reduced repeated head-reference vector construction in type head resolution.
- Removed duplicated MIR struct field-type lookup maps.
- Replaced midend local liveness/remap hash tables with dense vectors.
- Removed temporary projection `concat()` allocations in MIR lowering.
- Added allocation-free MIR size stats and compile-output MIR pipeline timing.
- Added native-build backend object-emission and link timing metrics.
- Changed MIR place projections to stack-backed small vectors.
- Changed canonical path segments to stack-backed small vectors.
- Changed `ModuleKey` payloads to shared `Arc<str>` so canonical-path and type
  clones do not duplicate module path text.
- Changed MIR call argument lists and protocol constraint lists to stack-backed
  small vectors.
- Changed sema proc parameter lists to stack-backed small vectors.
- Added a shared syntax visitor and moved proc/const syntax collection onto it.
- Added driver allocation-count instrumentation and installed it for the CLI and
  driver tests.
- Changed syntax diagnostic/documentation notes to stack-backed small vectors.
- Removed unused interner/type-id scaffolding until the pipeline has a hot path
  that consumes it directly.
- Collapsed repeated import/type-reference/proc/const syntax collection onto
  shared traversal helpers.
- Removed several temporary vectors in DB/program graph, MIR lowering setup, and
  MIR GC analysis.
- Removed temporary display/join vectors from type-call formatting.
- Removed fake syntax-node allocation from qualified type alias resolution.
- Removed fake syntax-node allocation from unresolved generic type-call
  canonicalization.
- Removed temporary join vectors from protocol constraint names, type display,
  and specialization-key formatting.
- Removed temporary join vectors from IDE type/value display.
- Replaced unit-valued import visited maps with `HashSet`.
- Changed native C ABI eightbyte scratch buffers to stack-backed small vectors.

Next, in order:

- Start using `Symbol` in sema name-bearing structures while preserving display
  at diagnostics/LSP boundaries.
- Convert `CanonicalPath.segments` from `Arc<[String]>` to interned symbols.
- Convert module registry keys to numeric identities where possible.
- Introduce type interning only when a hot equality/lookup path is ready to use
  it in the same change.
- Collapse duplicated declaration shapes by moving toward declaration arenas and
  `DeclId` references instead of cloning `DeclHead`, `ProcHead`, and full decls.
- Replace other dense `HashMap<Id, T>` tables with typed vector arenas where the
  ID is a dense compiler-owned index.
- Simplify MIR call identity so functions and callees use IDs or interned
  symbols, and stringify mangled names only at backend/link boundaries.
- Split names and spans consistently with a compact `Name`/`NameId` shape so
  diagnostics and LSP keep source locations without duplicating strings.
- Change hot APIs that only need iteration to accept slices/iterators instead of
  forcing temporary `Vec<&T>` construction.
- Extend the syntax visitor and add sema visitors/folders to remove duplicated
  recursive traversal code in import collection, type references, diagnostics,
  formatting, and IDE lookup.
- Move diagnostics toward structured/lazy diagnostic kinds, rendering strings at
  CLI/LSP boundaries.
- Delay parser string allocation for identifiers/literals: keep source spans or
  intern once at AST/module construction, and allocate string literal contents
  only when escape decoding is required.

## Later

- Dynamic protocol objects with explicit `@protocol(P)`.
- Function values with captures or an explicit closure/task type.
- Dedicated syscall/platform builtins if `@extern(.c, ...)` is not enough.
- REPL on top of the same query graph as build and LSP.
