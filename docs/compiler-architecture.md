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

`ModuleRoots` (`ysa-sema/src/module_identity.rs`) names every source file. It
holds the standard library directory and each package's library directory, and
the innermost directory containing a file decides its identity: `std:/<path>`,
`package:<alias>/<path>`, or the normalized file path. The table lives on the
salsa `SourceCatalog` input, so changing the package set invalidates exactly the
queries that resolved imports through it. The source loader and sema's import
resolution both go through this one table, so a file has one module identity
whether it is the root, a package imported by name, or a relative import. The
editor builds one table across its open projects.

Declaration discovery does not require every procedure body. Body analysis is
demand-driven for diagnostics, IDE queries, specialization, and reachable MIR.

An immutable module-context query builds declaration and aggregate tables once.
Procedure-input queries select individual headers and syntax from the module.
Structural result equality preserves unchanged body queries across source revisions.
Syntax, analyzed procedures, and final MIR use shared immutable ownership.
Reading a cached result does not copy its tree.

Compile-time code emits structured registration requests. Elaboration gives
each generated declaration a canonical identity and source provenance. Imported
and generated declarations use the same semantic tables.

The program graph resolves imports, generic specializations, entry points, and
exports. MIR construction analyzes only reachable runtime procedures.

MIR preparation separates shared layouts and call signatures from procedure bodies.
The lowering context includes ordered function identities and transitive GC classification.
Each procedure has a tracked lowering query with this context and its own input.
Body edits can reuse other lowered procedures when these dependencies stay equal.
Module assembly attaches the current source snapshots after reuse.
Validation and optimization still operate on the complete assembled module.

MIR validation runs before interpretation and LLVM lowering. Invalid MIR
becomes a structured error with source information when a source span exists.

MIR place traversal uses one exhaustive operand inventory for analysis and mutation.
The optimizer marks dependencies from observable uses and removes unobserved assignments.
Each referenced local activates all its removable definitions, including definitions in other blocks.
This worklist avoids repeated scans through dead dependency chains and cycles.
The optimizer preserves effects, checked operations, and projected memory accesses.
Local compaction rewrites references in place and retains parameter indices.

GC root liveness uses packed bit sets in one snapshot buffer.
Assembly outputs kill definitions before the analysis adds input uses.
Output-only assembly operands never evaluate their unused input placeholders.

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

## Compiler module layout

The type checker lives in `ysa-sema/src/typecheck/`.
Its entry module defines shared analysis state and exposes the checking API.
Separate modules handle type syntax, type paths and aliases, procedure headers,
module orchestration, declaration checks, and body analysis.

The compile-time interpreter lives in `ysa-sema/src/comptime/vm/`.
Its modules separate calls, lexical control flow and cleanup, loop execution,
constant evaluation, expression evaluation, builtins, value operations, type
evaluation, and generated
declarations. Constants use the same expression evaluator as procedure bodies,
in their declaring scope. Cyclic constant references produce located diagnostics.
Tag values retain resolved declaration identity through semantic and compile-time
evaluation. Error-union wrapping uses that identity rather than the tag's name.
Error unions retain their complete types for reassignment and nested payloads.
Expression and statement evaluation carry explicit return, `give`, and compiler
failure outcomes. Only language exits unwind cleanup. Calls from type expressions
and value expressions use one evaluator. Generated definitions are cached with
their field types; assertion rollback restores this cache along with registrations.
The registration collector uses the shared syntax visitor and tracks lexical
bindings. It collects concrete type calls in all procedure signatures and bodies.
Calls that depend on procedure-local values wait for specialization or execution.
A shared loop executor handles conditions, integer ranges, and slice captures.
Loop exits carry their labels through the same cleanup path as returns and `give`.
Iterations commit changes to enclosing bindings and discard iteration-local names.
Local generated-type identities include the complete factory namespace and nested
iteration path. Factories with the same procedure and local binding names retain
separate field types. Later iterations retain their own field types.
The environment module associates source constants and procedures with declaration
headers and resolves lexical callees. The type-export module publishes local
structs and module aliases. Type and value calls share path and provenance helpers.
The shared generated-name formatter qualifies every factory by origin module,
including its kind. Local calls and imported calls use the same name. Generic
signatures retain this name through specialization. Import aliases do not affect
identity. Published declarations have caller-owned paths; their nominal
identities retain the factory's origin.
Generic substitution changes argument identifiers only. It preserves quoted
module paths and string arguments.
Source operators lower through one shared operator map. Constant folding, the
compile-time interpreter, and the MIR interpreter share integer arithmetic,
comparison, and conversion rules. Compile-time integer values retain semantic
types through aggregate fields and tag payloads. Generated integer expressions
preserve the type and full unsigned range through ordinary checked syntax.
Struct expressions capture local values in member syntax during evaluation,
before the factory's lexical scope is unwound. Registration uses that captured
syntax without repeating substitution.
Imported parser diagnostics remain part of header and body query results.
The VM shares its iteration budget across nested loops and calls. A call-depth
limit prevents recursive procedures from exhausting the host stack.
Each immutable compile-time procedure definition lazily retains its lowered body.
Calls share that body within one module environment and create separate argument frames.
The cache does not retain evaluation results, assertions, or registration effects.
New environments and directly supplied procedure syntax have separate caches.

