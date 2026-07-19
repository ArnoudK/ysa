# YSA Compiler Architecture

This document defines the intended compiler architecture for YSA.

It is the source of truth for:

- compiler stages,
- canonical compiler data,
- compile-time evaluation,
- LSP integration,
- REPL integration,
- incremental query boundaries.

The source-of-truth document for how file modules and `struct` containers work is [modules-and-containers.md](./modules-and-containers.md).
The source-of-truth document for declaration elaboration and compile-time registration is [elaboration-and-comptime.md](./elaboration-and-comptime.md).
The source-of-truth document for `type`, type functions, and generated types is [type-functions-and-generated-types.md](./type-functions-and-generated-types.md).
The source-of-truth document for memory, sequence types, allocation, and GC integration is [memory-and-sequence-types.md](./memory-and-sequence-types.md).
The source-of-truth document for the comptime VM is [comptime-vm.md](./comptime-vm.md).
The source-of-truth document for MIR direction is [mir.md](./mir.md).
The source-of-truth document for native target support and LLVM backend direction is [llvm-backend.md](./llvm-backend.md).

The central rule is simple:

YSA has one compiler core.

`ysa build`, `ysa run`, `ysa repl`, and `ysa lsp` must all use the same semantic engine, the same compile-time evaluator, and the same incremental database.

## Current Active Pipeline

The current repository already uses this active path:

`ysa-cli -> ysa-driver -> ysa-db -> ysa-syntax -> ysa-sema -> ysa-mir`

What `ysa-db` currently provides:

- source input storage,
- `SourceId`-keyed source management,
- parse query,
- header semantic query,
- explicit full semantic query,
- MIR query,
- header diagnostics query,
- explicit full diagnostics query.

It also supports cached stage reuse and invalidation on source updates.

It is not yet a full dependency-tracking query engine, but it is now the correct architectural boundary for future LSP and REPL work.

## Goals

YSA should support all of the following from the beginning:

- name-first source syntax,
- explicit mutability,
- compiler-reserved `@` builtins,
- compile-time evaluation that can resolve types and values,
- LSP features that see compile-time-resolved types and values,
- REPL execution on top of the same compiler core,
- later a full runtime interpreter or VM,
- later native code generation.

The architecture must therefore avoid a split between:

- a "real" compiler,
- a simplified LSP analyzer,
- a separate REPL evaluator.

That split would make compile-time behavior inconsistent and painful to maintain.

## Core Principle

Compile-time evaluation is part of semantic analysis.

That means:

1. The semantic pipeline resolves names and types.
2. When semantic analysis requires compile-time execution, it runs the compile-time VM.
3. The results become canonical compiler objects.
4. LSP queries those same canonical objects.
5. REPL uses those same canonical objects and execution infrastructure.

This is closer to Zig than to a macro-first Lisp model.

YSA should not start from "AST rewriting macros". It should start from a typed semantic model with an embedded compile-time evaluator.

## Execution Domains

YSA has three execution domains:

### Parse-time

Responsible for:

- lexing,
- parsing,
- syntax recovery,
- source mapping.

This domain does not execute user code.

### Comptime

Responsible for:

- constant evaluation,
- type computation,
- builtin-driven semantic construction,
- declaration instantiation,
- compile-time diagnostics.

This domain runs inside the compiler and has access to compiler-reserved operations.

### Runtime

Responsible for:

- normal execution of compiled programs,
- REPL runtime evaluation,
- future native backend lowering.

Runtime code must not have unrestricted access to compiler-only operations.

For GC-enabled runtime code, this also implies:

- the semantic layer must classify GC-managed references before LLVM lowering,
- MIR must retain which operations may allocate or safepoint,
- LLVM statepoint passes can only be enabled on code using GC-managed allocation.

More generally, allocation policy should be a comptime-known compiler input.

## Performance regression gates

`cargo run -p xtask -- benchmark` measures a representative application compile,
compiler allocation count and allocated bytes, Linux peak resident memory, LSP
open/change latency, and isolated clean and incremental workspace checks. Native
x86_64 and AArch64 CI enforce the ceilings stored in
`xtask/benchmark-budgets.toml`. Use `--quick` to omit the two isolated Cargo
checks and `--no-check` to report measurements without enforcing ceilings.

