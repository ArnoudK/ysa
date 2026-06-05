# Designing a Modular Rust Compiler with REPL, LSP, and LLVM Statepoints Safepoints for GC

## Executive summary

Building a modular compiler in Rust with a REPL, an LSP server, and an LLVM-based code generator that supports a precise GC via `gc.statepoint` (“safepoint/v2” style using the `"gc-live"` operand bundle + `gc.relocate` + stack maps) is **feasible**, but it is **not a “normal” compiler project**: the most difficult and schedule-dominating component is the **runtime+GC integration with LLVM statepoints and stack maps**, which LLVM itself still describes as **experimental** and explicitly **not forward/backward compatibility stable across LLVM versions**.

Two architectural decisions strongly influence feasibility and risk:

1. Treat the compiler core as a reusable library (driver + incremental query DB) used by CLI, REPL, and LSP, rather than “three separate compilers”. This matches how incremental tooling engines like Salsa are intended to work (incremental recomputation via a database of queries).
2. Isolate all LLVM interaction behind a narrow crate boundary, because both the statepoint/stack map formats and important APIs are “contract-like” and/or version-sensitive.

### Minimum LLVM version recommendation (LLVM 21 vs 22)

Both LLVM 21 and LLVM 22 are capable of supporting “statepoint/v2-style” emission **in principle**, because the required mechanisms are (a) `gc.statepoint` / `gc.relocate` semantics in the LangRef, (b) `"gc-live"` operand bundles, and (c) operand-bundle construction APIs in the LLVM C API.

However, if you want a practical Rust implementation experience, **LLVM 21 (21.1.x) is the recommended minimum**:

- **Inkwell supports LLVM 8–21** via feature flags (example shows `llvm21-1`), but does **not** claim LLVM 22 support in its published docs.
- LLVM 22 is well supported by `llvm-sys` (e.g., `llvm-sys 221.0.0` targets LLVM 22.1.x by the crate’s documented compatibility scheme), but you should expect to use `llvm-sys` directly rather than inkwell.
- LLVM 22.1.0 introduces notable C API guidance/deprecation around the global context (encouraging explicit contexts), which is good practice and aligns with multi-threaded compilation strategies, but it is still a change you must account for in bindings and code.

So: **Minimum = LLVM 21.1.x** (best ecosystem fit if you want inkwell), while **LLVM 22.1.x is recommended for “llvm-sys-first” projects** that are willing to manage more raw C API surface and version pinning.

## Feasibility, constraints, key risks, and alternatives

### Feasibility constraints you cannot ignore

The LLVM statepoints documentation states that statepoint-generation support requires backend work and that **only AArch64 and x86_64 are supported** for statepoint generation “today”. This is a major portability constraint if you intend to support other targets (e.g., RISC-V) early.

LLVM’s stack map format is also explicitly described as **a contract between an LLVM revision and the runtime**, “currently experimental and may change in the short term”, and it recommends that runtimes parse the section immediately and re-encode into their own format.

These two statements shape a realistic MVP scope: **x86_64 + AArch64 only**, and **tight version pinning** (e.g., LLVM 21.1.x or LLVM 22.1.x).

### Primary risks

**Risk: LLVM statepoints are “experimental” (compatibility).** LLVM explicitly states no forward/backward compatibility guarantees across versions for statepoints.  
Mitigation: isolate LLVM behind a single crate boundary; write approval tests that validate emitted IR contains required invariants (e.g., every GC pointer appears in `"gc-live"` at statepoints; no use of unrelocated pointers after `gc.relocate`).

**Risk: Stack maps are version-coupled.** Stack map format is a runtime contract and may change; LLVM explicitly suggests parsing and re-encoding.  
Mitigation: treat stack map parsing as a compatibility layer; store parsed data in your own stable format and keep per-LLVM-version parsers if needed.

