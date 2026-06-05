# YSA Elaboration And Compile-Time Registration

This document defines how YSA should elaborate source declarations before final typechecking.

The source-of-truth document for `type`, type-returning procedures, and generated container types is [type-functions-and-generated-types.md](./type-functions-and-generated-types.md).

It is the source of truth for:

- declared vs elaborated vs typed semantic states,
- compile-time registration of new declarations and containers,
- deterministic identities for generated items,
- provenance for generated items,
- the point where LSP and REPL should observe generated types and members.

The main rule is:

Compile-time code may request new declarations and containers during elaboration, but it must do so through compiler-controlled registration, not by mutating arbitrary compiler state.

## Stage Split

YSA should split semantic compilation into three major semantic states:

1. Declared
2. Elaborated
3. Typed

These should become explicit query boundaries in `ysa-db`.

## Declared

The declared state contains only what is explicitly present in source before compile-time registration runs.

Declared state is responsible for:

- parsing source items,
- collecting source declarations,
- assigning initial `DeclId` and `ContainerId`,
- building the initial container graph,
- building early scopes,
- resolving explicit signatures that do not depend on generated items.

Declared state includes:

- file module containers,
- source `struct` declarations,
- source `proc` heads,
- explicit field declarations,
- explicit nested members.

Declared state does not include:

- comptime-generated structs,
- comptime-generated procedures,
- comptime-generated nested containers,
- generated members inserted into containers.

## Elaborated

The elaborated state is the declared state plus everything registered by compile-time execution.

Elaboration is responsible for:

- executing comptime code that affects the declaration graph,
- accepting registration requests from the comptime VM,
- canonicalizing generated identities,
- deduplicating repeated instantiations,
- attaching provenance,
- freezing the declaration graph before final body typechecking.

The elaborated state is the first state where the compiler should consider the declaration graph complete for the current compilation.

This is the state that should power:

- container member lookup,
- most hover and go-to-definition results,
- completion of generated members,
- type name lookup that depends on generated items.

## Typed

The typed state is the elaborated state plus final body typechecking and final expression facts.

Typed state is responsible for:

- final name resolution against the elaborated declaration graph,
- expression typing,
- mutability checking,
- final compile-time-known value resolution,
- MIR lowering readiness.

Typed state is the semantic result used by:

- `ysa run`,
- `ysa build`,
- MIR lowering,
- detailed hover type information,
- later optimization and code generation.

## Recommended Query Shape

`ysa-db` should move toward these query boundaries:

- `declared_module(source_id) -> DeclaredModule`
- `elaborated_module(source_id) -> ElaboratedModule`
- `typed_module(source_id) -> TypedModule`

And then finer queries underneath them:

- `decl_heads(source_id)`
- `container_members(container_id)`
- `instantiation_result(instantiation_key)`
- `proc_body_typed(decl_id)`
- `expr_facts(proc_id)`

The important rule is:

Final typechecking must depend on elaborated declarations, not on a declaration graph that is still being mutated.

## Registration Model

Compile-time code must not insert raw syntax or edit compiler tables directly.

Instead, comptime code should emit structured registration requests to an elaboration interface.

The first VM effect surface should be intentionally small:

- `RegisterStruct`
- `RegisterProc`
- `RegisterContainerMember`

Later it can grow to:

- `RegisterEnum`
- `RegisterAlias`
- `RegisterModuleMember`
- `RegisterSpecialization`

The comptime VM is allowed to emit registration effects.
The elaboration engine decides how that request becomes canonical compiler data.

## Generated Identity

Every generated declaration or container should have:

- a canonical path,
- a deterministic instantiation key when needed,
- a generated `DeclId` or `ContainerId`,
- provenance describing where it came from.

The canonical identity model from [modules-and-containers.md](./modules-and-containers.md) still applies:

- module key,
- nested segments,
- optional instantiation suffix.

Generated items should not derive identity from temporary alias names or incidental formatting.

## Instantiation Keys

Compile-time-generated items must be keyed deterministically.

An instantiation key should be derived from:

- the originating declaration or container,
- the compile-time call site or registration site,
- the canonicalized compile-time arguments,
- the target module or container context when relevant.

It should not be derived from:

- raw pretty-printed argument text,
- import aliases,
- the entrypoint file that started the build.

## Provenance

Every generated item should carry explicit provenance.

Recommended minimum shape:

- `GeneratedBy::ComptimeCall`
- `origin_decl_id`
- `origin_container_id`
- `origin_module_key`
- `origin_span`
- `instantiation_key`

This provenance is important for:

- diagnostics,
- hover,
- go-to-definition,
- debugging generated declarations,
- future code generation metadata.

## Freeze Point

The declaration graph must have an explicit freeze point.

That freeze happens after elaboration and before final typechecking.

After that point:

- container membership is fixed for the current query result,
- generated declarations are part of normal lookup,
- body typechecking runs against a stable graph,
- MIR lowering no longer needs to care whether a declaration was source-written or generated.

This is the key architectural boundary that avoids typechecking while the symbol table is still changing.

## Container Integration

Generated items should participate in the same container model as source items.

That means generated declarations may become:

- module members,
- struct container members,
- future nested container members.

They should appear through the same member lookup queries as source members.

There should not be one path for source declarations and another path for generated declarations.

## LSP And REPL

LSP and REPL should observe generated declarations from the elaborated state.

That means:

- completions can include generated members,
- hover can resolve generated types,
- go-to-definition can resolve generated declarations,
- REPL cells can register declarations and have later cells use them.

This is why elaboration must be part of the shared semantic engine rather than a later backend-only step.

## Initial Implementation Scope

The first implementation should stay narrow.

The initial elaboration API should allow:

- registering a generated `struct`,
- registering a generated `proc` head,
- registering a generated member under an existing container.

The first implementation should not allow:

- arbitrary mutation of existing declarations,
- replacing existing source declarations,
- direct AST construction by user code,
- post-typecheck declaration insertion.

That narrow scope is enough to prove the architecture without making the compiler impossible to reason about.

## Runtime Generic Specialization

Runtime generic procedures are elaboration products, not MIR products.

When the semantic analyzer sees a runtime call to a procedure with comptime
parameters, it must produce a `RegisterSpecialization` request keyed by:

- the source procedure canonical path,
- concrete comptime argument semantic values,
- the target module/container context needed for generated declarations.

Elaboration then creates a generated procedure declaration for that
specialization. The generated declaration has:

- a canonical path with a deterministic instantiation key,
- runtime-only parameters,
- substituted parameter and return types,
- substituted body syntax or typed body input,
- provenance pointing back to the source generic procedure and call site.

Generated types referenced by the substituted signature must be reified before
the specialized body is typechecked. This matters for signatures such as
`^mut FutureValue(u8)`: the caller must see the concrete generated type, not
the unspecialized `FutureValue(T)` placeholder.

After elaboration freezes, final typechecking resolves calls directly to these
generated procedure declarations. MIR receives only concrete runtime procedure
bodies and does not create specializations.

The next intended layer on top of that API is type-function reification:

- `type` as a builtin meta-type,
- type-returning procedures,
- anonymous `struct { ... }` type expressions,
- elaboration-time reification of generated struct containers.