Native CI also runs the workspace under Rust address, leak, and undefined
behavior sanitizers on both supported architectures. These jobs use the pinned
`nightly-2026-07-01` toolchain so sanitizer behavior cannot drift independently
of a source change.
That allows the semantic layer and MIR to distinguish:

- `.c_alloc` and `.arena_alloc` paths, which produce raw references
- `gc.allocator()` paths, which produce GC-managed references and require safepoint-aware lowering

The intended semantic representation is:

- builtin comptime type `Allocator`
- raw allocator policy members `.c_alloc`, `.arena_alloc`, and `.stack`
- `@createAlloc(policy)` creates allocator handles from raw policy members before MIR lowering
- precise allocator information stored on semantic `^T`, `[]T`, and `[*]T` types
- erased surface forms such as `^T`, `[]T`, and `[*]T` that can accept precise allocator-specific references by coercion

That split is important for container design.
It allows the compiler to keep precise allocator information for GC and runtime lowering while still allowing user-written structs to erase allocator policy in individual fields when that is the correct abstraction.

## Compiler Stages

The intended stage pipeline is:

1. Source and syntax
2. Declaration collection
3. Signature resolution
4. Elaboration and compile-time registration
5. Final body typechecking
6. Final semantic graph
7. MIR lowering
8. Runtime execution or native code generation

These stages are described below.

### 1. Source and Syntax

Inputs:

- source text,
- file identity,
- module membership,
- compilation options.

Responsibilities:

- lexing,
- parsing,
- syntax recovery,
- building CST/AST,
- producing syntax diagnostics.

Outputs:

- parsed module trees,
- syntax node IDs,
- syntax diagnostics,
- source locations.

Requirements:

- must be resilient enough for incomplete LSP edits,
- must be reusable for REPL cells,
- must preserve enough identity for incremental updates.

### 2. Declaration Collection

Inputs:

- parsed modules.

Responsibilities:

- collect top-level declarations,
- register names in modules and scopes,
- assign stable declaration IDs,
- create placeholders for items before full body analysis.

Outputs:

- `ModuleId`,
- future `ContainerId`,
- `DeclId`,
- top-level symbol tables,
- declaration skeletons.

Examples of collected declarations:

- structs,
- procedures,
- constants,
- future enums, unions, protocols, aliases, and modules.

This stage exists so later stages can resolve names and signatures without requiring every body to be fully analyzed first.
It should also build the initial container graph for:

- file-level module containers,
- type containers such as `struct`.

### 3. Signature Resolution

Inputs:

- declaration skeletons,
- scope information,
- type names.

Responsibilities:

- resolve declared parameter types,
- resolve declared return types,
- resolve struct field types,
- build canonical signature information.

Outputs:

- `TypeId` for declared types,
- procedure signatures,
- struct layouts at the semantic level,
- signature diagnostics.

This stage must run before elaboration so that later calls, field lookups, completions, and hover can use declaration signatures immediately.

### 4. Elaboration And Compile-Time Registration

Inputs:

- declaration tables,
- scope graph,
- resolved signatures.

Responsibilities:

- execute comptime code that affects the declaration graph,
- accept registration requests from the comptime VM,
- register generated structs, procedures, and container members,
- canonicalize generated identities,
- attach provenance,
- freeze the declaration graph before final body typechecking.

Outputs:

- elaborated declarations,
- elaborated container membership,
- elaboration diagnostics.

This stage should not mutate arbitrary compiler state. It should go through explicit registration APIs so the resulting declaration graph is stable and queryable.

### 5. Final Body Typechecking

Inputs:

- parsed bodies,
- elaborated declarations,
- elaborated container graph,
- resolved signatures.

Responsibilities:

- name resolution inside bodies,
- expression typing,
- mutability checking,
- field lookup on values,
- member lookup on containers,
- final compile-time-known value resolution,
- building typed semantic expressions and statements.

Outputs:

- typed semantic bodies,
- expression facts,
- body diagnostics.

This stage must run against a frozen elaborated declaration graph, not a graph that is still changing during analysis.

### 6. Final Semantic Graph

Inputs:

- elaborated declarations,
- typed bodies,
- final diagnostics.

Responsibilities:

- finalize canonical semantic objects,
- expose resolved type and value facts,
- expose generated declarations,
- store provenance and dependency information,
- provide the primary query surface for IDE tooling.