MIR lowering lives in `ysa-mir/src/lower/`.
Input collection, constant operands, aggregate layouts, and GC inference have separate modules.
GC inference uses the shared semantic visitor to inspect procedure bodies.
Lowering tests live in `lower/tests/`, grouped by control flow, calls, values, and errors.

## IDE Queries

The LSP uses the same declared, elaborated, typed, and program-graph results as
the build pipeline. It does not run a separate semantic implementation.

The shared query layer provides diagnostics, completion, hover, definitions,
references, rename, semantic tokens, inlay hints, signature help, and code
actions.

## Assertion reports

MIR stores assertion operands and unresolved source metadata separately.
The database resolves the condition, capture labels, and expression locations
from the original procedure source. Each capture pairs its label with a location.
Generated procedures retain their definition source.
The interpreter and native backend reject missing report metadata.

Each MIR procedure retains its original `SourceFile`, including procedures without assertions.
Procedures from the same file share one source snapshot through `Arc`.
The interpreter uses these snapshots for every assertion stack frame.
Source edits invalidate MIR queries. Existing MIR retains its source version.
Missing frame metadata or invalid offsets produce located runtime errors.

The syntax tree retains shared original source text, including unsaved editor content.
The compile-time IR retains condition and capture spans. The evaluator reserves
capture entries before evaluation, then records values only for executed expressions.
Reports resolve exact expression text and call-site locations from the retained
module sources. Invalid spans produce compiler diagnostics.

Semantic comparisons retain source operand order. MIR stores variable reads
before later operands can change their values. Greater-than comparisons normalize
after operand evaluation, so assertion captures retain that order.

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
volatile reads, synchronization, threads, and assertion failures.
Callable target analysis follows named procedures, closures, and protocol tables
through by-value assignments, struct fields, fixed arrays, arguments, and returns. It merges
assignments across reachable branches and loops before computing effects.
Resolved indirect calls contribute ordinary call edges and source witnesses.
Known native callback arguments also add call edges. Callback lifetime contracts
do not prove a separate call stack, so callback edges can contribute recursion.
Native calls, unresolved procedure pointers and protocol tables, and inline assembly
retain explicit unknown effects. Global assembly has a separate unknown flag.
A trusted `.non_recursive` contract does not change these unknown effects.
Each procedure also records the boundaries that leave recursion unproven, with a
cause for each. A trusted contract omits its boundary from that list.
The analysis does not infer effects from procedure or allocator names.
Runtime assertion diagnostics use these summaries to reject effects within a
condition or any resolved callee. Unknown call targets also fail this check.
The compile-time VM has no external I/O or shared mutable YSA values. It
rejects generated declarations in assertion conditions and rolls back their
registration state before reporting the error. Cached type generation has the
same assertion effect as a new declaration.

