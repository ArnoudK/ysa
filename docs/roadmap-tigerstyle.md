# Roadmap: Assertions and Build-Controlled Checks

This roadmap records the agreed direction for TigerStyle support in YSA.
It tracks implemented assertion support and the remaining compiler checks.
Implemented settings are `checks.forbid_recursion`, `no_external_dependencies`, `max_line_width`, `max_function_body_length`, `max_nesting`, and `require_fixed_width_integers`.
Other build policy fields remain proposals.
Shadowing is an unconditional language error across the original AST, including unused definitions and unselected tests.
The [language reference](reference.md) remains the current language contract.

## Implementation status

The first assertion milestone provides `@assert` in native code, the interpreter,
and compile-time evaluation. Native reports need no application allocator or libc.
Tests use the intrinsic directly. Test selection preserves original source spans.
The [reference](reference.md#assertions) defines capture limits and current behavior.

Runtime assertion conditions reject observable effects through the shared MIR
analysis. The compile-time interpreter has no external I/O or shared mutable
YSA values. It rejects and rolls back generated declarations created while
evaluating an assertion condition. Full native stack unwinding and compile-time
value types remain open.
Native checked-operation failures report a source location and reason for
bounds, arithmetic, and cast failures.
Native traces currently identify the assertion frame and caller return address,
with an explicit partial-trace message. All three execution modes include
each expression's source line and column, including skipped expressions.
Repeated labels remain separate in evaluation order.

Compile-time reports preserve exact condition and call argument text.
Their traces include the assertion location and each call site's path, line, and column, including imported calls.
Interpreter traces locate every frame in its original source, including imported and generated procedures.
Source snapshots preserve the locations from compilation, including unsaved editor content. Reference snapshots retain addresses.
Bounded deep copies of mutable string contents remain a separate design question.

Shared runtime effect analysis is available through `Database::runtime_effects`.
It records direct operations, transitive effects, source witnesses, and known
synchronous recursion groups. Callable targets now propagate through by-value
assignments, struct fields, fixed arrays, parameters, returns, closures, and protocol tables.
Known indirect targets become ordinary graph edges. Native calls, unresolved
indirect and protocol targets, and assembly keep unknown effects. Worker entries propagate effects on separate call stacks.
The [compiler architecture](compiler-architecture.md#runtime-effect-analysis)
describes the analysis and its limits.

The first build policy is available as `std.build.Graph.checks.forbid_recursion`.
The CLI and LSP share project evaluation, source loading, and recursion diagnostics.
Checks apply to runtime code, including imports, generated methods, and selected tests.
Unresolved procedure pointers and protocol tables, native calls, and assembly
prevent acceptance.
Build-script edits invalidate editor diagnostics. Native caches include the effective checks.
The [project guide](projects-and-packages.md#semantic-checks) defines current behavior and limits.

Build scripts use the shared compiler type checker before compile-time interpretation.
Struct literals require all fields. Ordinary `std.build` constructors provide complete initial values for configuration through field assignments.
Project discovery walks filesystem ancestors from an absolute input path, including when commands start in a project subdirectory.

Source checks cover original procedure and test bodies, physical line widths, control-flow nesting, written integer types, and the build script.
The fixed-width check rejects written `usize` and `isize` types. Inferred types remain allowed, including array lengths and indices.
Dependencies use their own source checks. Git restrictions propagate through local path packages and reject Git declarations before checkout.
Other build policies and deterministic application testing remain unimplemented.
The parser rejects names that hide enclosing declarations, earlier declarations, or primitive types. This rule has no build option.
Allocation enforcement still needs the lifecycle boundary and external effect contracts.

## Agreed scope

- Add `@assert` with automatic variable values, source locations, and stack
  traces where the execution target supports them.
- Let applications supply their own standard libraries and allocators.
  New collections are not a prerequisite for this work.
- Configure allocation restrictions in `build.ysa`.
- Configure recursion, loop-bound, and stack-budget checks in `build.ysa`.
- Enforce the selected checks in the compiler and LSP.
- Track deterministic application testing as TODO work.

The checks restrict accepted programs. They do not change arithmetic, memory
safety, or assertion behavior between build profiles.

## A. Assertions with captured values

The call forms are `@assert(condition)` and
`@assert(condition, "message")`. The condition must have type `bool`.
The optional message must be a compile-time string.

A false condition terminates execution through a defined assertion failure.
The failure report contains the condition text, message, source path, line,
column, enclosing procedure, and captured values. A compile-time failure
produces a compiler diagnostic with the same applicable information.

Assertions remain active in release builds. The compiler can remove an
assertion only when it proves that the assertion cannot fail.

### Value capture

The compiler records variables and value projections used by the condition.
For example, this call needs no explicit list of values:

```ysa
@assert(index < items.len, "index must fit in items")
```

A target report after full stack unwinding support is:

```text
src/parser.ysa:42:5: assertion failed in parse_record
  index < items.len
  message: index must fit in items
  index: u64 = 12 (at 42:13)
  items: []u8 = { length: 8 } (at 42:21)
  items.len: u64 = 8 (at 42:21)
  stack:
    parse_record at src/parser.ysa:42:5
    process_batch at src/main.ysa:18:9
    main at src/main.ysa:6:5
```

Capture must preserve the condition's meaning:

- Evaluate each operand once, in the normal evaluation order.
- Capture values when the condition reads them. Do not read them again after
  failure or depend on debugger reconstruction of optimized variables.
- Preserve short-circuit evaluation. Mark skipped operands as not evaluated.
  Never evaluate a skipped index, dereference, or call for the report.
- Preserve distinct evaluated occurrences when the same expression appears
  more than once. Labels must identify each occurrence without ambiguity.
- Record field, index, and dereference results only when the condition
  evaluates those operations. Keep the source expression as the value label.
- Reject condition effects that mutate observable state or perform I/O.
  Reuse compiler effect analysis to check called procedures.

Runtime conditions now use the shared MIR effect graph to reject observable
effects and unresolved calls, including effects reached through helper
procedures. Diagnostics point to the operation in the condition. Read-only
atomic loads remain permitted. The compile-time evaluator rejects generated
declarations in conditions and leaves its registration state unchanged when
that check fails.

Compiler-owned formatting prints scalar values and bounded aggregate
representations. Pointer values do not authorize extra dereferences. Slices
include their length, and aggregates include their type and active tag.
Formatting has explicit depth, element, and output limits. Truncation is
visible in the report. Inactive union storage is never read.

Capture and reporting must not call user formatters or allocate dynamic memory.
They must not extend a borrow or change the program's allocation policy.
Snapshot storage contributes to the procedure's stack budget. Passing
assertions do not format values or collect a stack trace.

### Stack traces and termination

The interpreter and compile-time evaluator retain YSA call locations.
Native execution requires retained unwind or frame information and source
metadata. Stack traces must work in optimized builds where the target permits
them. Document the effect of inlining, tail calls, stripped symbols, and FFI.

Trace depth is bounded. A partial trace identifies its stopping reason.
When a target cannot provide a trace, the report states that limitation.
The assertion location and captured values remain required.

Reporting must work with a custom standard library and without libc or GC.
Use a compiler-owned diagnostic path with narrow platform shims. Reporting
must not acquire application locks or execute application cleanup callbacks.
The runtime terminates even if the diagnostic output operation fails.

Standard-library tests now use the intrinsic directly. The C-abort assertion
helper has been removed. Any future testing wrapper must preserve the original
call site and capture metadata.

### Acceptance checks

- Passing assertions preserve values, evaluation order, and short-circuiting.
- Failed assertions report scalar values, projections, messages, and locations.
- Skipped operands, inactive payloads, and invalid pointer targets are not read.
- Bounded formatting marks truncation and does not call user code.
- Optimized builds retain required values even without ordinary debug symbols.
- Nested calls produce traces or an explicit target limitation.
- Compile-time failures report assertion details through located diagnostics.
- Hosted and kernel-direct execution need no application allocator for reports.
- Failed assertions terminate consistently and do not unwind through `defer`.

## B. Allocation checks from build.ysa

Add an optional build policy that forbids dynamic allocation after
initialization. The compiler must enforce the policy through the complete
reachable call graph, including custom libraries and allocators.

The policy requires an explicit initialization boundary. The build API must
identify initialization and restricted execution roots. The compiler must
reject an invalid or unprovable transition between those phases. A procedure
name such as `init` does not establish a phase boundary.

`std.mem.Allocator` re-exports an ordinary YSA struct from the built-in module,
with context and
procedure pointers. `Vec`, `Queue`, `Map`, `Set`, `Buffer`, byte-copy, process, environment,
synchronization, and threaded I/O APIs consume this one value type. Hosted C and Linux mmap implementations return it
from `allocator()`. `InitAllocator` wraps any such value and returns another
value that rejects allocation, reallocation, and release after sealing.
Copies of the wrapper share an `InitPhase`, but another allocator can bypass
the guard. The wrapper and phase must outlive consumers of its value.
Concurrent users must finish initialization before sealing.

The ordinary library value now owns the name `std.mem.Allocator` and exposes
fallible typed `alloc(T, count)` and `realloc(T, values, count)` operations.
STD, compiler tests, system examples, and native runtime fixtures use the shared
API or fixed arrays. The old allocator primitive and its dedicated MIR
instructions are removed. Allocator methods use normal type checking and calls.
Linux environment snapshots use an ordinary allocator and release replaced
storage. Fixed-size pathname buffers and DNS data use local arrays.
Typed allocation supports user-defined aggregates across module
boundaries. Generated syntax retains the resolved type identity and source span.
Layout queries do not resolve these types again by their short names.
The target removes all compiler special cases for allocator types and method names.
`@createGC()` now returns the built-in `Gc` struct. Its ordinary `allocator()`
method returns the shared `Allocator` value, with the owning collector handle as
context. GC-backed `free` defers reclamation to collection. Reallocation copies
into new storage and keeps old references valid. The
[standard-library design](std-design.md#compiler-boundary) records the contract.

Generated heap tracers visit typed reference fields through a supplied callback.
Native code registers live typed root slots in stack-owned frames. The collector
retains only addresses in its own allocations; it does not scan integers or byte
buffers. Shared allocation requests carry the element count and `Layout`,
including its generated trace entry point. Forwarding allocators preserve this
metadata. Pointer and slice types contain no allocator or GC ownership flags.
Explicit atomic pointer writes use the same publication barrier as ordinary
assignments. Pointer volatile accesses also use atomic loads and stores while
the collector is enabled.

Environment lookups, allocating reads, and threaded task construction report
allocation failure. Allocating reads release storage on read, growth, and shrink
errors. Threaded task construction releases partially allocated state before
returning an error.
The compiler policy still needs the whole-program proof below.

Before implementation, settle how the build graph expresses this lifecycle.
The representation must prevent later calls into unrestricted initialization
code. It must also define shutdown and worker-thread entry behavior.
A check on selected procedures alone must not claim a whole-program guarantee.

Within restricted execution, the policy forbids dynamic allocation,
reallocation, freeing backing storage, and GC collection. Fixed-size local
storage remains permitted. Variable-size stack storage needs a proven maximum.
Operations on existing buffers or pool slots remain permitted when they do not
request or release backing storage.

Checks follow operations and callees, not allocator names or imports. A custom
allocator that requests memory through FFI or assembly needs an explicit
external effect contract. Unknown effects prevent the guarantee. Trusted
external contracts remain visible in diagnostics and analysis reports.

Indirect calls and dynamic protocol calls require complete effect information
for every possible target. Dependency configuration cannot weaken a caller's
restriction. Compiler-generated code and assertion reporting also participate.

An allocation violation identifies the configured root, the call chain, and
the offending operation. Each step retains its source location. Reuse the
existing program graph and shared runtime effect summaries for this analysis.

The [manual-memory roadmap](roadmap-raw-and-nogc.md) covers GC runtime removal.
An absent GC runtime does not prove the absence of other dynamic allocation.

## C. Execution bounds from build.ysa

Provide independent build checks for recursion, loop bounds, and stack budgets.
An enabled check rejects a program when the required property remains unknown.

### Recursion

Implemented: detect known cycles after generic specialization and call-target resolution.
Dependency code and generated methods participate. Diagnostics identify each call within a recursive group.
A trusted external recursion contract settles a native call, an `@asm` statement, or a
`@globalAsm` directive that declares `.non_recursive`. Without the option each boundary
produces an error while the check is enabled, and the diagnostic names the missing option.
A contract resolves recursion only. The boundary's other effects stay unknown, so an
assertion condition still rejects the call. A procedure-pointer call and a protocol
call have no declaration site for a contract. Known target sets now participate
in recursion and effect analysis, including bound closure code and protocol slots.
Known native callback arguments also add edges; `.non_recursive`
does not suppress recursion through those YSA targets. Callback lifetime contracts
do not establish a separate call stack. External callback stack contracts remain planned.
Fixed arrays, including nested arrays and splats, merge all element targets.
Constant indices do not narrow the set. Element writes retain earlier targets.
Unknown inputs, reference aliases, slices, and unknown-length views remain errors.
Analysis across reference aliases and additional value representations remains planned.

### Loop bounds

Start with constant ranges, validated length limits, and explicit iteration
budgets. Require a preset maximum that the compiler can prove. A finite integer
type alone does not establish an application workload limit.

For data-dependent loops, support an explicit bound with defined failure
behavior. Exhaustion must produce an error or assertion failure. It must never
silently truncate the work. The bound applies across `continue` and nested
control flow, including compiler-generated loops.

Settle the source representation of explicit bounds before implementation.
`build.ysa` selects enforcement. Source code expresses its local bounds and
the intended response to exhaustion.

Intentional nonterminating event loops need an explicit declaration and a
separate check for bounded work per iteration. An exemption must not suppress
checks on nested loops or callees. A timeout alone does not prove a loop bound.

### Stack budgets

Account for call depth, local storage, temporary values, assertion snapshots,
and bounded dynamic stack storage. Use target-specific frame information.
Reject unknown callee requirements when a stack budget is required.

Keep iteration bounds, stack bounds, and timing guarantees distinct.
Bounded loops do not prove bounded waiting in I/O, locks, or external calls.

## D. Shared build and editor enforcement

`std.build.Graph.checks` accepts the six implemented fields below.
Unimplemented rows remain proposals and are rejected as build options:

| Setting | Type | Default | Effect when configured |
| --- | --- | --- | --- |
| `forbid_allocation_after_init` | `bool` | `false` | Requires the lifecycle boundary and allocation proof from B. |
| `forbid_recursion` (implemented) | `bool` | `false` | Rejects runtime call cycles and unresolved boundaries. |
| `require_loop_bounds` | `bool` | `false` | Requires proven loop bounds and explicit event-loop treatment. |
| `max_stack_bytes` | `?u64` | `None` | Requires a per-thread stack bound within the budget. |
| `no_external_dependencies` (implemented) | `bool` | `false` | Rejects direct and transitive Git packages; permits local path packages. |
| `max_line_width` (implemented) | `?u32` | `None` | Limits physical source columns, with four-column tab stops. |
| `max_function_body_length` (implemented) | `?u32` | `None` | Limits physical body lines, including braces, comments, and blank lines. |
| `max_nesting` (implemented) | `?u32` | `None` | Limits nested `match`, `for`, `while`, `defer`, and `catch` bodies. Zero forbids these bodies. |
| `require_fixed_width_integers` (implemented) | `bool` | `false` | Rejects written `usize` and `isize` types. Permits inferred types. |
| `warnings_as_errors` | `bool` | `false` | Makes compiler warnings fail the build. |

The initial API applies at the project boundary. Define lifecycle fields before publishing allocation options.
The project guide defines the implemented source checks.
Compiler-owned layout queries retain their target-specific meaning.
Optional assertion-density reporting can aid review. It does not establish
that the assertions check useful invariants.

Use one shared analysis through the compiler database. The CLI, LSP,
interpreter, tests, and native builds consume the same resolved configuration.
`ysa check`, `ysa build`, `ysa run`, and `ysa test` must enforce applicable rules.
Checking a file within a project must discover its governing `build.ysa`.

Include configuration in incremental query and artifact-cache dependencies.
The LSP must update diagnostics after a build-script change. An invalid build
script must produce an error rather than silently disable enforcement.
Target and profile selection must not silently disable project checks.

Semantic restrictions follow reachable code across package boundaries.
Source checks apply to the declaring package and original definitions used for generated procedures.
Dependencies retain their own source-style configuration.

Each violation reports its source span, the governing build setting, and an
unambiguous correction when one exists. Unknown effects and unproven bounds
must remain errors while the corresponding check is enabled.

## Cleanup and standard-library design

### Cleanup before error propagation

Implemented: `defer { ... }` runs on every normal scope exit, including error
returns. `errdefer { ... }` runs only when a returned error leaves its scope.
Both share reverse registration order. A later `try` does not require changing
an unconditional `defer`. Direct error returns and `try` use the same cleanup
rules in native code and the MIR interpreter.

Control-transfer statements are rejected inside cleanup blocks. Caught errors
do not trigger `errdefer` unless another error leaves the scope. Assertions and
panic exits do not unwind cleanup.

Compile-time cleanup supports fallthrough, direct returns, `try` propagation,
and `give` from `catch` blocks. Match-arm and catch-block changes remain visible
to outer cleanup. Caught errors do not run enclosing `errdefer`. Error
classification uses resolved tag identities, including imported tags with the
same name. Return values are retained before cleanup in every execution mode.
The [language reference](reference.md#control-flow-and-cleanup) defines these rules.

Compile-time error unions retain their types through parameters, returns, local
and field assignments, and nested payloads. Type and value calls share one
procedure-call evaluator. Cached generated definitions preserve field types
when an interpreter call reuses a generated struct. Local type identities retain
the complete factory namespace, so same-named factories cannot share field types.
Every factory retains its origin module in generated names. Local calls, imported
calls, and specialized generic signatures use the same name. Published paths
retain this origin namespace. Same-named factories in different modules remain
distinct. Multiple import aliases for the same factory share one type. Nominal
identity remains in the origin module when a caller publishes a generated
declaration. Generic substitution preserves module paths and quoted arguments.

Compile-time control flow supports `while`, ranges, slice iteration, and labeled
or unlabeled `break` and `continue`. Loop exits use the same lexical cleanup path
as returns and `give`. Local generated types include iteration context in their
identities, so different iterations preserve their own field types. An interpreter
run permits 100,000 loop body iterations across nested loops and callees, with at
most 32 active procedure calls. Limit
failures produce located compiler errors without unwinding cleanup. Runtime
loop-bound proofs and configurable execution budgets remain roadmap work.

Concrete generated types in compile-time procedure signatures and bodies are
collected before type checking. They require no separate declaration to supply
their layouts. Calls that depend on parameters or local bindings wait for an
execution frame. Collection does not execute value-returning procedures.

Compile-time integer arithmetic retains width and signedness through parameters,
returns, fields, tag payloads, and sequence captures. It shares evaluation with
semantic constant folding and the MIR interpreter. Checked, wrapping,
saturating, bitwise, rotation, comparison, and integer-cast operations include
the full unsigned 64-bit range. Build scripts can compute check settings with
typed arithmetic and loops. Floating-point value execution remains open.
Generated struct methods and constants retain the factory's local values.
Their captured integer expressions preserve width and signedness in native code
and the MIR interpreter.
TODO: resolve generated constants directly on factory-call expressions such as
`Factory().value`. Access through a named generated type is supported.

### Standard-library allocator migration

Decision: standard containers take a `std.mem.Allocator` argument on each
operation that can allocate, reallocate, or release storage. Empty initialization
and operations that only access existing storage require no allocator.
The [standard-library design](std-design.md#explicit-allocator-arguments) defines
the convention, ownership requirements, and background-work exception.

Implemented: `Vec`, `Queue`, `Map`, `Set`, `Buffer`, the text builder, and their
callers use this convention. These containers no longer store allocators.
`Vec`, `Queue`, `Map`, and `Set` use typed allocation, reallocation, and release.
The allocator implements their shared element-size and alignment calculations.
Examples, tests, and API guides use the same API. Failure-injection tests check
partial allocation rollback and preservation of existing contents.

## E. Implementation sequence

1. Settle assertion capture, formatting limits, and target trace capabilities.
2. Add one assertion representation across semantic analysis, MIR, compile-time
   execution, interpretation, and native code generation. The initial implementation
   is complete; the gaps in the implementation status remain open.
3. Define the build lifecycle boundary and shared effect summaries. Initial
   summaries and known recursion groups are implemented. Lifecycle boundaries,
   external contracts, and target refinement across reference aliases remain open.
   By-value indirect target propagation is implemented.
4. Add typed build settings, shared database inputs, and CLI/LSP enforcement
   together with the corresponding analysis. The six implemented settings include CLI and LSP enforcement.
   Do not accept ineffective options.
5. Extend recursion target resolution and add loop-bound analysis and target stack accounting.
6. Extend source checks beyond the implemented line-width, body-length, nesting, and written integer-type checks, with permanent conformance cases.
   Shadowing is now a language error, independent of build settings.

Each stage needs applicable parser, diagnostic, semantic, MIR, interpreter,
and supported native-target coverage. Assertion cases need development and
release coverage. Build-policy cases need custom allocators, imported calls,
indirect calls, generated code, and build-script changes in the LSP.
Run tests with no more than 10 threads.

Deterministic application testing remains a separate
[TODO](../TODO.md#deterministic-application-testing). It includes replayable
inputs, controlled failures, and an application with bounded steady-state work.

## Design sources

[TigerStyle](https://github.com/tigerbeetle/tigerbeetle/blob/main/docs/TIGER_STYLE.md)
and [The Power of Ten](https://spinroot.com/gerard/pdf/P10.pdf) motivate the
resource and control-flow checks. The requirements in this roadmap define
the proposed YSA behavior.