Outputs:

- final semantic graph,
- semantic diagnostics,
- queryable types, declarations, expressions, and values.

This is the stage the LSP should read.

### 7. MIR Lowering

Inputs:

- final semantic graph.

Responsibilities:

- lower executable runtime bodies into a typed mid-level IR,
- preserve mutability and type information needed for execution and codegen,
- build a stable representation for the VM and backend.

Outputs:

- MIR functions,
- control-flow graphs,
- runtime-lowerable bodies.

Compile-time execution should not be modeled as "just MIR later". It must already have been resolved semantically before runtime MIR lowering.

### 8. Runtime Execution or Native Code Generation

Inputs:

- MIR,
- runtime configuration,
- target configuration.

Responsibilities:

- execute YSA via interpreter or VM,
- or lower MIR to native backend later.

Outputs:

- runtime results,
- executable artifacts,
- runtime diagnostics.

The bootstrap path should prefer a runtime VM first. That will help both `ysa run` and `ysa repl`.

## Canonical Compiler Objects

The compiler should center around canonical IDs and canonical semantic objects.

These should be stable early and treated as architectural primitives.

### Required IDs

- `SourceId`
- `ModuleId`
- `DeclId`
- `ScopeId`
- `TypeId`
- `ProcId`
- `ExprId`
- `BodyId`
- `BuiltinId`

Not every one of these must be implemented immediately, but the architecture should assume them.

### Required Semantic Objects

- `Decl`
- `Signature`
- `TypeInfo`
- `ExprFacts`
- `Value`
- `Member`
- `Instantiation`
- `Diagnostic`

### `Value`

The compile-time and interpreter layers should share a common value model where possible.

Initial `Value` space:

- `Int`
- `Bool`
- `Type(TypeId)`
- `Function(ProcId)`
- `Struct(...)`
- `Builtin(BuiltinId)`
- `Module(ModuleId)`
- `Void`
- `Unknown`

This should be a compiler value model, not a syntax model.

### `ExprFacts`

Every resolved expression should eventually be able to expose:

- resolved type,
- optional compile-time-known value,
- whether it requires comptime,
- resolved declaration or member reference where applicable,
- provenance for diagnostics and tooling.

Suggested shape:

```text
ExprFacts {
    type_id: TypeId,
    const_value: Option<Value>,
    is_comptime: bool,
    resolved_to: Option<ResolvedEntity>,
}
```

This is the sort of data LSP hover and completion should consume.

## Query Model

YSA should use an incremental query-oriented compiler core.

The specific framework can be decided later, but the architectural shape should be:

- inputs are source files, cells, and options,
- derived queries compute syntax, declarations, semantic facts, comptime values, and MIR,
- dependencies are tracked automatically so LSP and REPL can reuse work.

### Core Query Families

Syntax:

- `source_text(source_id)`
- `parse(source_id)`
- `syntax_diagnostics(source_id)`

Declarations and scopes:

- `module_of(source_id)`
- `module_decls(module_id)`
- `decl_name(decl_id)`
- `scope_of(decl_id)`
- `scope_at(source_id, position)`

Signatures and types:

- `decl_signature(decl_id)`
- `type_of_expr(expr_id)`
- `type_info(type_id)`
- `members_of(type_id)`

Semantic bodies:

- `decl_body_sema(decl_id)`
- `expr_facts(expr_id)`
- `body_diagnostics(body_id)`

The default semantic module query should not analyze procedure bodies. It should
resolve declarations, signatures, constants, containers, and type layouts.
Procedure body analysis is a separate demand-driven query used by MIR lowering,
body diagnostics, hover inside a body, and other queries that actually need that
body.

MIR lowering starts from the runtime entry point and walks resolved direct YSA
calls. It should analyze and lower reachable procedure bodies only. Uncalled
runtime procedures remain as signatures until a query needs their body.

Comptime:

- `comptime_value(expr_id)`
- `comptime_type(expr_id)`
- `instantiated_decl(instantiation_key)`
- `generated_members(type_id)`

Lowering and execution:

- `mir_of(proc_id)`
- `runtime_entry(module_id)`

IDE:

- `diagnostics(source_id)`
- `hover_info(source_id, position)`
- `completion_items(source_id, position)`
- `goto_definition(source_id, position)`