**Risk: multi-threaded runtime GC complexity.** Concurrency (concurrent/generational collectors) generally requires barriers (read/write) and careful thread coordination; LLVM describes barrier intrinsics (`llvm.gcread` / `llvm.gcwrite`) but also notes that specific GC strategies can choose how to lower them (and **statepoint-example does not support them**).

### Alternatives worth considering early

**Alternative A: Start with non-moving or shadow-stack GC (lower initial risk).** LLVM’s GC docs include the shadow-stack strategy and explain it trades performance for portability because it does not require stack maps compiled as constant data by target backends.
This is a viable “bootstrap GC” if statepoints/stack maps prove too destabilizing early.

**Alternative B: Use statepoints but implement a non-relocating collector first.** The statepoints doc includes “simplifications for non-relocating GCs” and shows how statepoints can be used even when relocation isn’t required (you still need roots recorded at safepoints).

**Alternative C: Use LLVM passes rather than manually emitting `gc.statepoint`.** LLVM provides the utility passes PlaceSafepoints and RewriteStatepointsForGC explicitly to help frontends avoid manual liveness/base-pointer reasoning.

## Modular architecture and crate layout

### High-level compiler product shape

You want **one compiler core** implemented as a reusable library and shared by:

- **CLI** (batch compile / run / emit artifacts),
- **REPL** (incremental snippet compilation and evaluation),
- **LSP server** (persistent workspace analysis and IDE features).

This mirrors how incremental analysis engines are typically structured: a database of derived computations, re-used across frontends as inputs change.

### Recommended crate layout table (requested)

| Crate                   | Purpose                                       | Key public APIs (suggested)                      | Notes                                                                         |
| ----------------------- | --------------------------------------------- | ------------------------------------------------ | ----------------------------------------------------------------------------- |
| `compiler_diag`         | Spans, diagnostics, source map utilities      | `Span`, `Diagnostic`, `SourceMap`, `Severity`    | Shared by all crates; must be stable                                          |
| `compiler_syntax`       | Lexer + parser to CST / parse tree            | `parse(text) -> ParseResult`                     | Error recovery required for IDE usage (LSP)                                   |
| `compiler_ast`          | AST nodes + desugaring from CST               | `lower(cst) -> Ast`                              | Keep minimal; no name resolution yet                                          |
| `compiler_hir`          | Name resolution + symbol tables + HIR         | `build_hir(ast) -> Hir`                          | Rust’s HIR/MIR layering is a proven reference model                           |
| `compiler_typeck`       | Type inference/checking → typed HIR           | `typecheck(hir) -> TypedHir`                     | Language semantics unspecified; design must choose GC-ref types               |
| `compiler_mir`          | Typed mid-level IR (CFG; SSA-ish)             | `lower_to_mir(typed_hir) -> Mir`                 | Rust MIR docs are a strong reference for “mid-level IR” design                |
| `compiler_midend`       | MIR passes: DCE, inlining, constprop, etc.    | `optimize(mir) -> mir`                           | Keep GC invariants intact near safepoints                                     |
| `compiler_backend_llvm` | MIR→LLVM IR, pass pipeline, emit object/JIT   | `emit_object(mir, target)`; `emit_jit(mir)`      | Isolate _all_ LLVM C API / version pinning here                               |
| `compiler_runtime`      | Allocator + GC + safepoints + thread registry | `gc_alloc`, `gc_poll`, `gc_init`, `gc_safepoint` | Runtime must parse stack maps; LLVM doesn’t “do runtime for you”              |
| `compiler_driver`       | Orchestrates pipeline + Salsa DB              | `compile(crate_root) -> Artifacts`               | Salsa is a purpose-built incremental query engine                             |
| `compiler_lsp` (bin)    | LSP server                                    | `main()`                                         | LSP 3.17 is JSON-RPC protocol; tower-lsp provides LanguageServer + LspService |
| `compiler_repl` (bin)   | REPL                                          | `main()`                                         | Can use interpreter-first or JIT; both integrate with Salsa DB                |
| `compiler_cli` (bin)    | CLI tool                                      | `main()`                                         | Batch compilation front-end                                                   |

