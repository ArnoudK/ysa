# YSA Comptime VM

This document defines the intended long-term compile-time execution model for YSA.

It is the source of truth for:

- compile-time execution semantics,
- VM values and effects,
- how new types are created at compile time,
- how comptime execution integrates with elaboration and Salsa,
- how build, LSP, and REPL should share one compile-time engine.

## Core Rule

YSA compile-time execution should run in a real comptime VM.

That VM must not mutate compiler semantic state directly.

Instead:

1. semantic analysis decides a comptime call must run,
2. the comptime VM executes that call,
3. the VM returns a value plus structured effects,
4. elaboration reifies those effects into canonical compiler objects,
5. final typechecking runs against the frozen elaborated graph.

This is the key rule that keeps generated types and declarations deterministic, queryable, and visible to tooling.

## Why A VM

The compiler should not keep growing syntax-driven special cases for:

- type functions,
- generated types,
- generated declarations,
- constant folding,
- future reflection or metaprogramming.

A VM gives YSA:

- one execution model for comptime code,
- one place to extend supported semantics,
- explicit call frames and environments,
- deterministic instantiation,
- one path shared by `build`, `run`, `lsp`, and `repl`.

## Execution Domains

YSA has two execution modes over similar semantic concepts:

- `ExecMode::Comptime`
- `ExecMode::Runtime`

Shared concepts:

- values,
- call frames,
- locals,
- arithmetic,
- control flow.

Comptime-only capabilities:

- type values,
- compiler-reserved intrinsics,
- declaration/container registration effects,
- compile-time diagnostics.

Runtime must never be able to use compiler-only effects.

## VM Inputs

The comptime VM should execute a compiler-owned semantic execution form, not raw syntax and not LLVM IR.

The input to a comptime execution should be:

- the target proc head,
- the proc body in a VM-friendly semantic form,
- canonicalized comptime arguments,
- elaboration context,
- the current instantiation key.

The current repository now lowers the supported comptime subset into a dedicated internal comptime IR before execution, but the architectural direction is to keep expanding that compiler-owned execution form until it covers general comptime semantics.

## VM Values

The VM needs first-class compile-time values.

The current implemented subset already includes:

- integer values,
- boolean values,
- string values,
- type values,
- anonymous struct type literals.

The intended long-term VM value space is:

- `Int`
- `Bool`
- `String`
- `Type`
- `Struct`
- `Slice`
- `Module`
- `Container`
- `Proc`
- future compiler-owned opaque values when necessary

## VM Effects

The VM must not directly insert compiler objects into semantic tables.

Instead it emits effects.

The current elaboration-facing effect surface is:

- `RegisterStruct`
- `RegisterProc`
- `RegisterContainerMember`

Those effects are reified by elaboration into:

- canonical `DeclId`
- canonical `ContainerId`
- canonical paths
- provenance
- generated declaration graph membership

## Creating New Types

The comptime VM must support creation of new types.

The primary user-facing path is:

- evaluate a comptime proc returning `type`,
- compute a type-producing value such as `struct { ... }`,
- return that value from the VM,
- reify it during elaboration into a generated struct/container pair.

Example:

```ysa
ArrayList :: comptime proc(T: type) type {
    return struct {
        items: []T,
        len: usize,
    }
}
```

For a call like `ArrayList(i32)`, the VM should:

1. bind `T = i32`,
2. evaluate the anonymous struct type,
3. return a type-producing value,
4. emit or enable the required struct registration effect,
5. let elaboration assign canonical identity and provenance.

This is how comptime-created types become real compiler types without the VM mutating semantic tables itself.

## Frames And Calls

The VM should execute comptime procs using explicit frames.

A frame must contain at least:

- proc identity,
- argument displays or canonicalized args,
- local bindings,
- current call span,
- current instantiation/provenance context.

Nested comptime calls must push new frames and return values plus effects through the same mechanism.

## Deterministic Identity

Every comptime execution must be keyed deterministically.

That key should be derived from:

- the callee canonical path,
- canonicalized comptime argument values,
- relevant module/container context when needed.

That key is the basis for:

- Salsa caching,
- deduplication,
- generated type identity,
- generated declaration identity,
- stable IDE behavior.

## Integration With Elaboration

The elaboration stage owns reification.

It is responsible for:

- invoking the VM when comptime execution is required,
- validating and deduplicating effects,
- converting VM effects into generated declarations/containers,
- freezing the elaborated graph before final typing.

The VM computes.
Elaboration reifies.
Sema owns canonical identity.

## Integration With LSP And REPL

LSP and REPL must observe the same elaborated graph produced by comptime execution.

That means:

- hover can resolve generated types,
- go-to-definition can point to generated declarations and their provenance,
- completion can see generated members,
- REPL cells can depend on comptime-generated items from earlier cells.

This only works if comptime execution is part of the shared query-driven semantic engine.

## Current Repository Status

The repository now uses one comptime path only for generated-type elaboration:

- comptime proc calls are lowered into an internal comptime IR and executed through an explicit VM structure in sema,
- that interpreter returns values plus structured registration effects,
- elaboration consumes those effects,
- there is no separate compiler-reserved builtin registration path anymore.

The currently implemented VM subset is intentionally narrow:

- immutable local bindings,
- returns,
- nested comptime calls,
- anonymous struct type literals,
- basic literal/name evaluation.

That is a bootstrap subset, not the final feature boundary.

## Recommended Next Steps

1. Move the current VM subset onto a dedicated semantic execution IR instead of syntax-shaped bodies.
2. Expand VM operations to cover more comptime expressions and control flow.
3. Add first-class proc/container/module handles to VM values.
4. Make generated proc and container-member creation flow through the same VM effect path as generated structs.
5. Expose generated-value/type provenance more directly through IDE queries.