`diagnostics(source_id)` is the lightweight header diagnostic view. It should be
cheap enough for normal editor refreshes and must not force every procedure body
in a file to typecheck. Build, run, and explicit full-analysis actions should ask
for body diagnostics through the full semantic or MIR path.

### Required Property

LSP queries must depend on comptime queries through the same graph as build queries.

For example:

- `hover_info` may depend on `expr_facts`
- `expr_facts` may depend on `comptime_value`
- `comptime_value` may depend on a semantic body and declaration signature

That dependency chain is required if the LSP is expected to show compile-time-resolved information accurately.

## Comptime VM

The compile-time VM is an internal compiler component, not a separate language.

Its job is to execute semantic YSA expressions in `Comptime` mode and return canonical compiler results.

### Responsibilities

- evaluate compile-time expressions,
- call compiler-reserved builtins,
- construct canonical `Value`s,
- ask the semantic layer for declaration, type, and member information,
- request reification of compiler-generated results.

### Non-Responsibilities

The comptime VM should not:

- mutate raw syntax trees,
- directly rewrite AST by hand,
- bypass semantic identity and create anonymous compiler objects with no IDs,
- use a separate ad hoc type model from the compiler.

### Execution Modes

The interpreter infrastructure should support at least:

- `ExecMode::Comptime`
- `ExecMode::Runtime`

Shared pieces:

- call frames,
- values,
- some instruction or evaluation model.

Different pieces:

- allowed builtins,
- visibility of compiler-only objects,
- side-effect policy,
- diagnostics behavior.

### Builtins

All `@...` names are compiler-reserved.

That means the compiler is free to add builtins later without colliding with user code.

Builtin categories:

- type builtins: `@Self`, `@TypeOf`
- layout builtins: `@sizeOf`, `@alignOf`
- diagnostics: `@compileError("message")`, which stops comptime evaluation with
  a source-located compiler error
- reflection: `@field`, `@fieldCount`
- construction: future type or declaration builders

The important rule is that these operate on canonical semantic objects, not on raw text fragments.

## Reification

Reification is the explicit step where compile-time results become semantic compiler objects.

This must be a first-class concept.

Examples:

- a comptime-produced type becomes a canonical `TypeId`,
- a specialization becomes a canonical `ProcId`,
- a generated declaration gets a `DeclId`,
- generated members become canonical members of a type.

Runtime-reachable generic procs are specialized at compile time. A call such as
`copy(BufferReader, BufferWriter, ...)` resolves the type arguments during sema,
records them on the canonical path, and lowers only the concrete specialized
proc body. The backend should never see an unspecialized runtime generic proc.

Why this matters:

- LSP needs stable identity,
- diagnostics need provenance,
- incremental recomputation needs keys,
- REPL needs durable results across cells.

Suggested provenance fields:

- `generated_by_expr: ExprId`
- `generated_in_decl: DeclId`
- `instantiation_key`

## Generic Specialization Pipeline

Runtime-reachable generic procedures must be specialized before final body
typechecking of the caller is considered complete. Specialization is not a MIR
concern and not a backend concern.

The pipeline is:

1. **Declared** collects source declarations and explicit signatures only.
   Generic source procedures keep their comptime parameters in the source head,
   but they are not runtime-lowerable bodies yet.
2. **Elaboration** evaluates compile-time type expressions and type-returning
   calls that affect declaration identity. It also records specialization
   requests for every runtime call whose callee has comptime parameters.
3. **Specialization Reification** turns each request into a canonical generated
   procedure declaration:
   - the canonical path is the source procedure path plus a deterministic
     instantiation key,
   - comptime parameters are removed from the runtime ABI,
   - all parameter, return, local, and nested type references are substituted
     with concrete semantic types,
   - generated type calls in the specialized signature are reified into the
     same elaborated declaration graph before the body is typechecked.
4. **Typed** typechecks bodies against the frozen elaborated graph. A call to a
   generic procedure resolves directly to the specialized generated procedure.
   The expression type is the substituted concrete return type.
5. **MIR** lowers only concrete runtime procedures. It never discovers new
   specializations and never lowers an unspecialized runtime generic body.

This gives a single source of truth for:

- generic return types such as `FutureValue(T)`,
- imported generic procedures,
- generated types used by specialized signatures,
- diagnostics provenance for generic source bodies,
- LSP hover, completion, and go-to-definition for specialized calls.