Key design intent: _all_ frontends call into `compiler_driver`, which owns the incremental DB; they should not independently reimplement parsing or typing.

### Module dependency diagram (mermaid; requested)

```mermaid
flowchart LR
  subgraph Frontends
    CLI[compiler_cli] --> Driver[compiler_driver]
    REPL[compiler_repl] --> Driver
    LSP[compiler_lsp] --> Driver
  end

  Driver --> Diag[compiler_diag]
  Driver --> Syntax[compiler_syntax]
  Driver --> AST[compiler_ast]
  Driver --> HIR[compiler_hir]
  Driver --> Typeck[compiler_typeck]
  Driver --> MIR[compiler_mir]
  Driver --> Midend[compiler_midend]
  Driver --> LLVM[compiler_backend_llvm]
  LLVM --> Runtime[compiler_runtime]
```

This layout intentionally isolates LLVM in a single crate, because LLVM’s statepoints and stack map formats are explicitly version-sensitive/experimental contracts.

## Front-end and middle-end design

### Front-end pipeline: lexer → CST → AST → HIR → typed HIR

A front-end design that is proven in large compilers is a staged representation pipeline. The Rust compiler documentation describes HIR as a compiler-friendly representation of AST after parsing and name resolution, and MIR as a simplified mid-level IR constructed from HIR and used for analyses/optimization/codegen.

A pragmatic Rust-compiler-inspired pipeline for your language:

- **Lexer**: produces tokens + trivia + spans into a `SourceMap`.
- **Parser**: produces CST (concrete syntax tree) with **error recovery** (critical for LSP, where code is often incomplete). LSP expects stable behavior under partial edits.
- **AST**: lowered from CST; syntactic sugar eliminated.
- **HIR**: name-resolved, module-scoped representation (definitions have stable IDs).
- **Typed HIR**: types assigned/inferred and checked.
- **MIR**: typed CFG representation suitable for optimization and lowering to LLVM IR.

This is not mandated, but it aligns with how Rust’s compiler organizes “HIR then MIR” and is a strong, well-understood architecture for incremental tooling.

### Type system and GC-pointer tracking (critical for statepoints)

Because `"gc-live"` operand bundles **must contain every GC pointer that may need updating**, your compiler must precisely know which SSA values are GC references at each statepoint.

A common approach (mirroring statepoint docs/examples) is to define a distinct “GC reference type” in your compiler and lower it to an LLVM pointer in a dedicated address space (the statepoints doc examples use `ptr addrspace(1)`), keeping raw pointers separate.

Unspecified (must be decided): whether your language permits raw pointer arithmetic on GC references, interior pointers, pinning, or unsafe FFI. These choices significantly impact how hard it is to satisfy base/derived pointer invariants under relocation.

### MIR and SSA strategy

LLVM IR is explicitly an SSA-based representation.
To reduce impedance mismatch and simplify GC correctness, design MIR as:

- **CFG-based** (basic blocks + terminators),
- **typed** (including a “GCRef” type),
- **SSA-like** (block parameters / phi nodes),
- explicit about operations that can safepoint (calls, allocations, explicit polls).

This makes it far easier to enforce the core statepoint invariant: after a safepoint, _use the relocated pointers_ (`gc.relocate` result), not the original SSA value. LangRef explains that `gc.relocate` returns the “potentially relocated value,” and that indices refer into the `"gc-live"` operand bundle.

### Mid-end optimization boundaries

A robust strategy is to run “normal” MIR optimizations before lowering to LLVM, then rely on LLVM for most target-specific optimization. However, LLVM’s statepoints doc explicitly recommends running RewriteStatepointsForGC **late**, after most optimization, to improve code quality.