Allocator operations use ordinary calls and the same target analysis.
Fixed arrays share one element target set, including nested arrays and splats.
Reads and writes merge all element targets, even for constant indices.
The analysis does not allocate one entry per array element.
Native effects still need external contracts. Dereferenced, slice-backed, or aliased
callable storage remains unknown. Exported and externally exposed callable
inputs also remain unknown. The analysis does not track reference aliases or
exclude assignments based on their order within a reachable procedure. GC construction contributes
allocation and collection effects. Bounds on stack storage still need proof.
Local array updates do not count as writes through references. The analysis
excludes unreachable control-flow blocks.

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

Project discovery resolves input paths to absolute paths before it searches ancestor directories for `build.ysa`.
Build scripts enter the shared program-graph analysis at their `build` procedure, including reachable compile-time helpers.
The same procedure-body analyzer checks application code and build code. Missing struct fields are errors.
After type checking, the compile-time interpreter executes the script. The graph decoder checks configuration constraints such as positive source limits and unique target names.
Defaults come from ordinary `std.build` constructors, not from omitted fields in the decoder.

The syntax crate validates lexical names across each original AST before test selection or semantic analysis.
Shadowing diagnostics retain both declaration spans and the original line and column. This language rule has no build option.
Primitive type names cannot be rebound. Name validation and semantic type lookup use the same primitive-name table in `ysa-syntax`.
The shared syntax visitor belongs to `ysa-syntax`, so parser validation and later compiler stages use one traversal contract.

`std.build.Graph.checks.forbid_recursion` selects the first semantic build restriction.
The database stores `BuildChecks` as an incremental input for each output root.
Changing this input invalidates policy diagnostics without recomputing unchanged runtime effects.
A declared `.non_recursive` contract travels from the syntax tree through the semantic
`ExternProc` value and inline-assembly statement into the MIR call target and assembly
statement. The effect analysis records a boundary's unresolved call stack separately from
its unresolved effects, so one contract settles recursion without resolving other effects.
Both MIR diagnostics and full editor diagnostics include the policy result.
Source-check queries operate on original syntax, independently of semantic analysis.
The parser preserves procedure body spans; a separate raw parse query retains tests before entry selection.
Line checks count source columns. Body checks index physical line starts and use brace spans.
Nesting checks count control-flow bodies and reset at procedure and test boundaries.
The fixed-width check visits written type names and unqualified type-value expressions. It does not inspect inferred types or qualified field names.
The parser retains control-flow keyword spans for these diagnostics, including definitions before generic specialization.
Shared syntax traversal includes match guards and type arguments that contain expressions or procedure definitions.
Declaration collectors leave those type arguments to instantiation. Source checks and import collectors traverse them immediately.
Target import selection retains later matching arms when an earlier arm has a guard.
Source traversal applies each package's own checks and skips the compiler's standard library.
The driver includes source violations even when type errors prevent MIR construction.

The recursion check reports calls within synchronous recursion groups and rejects unresolved runtime boundaries.
It resolves operation spans through the program graph, including specialized and generated procedures.
Package source identities retain a separate physical path for policy diagnostics and assertion reports.
Global assembly diagnostics use the original semantic spans.

`ysa-db::project` evaluates build scripts and resolves project graphs for the driver and editor.
The shared source loader preserves open buffers and selects active target imports.
Project resolution rejects prohibited Git declarations before checkout and propagates the restriction through path dependencies.
After graph evaluation, source checks also cover each build script and its local imports.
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

`cargo run --locked -p xtask -- ci` is the gate for every change. It runs
Rust and YSA formatting checks, clippy with warnings denied, the workspace
tests, the discovered end-to-end corpus (native and interpreter), the standard
library's declaration tests in `std/tests`, the native runtime tests for the
host target, front-end and MIR fuzzing with a fixed budget, a replay of the
fuzz corpus, and a lint and build of the libc-free GC runtime. Benchmarks and repeated threaded-GC stress
(`xtask gc-stress`) run separately. No sanitizer job exists yet.
The [platform support matrix](../README.md#platform-support) lists how each
native target is validated.

See [Compiler Benchmarks](compiler-benchmarks.md) for performance commands and measurements.
See [LLVM Backend](llvm-backend.md) for native lowering. See
[Getting Started](getting-started.md) for project commands.