Ad hoc alternatives are invalid:

- MIR must not instantiate generic procedures while walking the call graph.
- Typechecking must not pretend `FutureValue(T)` is assignable to
  `FutureValue(u8)`.
- Standard-library APIs must not avoid generic return types just because an
  imported specialization is missing from the semantic graph.

## LSP Integration

The LSP must be built on top of the final semantic graph, not on raw syntax and not on a simplified type checker.

### LSP Requirements

The LSP should be able to answer:

- what is the type here,
- what is the compile-time-known value here,
- what members exist on this type,
- which declaration does this name refer to,
- what generated declarations or members exist here,
- what diagnostics apply to this file.

### Tolerant Semantic Mode

The LSP needs semantic analysis that can continue through incomplete or invalid code.

That implies a tolerant mode:

- unresolved names may become placeholder entities,
- invalid expressions may produce `Unknown`,
- comptime may be skipped or degraded when prerequisites are invalid,
- diagnostics are recorded without collapsing the whole analysis.

This is still the same semantic engine, not a second one.

The difference is policy, not architecture.

### LSP Rule

There must never be a separate "LSP-only resolver" that disagrees with the build pipeline on comptime-resolved results.

## REPL Integration

The REPL should be incremental compilation plus runtime evaluation, not a separate mini-language.

### Model

Each REPL cell is treated as a synthetic source unit or synthetic module fragment.

The incremental database stores:

- cell source,
- cell declarations,
- cell semantic bodies,
- comptime results,
- runtime results.

Later cells can depend on earlier declarations and values through the same semantic graph.

### REPL Rule

The REPL should reuse:

- syntax stage,
- declaration collection,
- semantic analysis,
- comptime VM,
- runtime VM.

That is what keeps REPL behavior aligned with file-based compilation and LSP.

## Runtime VM

YSA should plan for a small runtime VM early.

Why:

- `ysa run` can work before native codegen,
- `ysa repl` becomes practical sooner,
- interpreter infrastructure can share pieces with comptime execution,
- debugging the language is easier before introducing a native backend.

The runtime VM should execute MIR or a similarly lowered runtime IR.

The comptime VM may share machinery with it, but compile-time semantic reification must remain a compiler responsibility.

## Recommended Crate Responsibilities

The current crate layout is a scaffold. The intended long-term responsibilities should look closer to this:

- `ysa-syntax`
  - lexer, parser, syntax trees, recovery
- `ysa-sema`
  - scopes, declarations, signatures, semantic bodies, canonical IDs, diagnostics
- `ysa-comptime`
  - compile-time evaluator over semantic objects
- `ysa-mir`
  - runtime-lowerable IR
- `ysa-vm`
  - runtime interpreter or VM
- `ysa-driver`
  - orchestration for CLI, REPL, LSP
- `ysa-ide`
  - LSP-facing query adapters
- `ysa-backend-llvm`
  - later native backend only

Semantic analysis lives in `ysa-sema`.

## Immediate Architectural Priorities

The next refactors should follow this order:

1. Introduce a real semantic crate that owns canonical IDs and semantic facts.
2. Define the incremental query surface around declared, elaborated, and typed semantic states.
3. Add an explicit elaboration stage that can register generated declarations and containers before final typechecking.
4. Introduce a minimal compile-time evaluator for simple expressions and builtins.
5. Introduce a minimal runtime VM for MIR execution.
6. Build REPL and LSP on top of those shared queries.

## Non-Goals For The First Implementation

The first implementation does not need:

- broad generated declaration APIs beyond a narrow registration surface,
- arbitrary AST rewriting by user code,
- native codegen,
- advanced optimizer passes,
- complete macro-style metaprogramming.

It does need:

- one semantic engine,
- compile-time-aware expression facts,
- stable canonical identity,
- a query model that LSP and REPL can share.

## Summary

YSA should be built as a single incremental compiler core where compile-time evaluation is a first-class part of semantic analysis.

That core should produce canonical semantic objects that:

- `ysa build` uses,
- `ysa run` lowers and executes,
- `ysa repl` extends incrementally,
- `ysa lsp` queries directly.

If this rule is kept intact, compile-time features, LSP correctness, and REPL usability will reinforce each other instead of fighting each other.