That implies your pipeline should be:

1. MIR optimizations (inlining, DCE, CFG simplify, etc.),
2. lower to LLVM IR,
3. LLVM IR optimizations (standard pipelines),
4. PlaceSafepoints,
5. RewriteStatepointsForGC,
6. final LLVM codegen.

RewriteStatepointsForGC also states it must run after SSA construction (it mentions “after SSA construction (i.e. mem2ref)” and is written for reasoning about SSA).

## LLVM backend and statepoint/v2 integration for LLVM 21 and 22

### What “statepoint/v2” practically means

In modern LLVM documentation, the `"gc-live"` operand bundle form is the recommended way to list live GC references at a statepoint; the LangRef defines `"gc-live"` operand bundles as only valid on `gc.statepoint` and requires them to contain every GC pointer that might need updating.

A canonical pattern (from the statepoints doc) is:

- call `@llvm.experimental.gc.statepoint...` with operand bundle `["gc-live"(…)]`,
- produce `token`,
- for each relocated pointer, call `@llvm.experimental.gc.relocate...` with indices into `"gc-live"`,
- replace subsequent uses with relocated values.

### Two implementation approaches (recommended vs advanced)

#### Pass-driven approach (recommended baseline)

Use LLVM’s built-in utilities:

- **PlaceSafepoints** inserts safepoint polls (method entry and loop backedges) by inlining `gc.safepoint_poll`; it aims for timely polling but explicitly does not guarantee worst-case timeliness under extreme conditions (e.g., heavy paging).
- **RewriteStatepointsForGC** transforms calls/invokes into `gc.statepoint` + relocation sequences; it exists specifically so frontends do not need to manually reason about liveness/base pointers/relocation.
- Use the built-in **statepoint-example** GC strategy as a starting point; LLVM’s GC docs explicitly recommend it if you want to build a custom strategy around `gc.statepoint` and mention compatibility with these passes.

This approach is the most realistic way to ship an MVP.

#### Manual emission approach (advanced, higher risk)

Manually emit `gc.statepoint` calls and attach `"gc-live"` operand bundles, then emit `gc.relocate` and `gc.result` projections as needed (LangRef documents these semantics).

This offers control (e.g., exact statepoint IDs) but increases correctness risk, and you still must satisfy stack map parsing and runtime integration.

### Enforcing “statepoint(1)” IDs

RewriteStatepointsForGC uses a default statepoint ID (`0xABCDEF00`) but documents that it can be overridden per call site using the `"statepoint-id"` attribute, whose value is a positive integer formatted as a string.

So the most direct interpretation of “statepoint(1)” is: set `"statepoint-id" = "1"` on safepointing calls (either those you generate or those you mark before running RewriteStatepointsForGC).

### Stack maps: emission points and runtime access

LLVM’s StackMaps documentation explains:

- Stack maps are emitted into a dedicated section (“Stack Map Section”).
- The **stack map format** includes a header with “Stack Map Version (current version is 3)” and records per function/constant/record.
- The section name differs by object format: Mach-O uses `__llvm_stackmaps`; ELF uses `.llvm_stackmaps`.
- For JIT, the doc describes using `LLVMCreateSimpleMCJITMemoryManager()` and a data-section allocation callback to capture the in-memory address of the stack map section and parse it.
- The design is explicitly “contract-like” and “experimental,” recommending immediate parsing and re-encoding by the runtime.

### Do LLVM 21 and 22 provide the needed C APIs for operand bundles and “v2” statepoint emission?

Yes, for the operand-bundle portion: LLVM’s C API includes:

- `LLVMCreateOperandBundle` / `LLVMDisposeOperandBundle`
- `LLVMBuildCallWithOperandBundles` and `LLVMBuildInvokeWithOperandBundles`
- operand bundle inspection APIs (`LLVMGetNumOperandBundles`, `LLVMGetOperandBundleAtIndex`, etc.).

These APIs were added in LLVM 18 (documented in the LLVM 18.0.0git release notes), and they remain present in the current LLVM C API header documentation, strongly implying availability in LLVM 21 and LLVM 22.

For the intrinsic side, LLVM’s C API provides `LLVMLookupIntrinsicID` and `LLVMGetIntrinsicDeclaration` to look up and declare intrinsics (including overloaded intrinsics), which is sufficient to build calls to `llvm.experimental.gc.statepoint.*` and `llvm.experimental.stackmap`.

### Binding support: inkwell vs llvm-sys for LLVM 21 and 22

- **Inkwell**: documented support for LLVM 8–21. It also exposes calls that use operand-bundle building APIs (its source imports `LLVMBuildCallWithOperandBundles` for LLVM versions ≥18). This makes LLVM 21.1.x a natural minimum if you prefer inkwell ergonomics.
- **llvm-sys**: provides raw bindings to LLVM’s C API and explicitly documents environment-variable configuration, strict versioning options, and a compatibility model that maps `221.x` to LLVM 22.1.x. It also notes cross-compilation “will theoretically work, but hasn’t been tested,” which matters for CI planning.

Given the scope (statepoints, stack maps, JIT hooks), expect to use `llvm-sys` for at least some low-level operations even if you use inkwell elsewhere.

### Rust pseudocode: building a gc.statepoint call with `"gc-live"` (llvm-sys)

This pseudocode focuses on the **mechanics** you must implement: look up intrinsic, create operand bundle, build call with operand bundles. It omits the hard part (constructing the correct overloaded statepoint function type and arguments), which is a main reason many use RewriteStatepointsForGC instead.

```rust
// Pseudocode: llvm-sys style (unsafe) building blocks for "gc-live".
// Focus: the C API calls exist and how they connect.

unsafe fn emit_statepoint_with_gclive(
    module: LLVMModuleRef,
    builder: LLVMBuilderRef,
    statepoint_fn_ty: LLVMTypeRef,      // must match the overloaded intrinsic decl
    statepoint_fn: LLVMValueRef,        // intrinsic decl from LLVMGetIntrinsicDeclaration
    args: &mut [LLVMValueRef],          // statepoint args
    live_gc_ptrs: &mut [LLVMValueRef],  // values to list in "gc-live"
) -> LLVMValueRef {
    // Create operand bundle "gc-live"
    let tag = b"gc-live\0";
    let bundle = LLVMCreateOperandBundle(
        tag.as_ptr() as *const i8,
        (tag.len() - 1) as usize,
        live_gc_ptrs.as_mut_ptr(),
        live_gc_ptrs.len() as u32,
    );

    // Build call with operand bundle
    let mut bundles = [bundle];
    let call = LLVMBuildCallWithOperandBundles(
        builder,
        statepoint_fn_ty,
        statepoint_fn,
        args.as_mut_ptr(),
        args.len() as u32,
        bundles.as_mut_ptr(),
        bundles.len() as u32,
        b"sp\0".as_ptr() as *const i8,
    );

    LLVMDisposeOperandBundle(bundle);
    call
}
```

This pattern is supported by the C APIs `LLVMCreateOperandBundle`, `LLVMBuildCallWithOperandBundles`, and `LLVMDisposeOperandBundle`.

### Rust pseudocode: generating `llvm.experimental.stackmap` for explicit metadata

If you choose to explicitly emit stack map intrinsics (e.g., for deopt points or runtime patchpoints), StackMaps doc specifies the stackmap intrinsic signature and semantics.

```rust
// Pseudocode: emit llvm.experimental.stackmap(id, shadow_bytes, live_values...)
// Note: The first two operands must be immediate constants per StackMaps doc.

unsafe fn emit_stackmap(
    module: LLVMModuleRef,
    builder: LLVMBuilderRef,
    id: u64,
    shadow_bytes: u32,
    live_values: &mut [LLVMValueRef],
) {
    let name = b"llvm.experimental.stackmap\0";
    let intrinsic_id = LLVMLookupIntrinsicID(name.as_ptr() as *const i8, name.len() - 1);

    // The intrinsic declaration is overloaded by argument types in general:
    // provide ParamTypes/ParamCount if needed.
    let stackmap_fn = LLVMGetIntrinsicDeclaration(module, intrinsic_id, std::ptr::null_mut(), 0);

    let i64_ty = LLVMInt64TypeInContext(LLVMGetModuleContext(module));
    let i32_ty = LLVMInt32TypeInContext(LLVMGetModuleContext(module));

    let mut args: Vec<LLVMValueRef> = Vec::with_capacity(2 + live_values.len());
    args.push(LLVMConstInt(i64_ty, id, 0));
    args.push(LLVMConstInt(i32_ty, shadow_bytes as u64, 0));
    args.extend_from_slice(live_values);

    // stackmap returns void; use LLVMBuildCall2 with correct function type.
    let fn_ty = LLVMGetElementType(LLVMTypeOf(stackmap_fn));
    LLVMBuildCall2(builder, fn_ty, stackmap_fn, args.as_mut_ptr(), args.len() as u32, b"\0".as_ptr() as *const i8);
}
```

The existence, syntax, and semantics of `llvm.experimental.stackmap` (including the meaning of `id` and `shadow_bytes`) are specified in the StackMaps documentation.

### Multi-threaded compilation and LLVM contexts

LLVM’s C API docs state: “A single context is not thread safe. However, different contexts can execute on different threads simultaneously.”

Practical implication: if you want a multi-threaded compiler pipeline (parallel codegen), allocate **one LLVMContext per codegen worker** (or use ORC’s ThreadSafeContext on the C++ side, if embedding ORC via C++ is ever in scope).

LLVM 22.1.0 also documents deprecating “global context” APIs in the C API, nudging you toward explicit contexts, which aligns with the above thread safety guideline.

## Safepoint-driven GC design and multi-threading implications

### GC strategy comparison table (requested)

The table below compares collector families in the specific context of LLVM statepoints + stack map roots.

| Collector family                          |     Moving? |                 Concurrency | Barriers needed?                                             | Statepoints/stackmaps fit                | Implementation difficulty |
| ----------------------------------------- | ----------: | --------------------------: | ------------------------------------------------------------ | ---------------------------------------- | ------------------------- |
| STW mark-sweep                            |          No |                         STW | None                                                         | Medium (roots still needed)              | Low–Med                   |
| STW mark-compact                          |         Yes |                         STW | None                                                         | High (relocation is the core use-case)   | Med–High                  |
| Generational (STW young, occasional full) | Usually yes |                  Mostly STW | Write barrier (card marking)                                 | Medium–High                              | High                      |
| Concurrent mark-sweep (CMS-like)          | No/optional | Concurrent marking/sweeping | Often needs barriers or snapshot-at-the-beginning techniques | Medium                                   | High                      |
| Concurrent compacting                     |         Yes |                  Concurrent | Typically read + write barriers; complex invariants          | Conceptually fits but very runtime-heavy | Very High                 |

LLVM’s GC docs explicitly discuss read/write barriers as concepts, provide `llvm.gcread` / `llvm.gcwrite` intrinsics, and note that many algorithms (including generational and concurrent collectors) require write barriers.

### A realistic staged GC plan

#### Stage one: stop-the-world precise collector using statepoints

For an MVP that truly uses statepoints:

1. Use **PlaceSafepoints** to insert polls, plus RewriteStatepointsForGC to create statepoint sequences.
2. Ensure `gc.safepoint_poll` exists; PlaceSafepoints inlines its body into poll sites (entry/backedges).
3. At safepoints, stop all mutator threads, parse stack maps, enumerate root locations, and perform marking/compaction.

This is aligned with LLVM’s documented “statepoint-example” GC strategy, which is explicitly compatible with these passes and references stack map usage.

#### Stage two: add generational behavior (requires barriers)

If you need a generational collector, plan for compiler-level write barriers. LLVM provides `llvm.gcwrite` with the semantics of a non-volatile store, and says many important algorithms require write barriers (including generational and concurrent).

However, LLVM also states that the **statepoint-example GC strategy does not support read or write barriers** and lowers those intrinsics to normal loads/stores. That means you cannot simply “turn on generational” and expect LLVM to generate barriers for you—you must implement them through your runtime+IR design (custom GC strategy or explicit lowering).

#### Stage three: concurrent or mostly-concurrent GC (high risk)

LLVM’s GC docs describe concurrency concepts and note that LLVM does not directly address runtime registration of stack map entries or allocation/collection APIs. This implies the hardest parts remain in your runtime.
If you pursue concurrent compaction, you must design barriers, safe handshakes, and potentially per-thread remembered sets; this is feasible but a substantial increase in complexity.

### Safepoint insertion and polling strategy

LLVM documents that PlaceSafepoints currently inserts polls at **method entry and loop backedges** and explains it optimizes to avoid unnecessary polls but does not guarantee worst-case timeliness under paging.

A practical runtime contract:

- Every mutator thread registers itself with the allocator runtime's GC subsystem.
- Poll slow path checks a global “GC requested” flag.
- On GC request, the thread reaches a safepoint, publishes/parks at a rendezvous, and waits.

The correctness-critical link is that statepoints/stackmaps identify live roots at specific instruction locations, and the stack map format is what you parse to find those locations.

### Portability, calling conventions, and stack map section handling

StackMaps doc specifies section names for Mach-O vs ELF (`__llvm_stackmaps` vs `.llvm_stackmaps`), and gives a C API approach to capture the section for JIT via the MCJIT memory manager callback.

If you support both AOT and JIT:

- AOT path: parse stack map section from emitted object files (ELF/Mach-O parsing is platform-specific; unspecified here).
- JIT path: capture section in memory (MCJIT callback or analogous ORC mechanism; StackMaps doc describes MCJIT explicitly).

## Developer productivity: REPL, LSP, build/CI/tooling, roadmap, and operational concerns

### REPL design and incremental compilation strategy

Salsa is explicitly “a crate for incremental recomputation” and is used to reuse previous results across edits by maintaining a database of queries and derived values.  
Rust’s compiler dev guide also discusses Salsa as an incremental recomputation library and its correctness objectives (sound reuse of prior computations).

A REPL can be implemented as:

- **Interpreter-first**: lower to MIR and interpret expressions immediately; compile functions later for performance (good early milestone).
- **JIT-first**: compile each cell/module into machine code and execute; requires careful stack map capture and runtime integration, as StackMaps doc details.

Given statepoints/stackmaps complexity, “interpreter-first” is often the safer bootstrapping route for a working REPL while the LLVM GC pipeline is stabilized.

### LSP architecture and reuse of compiler components

The Language Server Protocol is a JSON-RPC protocol between the development tool and server; the official LSP spec “3.17.x” is documented by Microsoft.
`tower-lsp` provides Rust building blocks: a `LanguageServer` trait, `LspService`, and a `Server` that processes stdio/TCP.

A robust LSP plan (compiler-as-a-service):

- Maintain the workspace state (files, module graph) as inputs in the Salsa DB.
- Parse + HIR + type checking results become derived queries.
- LSP requests (hover, completion, diagnostics) query the DB:
  - Hover: type-of symbol at position.
  - Completion: in-scope symbols + type-directed candidates.
  - Diagnostics: parse + type errors.

This is structurally aligned with Salsa’s database-of-queries model.

### Build, testing, and CI implications (LLVM 21/22)

`llvm-sys` documents that it looks for `llvm-config` on PATH by default and supports `LLVM_SYS_<version>_PREFIX` to point to an installed LLVM; it also describes a strict-versioning option, a compatibility model, and explicitly notes cross-compilation is “theoretically” possible but not tested.

A pragmatic CI strategy:

- Pin LLVM toolchain version (21.1.x or 22.1.x).
- Provide CI images with `llvm-config` available (because `llvm-sys` relies on it).
- Add “golden IR” tests:
  - LLVM IR _before_ RewriteStatepointsForGC,
  - LLVM IR _after_ RewriteStatepointsForGC,
  - plus a stack map parser test on emitted objects/JIT sections (StackMaps record format is documented).
- Include target matrix at minimum x86_64 and AArch64, because statepoint generation is documented as supported only there.

### Security, portability, and performance considerations

**Security**: If the REPL supports JIT execution, it executes arbitrary machine code; threat model and sandboxing approach are unspecified. However, StackMaps/patchpoints are designed for runtimes that may patch code at runtime, which implies your JIT/runtime boundary must be carefully controlled.

**Portability**: Statepoint generation is documented as supported only on AArch64 and x86_64. Stack map section naming differs between Mach-O and ELF, which affects tooling and runtime parsing logic.

**Performance**: PlaceSafepoints inserts polls (entry/backedge) and states it optimizes poll placement but does not ensure timely execution under worst-case system conditions. StackMaps doc explains that stack maps restrict some optimizations (e.g., movement of loads/stores across stack map points) to preserve correctness under runtime patching/invalidations.

### Roadmap with milestones, effort, and blockers (requested)

Effort levels are qualitative (Low/Med/High) and assume at least one experienced Rust+LLVM engineer; actual calendar time depends on team and language feature scope (unspecified).

| Milestone                     | Deliverable                                                         |    Effort | Key blockers                                                 |
| ----------------------------- | ------------------------------------------------------------------- | --------: | ------------------------------------------------------------ |
| Compiler scaffolding          | Cargo workspace + diag + CLI skeleton                               |       Low | None                                                         |
| Parser + CST/AST + recovery   | IDE-friendly parse errors, spans                                    |       Med | Error recovery quality for LSP                               |
| HIR + name resolution         | Definition IDs, module graph                                        |       Med | Language module system unspecified                           |
| Type checker                  | Typed HIR + diagnostics                                             |  Med–High | Type system + GC ref typing must be decided                  |
| MIR + basic optimizations     | Typed CFG IR; DCE/constprop                                         |       Med | Must preserve GC pointer identity across transforms          |
| LLVM backend (no GC)          | MIR→LLVM IR emit object; run                                        |       Med | Toolchain setup via `llvm-sys`/`llvm-config`                 |
| Safepoints via passes         | PlaceSafepoints + RewriteStatepointsForGC running end-to-end        |      High | Correct SSA form + pass pipeline ordering                    |
| Stack map ingestion           | Parse `.llvm_stackmaps` / `__llvm_stackmaps` into runtime format    |      High | Stack map format is experimental+revision contract           |
| STW GC runtime                | Thread registry + safepoint rendezvous + mark/sweep or mark/compact |      High | Correctness under relocation; root decoding                  |
| REPL MVP                      | Interpreter-first REPL + incremental cells                          |       Med | Stable incremental DB design                                 |
| LSP MVP                       | Diagnostics + hover + completion via tower-lsp                      |  Med–High | Performance + cancellation; DB incremental correctness       |
| Multi-threaded mutators       | Multiple runtime threads + GC coordination                          |      High | Platform-specific thread coordination; safepoint correctness |
| Generational or concurrent GC | Barriers + collector algorithm                                      | Very High | Need barriers; statepoint-example doesn’t support barriers   |

A key “project blocker” to watch: if you require targets beyond x86_64/AArch64 early, LLVM’s documented statepoint generation support becomes a hard limitation.
