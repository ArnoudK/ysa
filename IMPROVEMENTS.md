# YSA: improvement list

Generated 2026-11-14 on branch `clinking-gc-std`; last updated 2026-12-09.

**How this was made:** eight read-only review passes, one per area. Each item has a severity (**high / med / low**), a location (`file:line`, relative to the crate unless a full path is given) and a suggested fix.

**Verification:**
- Locations come from reading the code. Nothing was built or run during the review.
- A few items were spot-checked: the tracked core dumps, the GC-only pass pipeline, and the missing CI.
- Treat every item as "verify, then fix".
- Items marked *needs decision* depend on a language-design choice.

---

## Status (2026-12-09)

Done items are listed here and removed from the sections below; git history has the details.

### Done

**Done on 2026-12-09**
- Syntax:
  - each statement ends at a new line or at the closing `}`; `{ log() return 0 }` is a located error instead of two statements;
  - string literals accept `\xNN` (00 to 7F) and `\u{N}` escapes, and the formatter prints other ASCII control characters as `\xNN`;
  - a payloadless tag variant has one spelling: `Shape.empty{}` is a located error.
- Sema:
  - a `void` call used as a value (bound, discarded, an operand, or given to `give`/`return`) is a located error that says to call it as its own statement;
  - an integer constant that does not fit its type names the value and the type's range, in bindings, struct fields, array elements and match patterns;
  - a local constant whose value is a type (`T :: i32`, `P :: Point`) is a type alias in the rest of the body; a struct type declared inside a runtime procedure is a located error;
  - borrow conflicts name the binding that holds the live borrow instead of printing a byte range;
  - a view of frame storage (`^local`, `local[0..2]`, or a value that holds one) stored through a pointer, slice or `[*]T` parameter is a located error, and reference lifetimes and borrows are checked in procedures that nothing calls;
  - a match pattern that names a constant gets a shadowing error that suggests a guard;
  - a type name that names nothing visible is a located error where it is written: a parameter or return type (also in a procedure that nothing calls, and in each specialization of a generic one), a binding's type, or a struct field. A struct that contains such a struct no longer gets a second layout error.
- Comptime:
  - `@sizeOf` and `@alignOf` work in compile-time code, with the runtime layout;
  - compile-time assertion reports show builtin call results such as `@tagRepr(T) = u8`, and arguments of a type call inside a type are captured;
  - a failed instantiation is reported once, without a generic "could not evaluate" error at each use;
  - a constant declared outside any procedure can call a `comptime proc` for a value (`WORD_BYTES :: bytes_for(16)`): elaboration evaluates the initializer and the constant holds the result, including a struct whose type is declared or returned by the called procedure;
  - compile-time struct and option values display as `.{x: 1, y: 2}` and `Some(...)` with the value in diagnostics.
- MIR: a field of a string literal (`"日本".len`) or of a module string constant (`LABEL.len`) lowers as a value instead of failing with an internal error.
- Database and CLI: `ysa check` and the editor check `test` bodies, which were only analyzed when the test ran. `ysa test` runs the tests of a file that also has a `main`.
- Tests: sema tests fail when their source does not parse cleanly.

**Done on 2026-12-08**
- §1 Parser:
  - parenthesized grouping `(a + b) * c`;
  - unary minus on every signed integer and float, with a trap on the minimum value;
  - an unknown `@name` is a located error that names the closest builtin, in expression and type position;
  - only `@export`, `@globalAsm` and `@link` calls are accepted at the top level;
  - `BuiltinKind` has one name table, and sema-internal builtins can no longer be named from source;
  - blocks and `give` carry spans, which replace `body_span`.
- §1 Formatter: comments are kept in every position before a declaration, member, statement, match arm, struct value field or closing brace. Single blank lines, one-line short blocks and one-line struct values are kept, and empty blocks print as `{}`. std, examples, `tests/native` and the `.ysa` files under `crates` are formatted, and CI checks them.
- §1 Diagnostics: `LegacyLinkSystemLibraryBuiltin` is deleted; `invalid use` messages no longer print `@@`.
- §2 Sema:
  - calling a value whose type cannot be called, a misplaced builtin (`@export` in a body, `@atomic(T)` as a value), or a builtin without parentheses is a located error instead of an internal MIR error;
  - a runtime call to a `comptime proc` is a located error;
  - two distinct types with the same short name are qualified in mismatch messages.
- §3 MIR: a `while` condition using `and`/`or` no longer overwrites its terminator.
- §5 CLI: `ysa test <file>` runs that file's tests; the lockfile is only written for projects with a `build.ysa`.
- §7 std: `std.bytes.of_string`; `0 - x` replaced by `-x`. Docs: hello world in getting started; module identity and imports; the sanitizer claims are corrected.
- §8 CI: the gate runs the std tests, a `ysa fmt` check and the host native matrix. `tests/native` had been failing to build because it called the nonexistent `@panic`.

**Front end**
- §1 Parser:
  - token-only typed-value lookahead, which removes the exponential backtracking;
  - brace-depth recovery;
  - a single struct-member parser, with no fake `error` decl;
  - `mut` on fields rejected;
  - unterminated strings stop at a newline;
  - `params_trailing_comma`.
- §1 Formatter:
  - proc-type params, asm escaping and param indent fixed;
  - comments: it now refuses to format instead of dropping them;
  - floats keep `.0`.

**Sema**
- §2 Type soundness: error-union wrap under indirection, variance, a single compile-time-only predicate.
- §2 Protocol constraints: resolved once with scope, all constraints used, unresolved ones reported.
- §2 Calls: no callee-by-name fallback.
- §2 Comptime identity: `ComptimeArgKey` instantiation identity, decl-id collision, `specialization_key_for_type` collisions.
- §2 `type_references_query` no longer reads or re-checks std from disk. It uses the real module and imports, so go-to-definition on imported types works.

**MIR and midend**
- §3 Lowering:
  - per-function source and line info;
  - no silent statement, `give` or `defer` drops;
  - `set_terminator` overwrite is an error;
  - protocol receiver order.
- §3 Validator: `Switch` arm and safepoint checks, definite-initialization check.
- §3 Analyses: sound liveness for address-taken locals; Option/cast callable-target hole.

**Codegen**
- §4 Pipeline: one optimization pipeline, verified before passes.
- §4 Correctness: `fshl`/`fshr` rotates, entry-block ABI temporaries, unions rejected in C signatures, single ABI coercion (12-byte args), GC load path in projections.
- §4 Debug info is per function.
- §4 Asm and kernel: `${N:mod}` renumbering, `no-builtins` on kernel mem* functions.

**Database, driver, CLI, LSP**
- §5 Determinism: deterministic program graph.
- §5 Git dependencies: `git clone --`, temp-checkout rename.
- §5 Source arena: live slots only.
- §5 CLI:
  - `CountingAllocator` removed from the CLI;
  - `ysa run` streams stdio;
  - build-script diagnostics keep their message and `build.ysa:line:col`.
- §5 LSP: bad frames, `exit`/`shutdown` handling, URI handling.
- §5 std location: `std` modules have stable `std:/…` identities. Each `Database` resolves one `StdRoot` when it is built, and the loader maps identities to files. The env/`current_exe`/manifest fallback chain and `YSA_STD_ROOT` are gone.
- §5 Module identity: one `ModuleRoots` table (std dir + every package library dir, on the salsa `SourceCatalog`) names each file, used by both the loader and sema import resolution. A file is one module whether it is the root, `@import("pkg")`, or a relative import, so a library imported both ways no longer splits into two `Point` types. `../` out of a package, package entries not named `lib.ysa`, and `@link` paths in package subdirectories now resolve correctly; an undeclared package reports `unknown package` and a dependency alias that reuses the project's own name is an error instead of a silent collision. `package_source_path`, `load_package_source_graph`, and the root-is-library special cases are gone.
- §5 Test entries: a selected declaration test is its own interned compilation unit (`SourceProgram` = file input + test entry), so selecting a test never invalidates the plain module.
- §5 Driver: each command resolves its project once into a `BuildInput`. Defaults, compilation, link inputs, soname, and the object cache all read that value.
- §5 CLI error rendering: the driver returns `SourceDiagnostic`s that carry their source, and backend failures carry a located diagnostic. The CLI no longer recompiles to render errors and has one rendering path.
- §4 Backend: inkwell pinned to upstream `52c6aea` (LLVM 23.1). Debug declares use inkwell's fixed `DbgRecord` API instead of a raw `llvm_sys` call.
- §5 Generic call sites: caller bodies now take the resolved generated types of their own specialization uses (`program_graph.rs`). This fixed the `Future(u64)` regression that the strict `AggregateType` equality exposed.

**Runtimes**
- §6 Kernel GC: `SeqCst` handshake, unregister deadlock, double registration.
- §6 Alloc GC: rendezvous under one lock, worker-panic abort, snapshot inside the pause.
- §6 Interpreter: depth and step limits, frames popped on error.

**std and docs**
- §7 std:
  - raw `sys`, `int_to_pointer`, mapping `attach`/`view` no longer reachable through `pub` paths (new private `std/platform/linux/mapping.ysa`);
  - `linux_dirent` private;
  - `and`/`or` rewrite.
- §7 Docs:
  - `gc.spawn` replaced by `@gcSpawn`/`@gcJoin`;
  - one platform support matrix in README;
  - atomic memory-model text moved;
  - `clear()` claim corrected.

**Language gaps found by the GUI test application (2026-12-08)**
- Literals: `0x`, `0o` and `0b` integers and `_` digit separators; the formatter keeps the written spelling.
- Module constants:
  - `NAME : T : value` declares a typed constant, and `NAME : T = value` at module level is a located error;
  - array, struct, tag and option constants are readable at runtime;
  - an array of only untyped numbers needs a declared type;
  - a constant with no runtime form, such as a type, is a located error when read at runtime.
- Operators: `!=` and `!=.`; an invalid comparison is one error, not a cascade.
- Soundness: `^view[i]` through a read-only slice or an immutable array no longer gives a writable pointer.
- Tags: a variant without a type carries no payload (`tag { empty, circle: u32 }`).
- Slicing: `items[a..b]` views a fixed array in place, and returning a view of the current frame's storage is rejected.
- `give`:
  - a bare `give` ends a `void` catch block;
  - cleanup blocks may target their own loops and catch blocks;
  - a `void` call passed to `give` or `return` is a located error instead of a MIR failure.
- Calls through a procedure alias (`twice :: lib.double`) no longer fail in MIR lowering.
- `examples/gui`: an immediate-mode widget toolkit, a software rasterizer and a PNG encoder. The `apps/gui_snapshots` e2e case checks its snapshots byte for byte.

**Gaps found by the Rune test application (2026-12-08)**
- Soundness: a call through a module member (`lib.scale(true)`) now checks argument types and count like a call by plain name. Before, std tests and examples passed `string` to `[]u8` parameters unnoticed.
- Floats:
  - `@floatFromInt`, `@intFromFloat` (traps on NaN, infinities and out-of-range values; a constant out of range is a compile error) and `@floatCast`, with one rule set for constant folding, the interpreter and native code;
  - an untyped integer is no longer accepted where a float is expected. Sema used to accept `x : f32 = 5` and MIR then failed; the error now suggests `5.0`, and the IDE offers the fix.
- Control flow:
  - `while true` can end a procedure, and a labeled `break` from a nested loop counts as leaving the outer loop;
  - every MIR `Goto` carries a source span, so a step-limit error in `while true {}` has a location.
- Comptime: a constant can alias a `comptime proc` (`Vec :: std.vec.Vec`, then `Vec(u8)`).
- Builtin completions come from `BuiltinKind::SOURCE` instead of a hand-kept list.
- `examples/gui/png.ysa` decodes PNGs as well; `examples/raylib` type-checks again.
- `examples/rune`: a task list drawn by Rune through a Rust C-ABI bridge, with headless snapshot checks (`cargo run -p xtask -- rune-example`).
- C ABI:
  - native code calls a YSA callback through a generated C-ABI entry point. Before, a by-value struct reached the callback in the YSA ABI and arrived scrambled;
  - `tag(u32)` (or `u8`, `u16`, `u64`) gives a payloadless tag a stable integer form that crosses the C ABI. Each one that arrives by value, from an extern's result or in a callback's arguments, is checked against its variants. `examples/rune` passes styles, keys and its own `Action` tag this way instead of hand-numbered `u32` codes.
- Comptime:
  - constants of a generated struct resolve names in the factory's module, and their errors point into that file;
  - a generated struct's members can call its private members wherever the struct is instantiated.
- Layout: an array field of an aggregate declared in the same module (`pairs: [3]Pair`) is laid out instead of rejected.
- The e2e harness renders each compile-error diagnostic against the file it points into.
- Checking:
  - every non-generic procedure in the program's own modules is type-checked, called or not; only reached ones are lowered;
  - C ABI validation is a database pass, so `ysa check` and the editor report what `ysa build` rejects.
- C ABI soundness:
  - exports take structs and represented tags by value through their entry point; only `_start` keeps the scalar limit;
  - a procedure value crosses the C ABI only as an extern's callback parameter. As a result, a struct field, or a callback's or export's parameter it would be a C function pointer called in the YSA convention, and as a field the C layout counted one pointer where YSA stores two;
  - a `match` that no arm accepts, such as on a tag C wrote out of range through a pointer, stops with a located message instead of reaching LLVM `unreachable`.
- `@tagRepr(T)` names a represented tag's integer type, and compile-time code compares types with `==`; `rune.Program` uses both to require `Action: tag(u32)`.

**Repo and tooling**
- §8 Repo: core dumps untracked; e2e ELF/`.o` files, `.codex`, `ysa.lock` and `tools/split_model.py` removed; `.gitignore` extended.
- §8 Tooling:
  - `rust-toolchain.toml` is the single Rust pin, read by `release-bundle` and the Docker image;
  - `RUST_TEST_THREADS` forced to 10;
  - unknown `xtask` commands exit 1.

### Partly done
- **Formatter:**
  - a comment after code on the same line, or inside an expression, is refused with a located error;
  - a comment after the last member of a struct, tag, union, flags, error or protocol declaration, or after the last match arm, is refused, because those nodes have no closing-brace span;
  - float source spelling is lost (`1e300`).
- **Diagnostics:**
  - line table done, no UTF-16 columns;
  - no suggestion, label or code fields; hints live in the message text, as in `UnknownBuiltin`;
  - about 179 constructors still take `Option<Span>`.
- **Comptime VM:** five `ok_or(VmExit::Abort)` sites and the catch-all `comptime_proc_could_not_evaluate` remain. Builtin calls are dispatched on the name string instead of `BuiltinKind`.
- **Struct table:** a `BTreeMap` with strict lookups, but not keyed by `AggregateId`. `Switch.otherwise` is still an `Option`.

### Open findings
- **[med]** Named fixed-array lengths: `[N]T` with a constant `N` is rejected; the length must be a literal. Declaration heads lower types without context (`lower_type` in `decls.rs`), before module constants are evaluated, so `Type::FixedArray` needs an unresolved length that is resolved after `analyze_module_consts`.
- **[low]** A constant evaluated at compile time cannot hold a struct with struct fields, an option of a struct, or a tag variant with a payload. Compile-time struct values carry no type (`ComptimeValue::StructValue`), so only a top-level struct whose type is declared or returned by the called procedure can be written back as a constant.
- **[med]** `std.platform.thread.worker.join(handle: u64)` (kernel) turns a user integer into a mapping. Worker handles should be an opaque type. `MmapBytesAllocator.free` unmaps any slice it is given. *Needs decision:* the hosted worker is a direct `pthread_join(u64)` extern, which is just as undefined for a bad integer, so this is about whether `std.platform` is a safe API at all. If it is, every platform module needs checked handle types; if not, the safe layer is `std.platform.thread` (`@gcSpawn`/`@gcJoin`) and `std.platform` should be documented as unchecked.
- **[med]** No allocator runs in the MIR interpreter: every std allocator calls libc, syscalls or the GC. A fixed-buffer allocator written in ysa cannot check its storage's alignment, because no builtin exposes a pointer's address or alignment. Programs that allocate, such as `examples/gui`, are therefore only tested natively.
- **[low]** A view of frame storage stored through a parameter is detected only when the parameter itself is the pointer, slice or `[*]T`, or the place dereferences a pointer reached from it. A slice field of a by-value struct parameter (`param.items[0] = ^local`) and storage reached through a local copy of a parameter's pointer are not checked; both need the place's type at each projection.
- **[low]** Integer literals stop at `i64::MAX`, so a larger `u64` cannot be written as a literal. Untyped integer constants are `i64` in sema (`Value::Int`) and in the comptime VM; the fix is an `i128` untyped domain that is narrowed when a type is known.
- **[low]** A byte slice cannot become a `string`. `std.file` opens only `string` paths, so a path built at runtime cannot be opened. This needs a decision on how the UTF-8 invariant of `string` is checked (a validating builtin or a trusted conversion).
- **[low]** Each runtime use of a module array constant rebuilds the array; read-only static data would avoid the copy.
- **[med]** `orelse` has no block form, and `match` is not an expression. Taking an option's value with an early exit (`value orelse { return }`) has to nest the rest of the procedure inside a `match` arm, while `catch` has a block form. A block form that ends in `return` or `give value`, like `catch`, would close the gap.
- **[low]** A C callback argument must be a named procedure at the call site, so a bindings module cannot wrap an extern that takes callbacks in a procedure that takes them as parameters. `examples/rune` declares those two externs in `rune.Program(State, Action)`, which types the state pointer and actions without a wrapper.
- **[low]** The formatter has no line width: a long `@extern` declaration is joined onto one line.

Resolved since the previous status: cross-module comptime factory field access, the extra "type that cannot be lowered" error after a failed module member lookup, same-name types in mismatch messages, and the sanitizer claims.

---

## 0. Priority list (fix first)

### Soundness and correctness (memory safety and miscompiles)

1. **Type checker accepts memory-unsafe coercions.**
   - Error-union auto-wrap applies under pointers, slices and options, so `^T` is accepted as `^(E!T)`.
   - Proc params are covariant, and `^mut ^mut T` is accepted as `^mut ^T`.
   - Location: `ysa-sema/src/typecheck/types.rs:404-535` (§2).
2. **GC runtime races.**
   - Kernel runtime: a store-load (Dekker) race between `enter_managed` and the collector can sweep live objects (`ysa-kernel-gc-runtime/src/lib.rs:1181` vs `784`).
   - Alloc runtime: the rendezvous uses a stale thread count, so it can skip a running thread's roots or hang (`ysa-alloc-runtime/src/lib.rs:774-821`) (§6).
3. **Comptime instantiation identity is built from display strings.**
   - `Make([1,2])` and `Make([3,4])` collide, as do `List(a.Foo)` and `List(b.Foo)`.
   - `AggregateType` equality is not transitive.
   - Generated decl ids collide with protocol method ids (§2).
4. **Native C ABI bugs.**
   - Unions are classified as structs, so later float arguments are silently wrong.
   - 12-byte aggregate arguments fail.
   - ABI temporaries are allocated inside loops, so the stack grows per iteration (§4).
5. **Rotate by 0 produces LLVM poison** (`function_lowerer_ops.rs:1054`) (§4).
6. **MIR lowering silently drops statements whose type is not lowerable** (including `Unknown`), and silently drops `give` and `defer` (§3).
7. **Std exposes raw syscalls and `int_to_pointer` to safe code** through `std.platform.linux`. This breaks the "no unsafe mode" promise (§7).
8. **The formatter changes the program.** It deletes comments, turns `1.0` into `1`, and drops `mut` from proc types. The LSP applies its output to the whole document (§1).

### Determinism and incrementality

9. **Output is nondeterministic.** `ProgramGraph` order comes from `HashMap` iteration, and `MirStructTable` is a `HashMap` that drives LLVM type naming (§3, §5).
10. **Salsa firewall is broken.**
    - Import discovery is untracked and re-walks every transitive AST.
    - The std path comes from the env and filesystem through a 3-level fallback.
    - `type_references_query` re-reads and re-checks std from disk.
    - There are two divergent import collectors (§2, §5).
11. **LSP does a full rebuild on every keystroke.** It re-resolves projects, spawns git, re-checks every open document and mutates the test entry. Nothing is debounced or cancellable (§5).

### Performance

12. **Release builds skip the LLVM optimization pipeline unless the module uses GC**, and passes run before IR verification (§4).
13. **Parser cost is exponential** on nested calls because of a speculative `parse_type` (§1).
14. **GC hot paths are expensive.**
    - Every poll does a full root walk.
    - Every write barrier takes a global mutex.
    - Every root push or pop does an `arch_prctl` syscall.
    - Kernel GC marking is O(N²), with one mmap per object.
    - Barriers and atomic accesses on stack locals stop mem2reg from promoting them (§4, §6).
15. **`CountingAllocator` is the global allocator of the shipped CLI.** Every `realloc` becomes alloc + copy + free (§5).

### Repo and process

16. **Four 41 MB qemu core dumps and several ELF/`.o` files are tracked in git.** The core dumps also point to a real aarch64 `std_sync` crash (§8).
17. **No CI.** The Rust toolchain pin also disagrees with itself (1.93.1 vs 1.97.1) (§8).
18. **The kernel GC runtime is compiled with raw `rustc` from the build machine's checkout path.** It is unlinted, untested and missing from release bundles (§8).
19. **Diagnostics have no suggestion, label or code fields, and ~179 constructors take `Option<Span>`.** This conflicts with the AGENTS.md rules (§1).

---

## Cross-cutting themes

These patterns show up in several crates. Fixing each one once removes many individual items.

- **String or display-name identity instead of interned IDs.**
  - Sema: `InstantiationKey`, `specialization_key_for_type`, type-call alias strings, `StructTable::by_name`, the `"Self"` and `"@This()"` sentinels.
  - MIR: struct-table suffix matching.
  - Backend: GC tracer keys built from hashes of `{ty:?}`.
  - Syntax: `mangle` collisions.
  - Fix once with `AggregateId` / `DeclId` / `ComptimeArgKey`.
- **Fallbacks that AGENTS.md forbids.**
  - std root resolution; callee-by-name lookup; fake empty `error` decl on parse recovery; `<invalid>` in the formatter; diagnostics located against the wrong file.
  - Non-`file://` URIs passed through as paths; swallowed mutex poisoning; `Switch.otherwise: Option`; catch-all `Abort` in the comptime VM.
- **Duplicate implementations.**
  - Analysis: import collectors (2), match exhaustiveness (2), compile-time-only predicates (3–4), typed-module queries (3), protocol-constraint resolution (2).
  - Text positions and identity: line-index / position mapping (3), the builtin "first arg is a type" list (3), primitive name tables (3).
  - Codegen and runtime: ABI coercion (2), native call emission (2), GC runtimes (2), `repo_root` (3), the bench harness (6).
- **Missing source locations.** Optional spans in diagnostics, spanless comptime IR, `Span(0,0)` sentinels, spanless backend and runtime errors, and project errors without the dependency-literal span.
- **Silent truncation or ignoring.**
  - std: DNS file truncation, `read_all_alloc` truncation.
  - Syntax: field `mut` ignored.
  - MIR: `set_terminator` overwrite.
  - CLI: extra CLI arguments ignored, unknown xtask subcommand exits 0.
- **Recursive `Type` walkers copy-pasted ~20×**, each missing different variants. Add one `TypeFolder`.
- **Oversized files.** Syntax `tests.rs` (1,582 lines), driver `tests/misc.rs` (2,598), db `tests.rs` (1,839), CLI `main.rs` (1,336), backend `tests.rs` (1,364), `kernel_alloc.rs` (1,251), sema `block.rs` (1,022).

---

## 1. Front end: `ysa-syntax`, `ysa-format`, `ysa-diagnostics`

### ysa-syntax

- **[med] The `orelse` fallback ignores `allow_tag_value`.** `exprs.rs:500-507`. In `while a orelse b.c {`, the body is taken as a tag payload. Fix: pass the flag through. Also decide and document `orelse` precedence: `1 + a orelse b` and `a orelse b + 1` currently group differently.
- **[med] Integer literals are limited to positive `i64`.** `lexer.rs:233-247`.
  - Literals above `i64::MAX` (for example any large `u64` constant) are rejected, and `i64::MIN` cannot be written.
  - Match patterns cannot be negative (`statements.rs:298-327`).
  - There are no hex, binary or `_` literals, and `types.rs:21-24` is dead code.
  - Fix: lex into `u128`, range-check in sema against the target type, and allow `-Int` in patterns.
- **[med] Notes are re-derived by rescanning the source.** `lib.rs` `annotate_notes`. Notes only attach to items, protocol methods and bindings, and the formatter separately rescans comments. Fix: have the lexer emit comment trivia with spans, and derive both notes and formatter comments from it.
- **[med] `parse()` runs a semantic pass.** `lib.rs:18-28`. The shadowing checks run inside parse, so `format_source` refuses to format valid syntax that has a shadowing error, and LSP formatting returns nothing. Fix: make `parse` syntax-only and run `check_shadowing` as a separate pass.
- **[low] Dead or misleading code.**
  - The unterminated-escape branch at `cursor.rs:192-197` is unreachable, and so is the `Eof` branch at `lexer.rs:355-360`.
  - `ModuleSyntax.package` is always `None`.
  - A bare `@` lexes as a builtin with an empty name.
- **[low] Naming in `identity.rs`.**
  - `InternedName` is not interned; it is an `Arc<str>`.
  - `child` and `child_interned` are near-duplicates.
  - `mangle` uses `replace("::", "_")`, so `a::b` and `a_b` collide (`identity.rs:178`).
  - Hundreds of doc comments are placeholders.
- **[low] `tests.rs` is 1,582 lines.** Split it by grammar area, and add the missing recovery, trailing-comma and nesting tests.

### ysa-format

- **[med] Float formatting loses the source spelling.** Floats now keep `.0`, but `1e300` is written out as a 301-digit literal. Fix: keep the source spelling.
- **[med] `TypeSyntax::Resolved` is a sema-only node inside the source AST.** `ysa-syntax/src/ast.rs`. The formatter has to reject it. Fix: move `Resolved` out of the AST.
- **[low] Allocations.** About 40 `" ".repeat(indent)` calls, plus an `rfind` per struct in `current_line_indent`. Fix: a `push_indent` helper, pre-sizing the output string, and passing the indent down.
- **[low] Thin tests.** CI now checks that std, examples and `tests/native` are formatted. Still missing: unions, protocols and floats in the unit tests.

### ysa-diagnostics

- **[high] Diagnostics cannot carry suggestions or related locations.** `lib.rs:65-76`. Secondary spans live inside some kinds but are never rendered (`:1067-1093`). Fix: add `labels`, `help` and `fixes: {span, replacement, message}`, render them, map them to LSP `relatedInformation` and code actions, and add a stable code per `DiagnosticKind`.
- **[high] Spans are optional on almost every constructor.** About 179 constructors take `Option<Span>`, and `from_kind` (`constructors/core.rs:130`) accepts `None`. Fix: require `Span` for user-facing diagnostics, and add an internal-error/ICE category for compiler bugs (`InvalidMir`, `Generated*Conflict`, ...).
- **[med] Free-text catch-all kinds.** `ParseError`, `CompileError`, `InvalidMir`, `InvalidBuiltinUse` and others carry a free `message: String`; the parser alone has about 100 different texts. Fix: structured kinds (`ExpectedToken { expected, found }`, ...) that carry fix-its.
- **[low] Two renderers.** `Display` (`lib.rs:1042-1053`) prints `{:?}` and raw byte ranges, and `message` is pre-rendered, duplicating `kind.render()`. Fix: keep one renderer.
- **[low] About 167 constructors have doubled or incorrect doc comments.** For example, `from_kind` is documented as "unknown comptime builtin". Also, `ShadowedName.location` does an O(n) prefix scan (`shadowing.rs:51`).

## 2. Semantic analysis: `ysa-sema`

### Type checker core (`typecheck/`)

- **[high] Error-union auto-wrap applies under indirection, so pointers and slices can be reinterpreted (memory-unsafe).**
  - Where: `crates/ysa-sema/src/typecheck/types.rs:481`, reached via the pointer arm (`:453`), `sequence_parts` (`:412`), `Option` (`:441`) and `FixedArray`.
  - What happens: `^T` is accepted as `^(E!T)`, and the same goes for `[]T`→`[](E!T)` and `?T`→`?(E!T)`. `wrap_expr_for_expected_type` (`:657`) only wraps at the top level, so a pointer passes through with a different layout.
  - Fix: split the check into `value_coercible` (top level) and `types_equivalent` (structural, used below `Pointer`, `Slice`, `Option`, `FixedArray` and `Proc`).
- **[high] Variance is unsound.** `types.rs:525-535`, `:464`.
  - Proc params are checked covariantly, so `proc(p: ^mut i32)` is accepted where `proc(p: ^i32)` is expected.
  - `^mut ^mut T` passes as `^mut ^T`, the `T**` → `const T**` hole.
  - Fix: make params contravariant, and make anything behind `mut` indirection invariant.
- **[high] `AggregateType` equality is name-only when either side is unresolved, so it is not transitive.** `model/types.rs:436-446`. Unresolved `Foo` equals both `a.Foo` and `b.Foo`, which breaks `Eq`/`Hash`, and a failed resolution silently type-checks against any type with the same name. Tests (`tests/helpers.rs` `aggregate(name)`) depend on this. The structural-identity prototype bench asserts the same (see §8). Fix: an unresolved type never equals a resolved one; report an error at resolution and use a poison type.
- **[high] Three "compile-time-only type" predicates disagree.**
  - `decls.rs:285` treats `Type` and `Abi` as compile-time-only.
  - `comptime/support.rs:315` adds `Link` and `LinkSet`.
  - `typecheck/types.rs:8` adds `Module`, `Option` and `ErrorUnion`.
  - The check for `main` (`lib.rs:196`) only rejects `Type` and `Module`.
  - Effect: `proc(l: Link)` is a runtime param in source code but a comptime param in generated code, and `main :: proc() Link` is accepted.
  - Fix: a single `Type::is_compile_time_only()`.
- **[high] Protocol constraints are resolved twice, and the wrong first pass blocks the right one.** `decls.rs:910-919` looks up by bare name (last insert wins, `:808`), and `headers.rs:84` then skips the scope-aware resolution. Fix: delete the by-name pass.
- **[high] Unresolved constraints skip conformance checking.** `typecheck/resolution.rs:496-504` uses `else { continue; }`, so the argument is accepted unchecked when a lookup fails. Fix: report a located error.
- **[med] Only the first constraint of a multi-protocol type param is used.** `resolution.rs:857` calls `constraints.first()`, so methods of `B` in `@conforms(A, B)` can't be called. Fix: search all constraints and report ambiguity when two define the method.
- **[med] Unresolved callees fall back to a name lookup.** `resolution.rs:732-735` picks the first `DeclHead::Proc` with the same name in any container. Fix: require `resolved_to`.
- **[med] Same-module lookups scan heads linearly (O(N·M)).** `resolution.rs:523,585,624,718,823`. Imported modules use an indexed lookup, so there are two implementations. `find_method_proc_head` also clones a `ProcHead` per call (`:812`). Fix: `ProcHeadsById` for the current module, returning `&ProcHead`.
- **[med] A fresh `AggregateResolver` (HashMaps of every struct and protocol) is built on every type resolution.** `decls.rs:37-40`, `type_lowering.rs:38`. Fix: build it once per module.
- **[med] Type-call identity is stringly typed and resolved through a chain of fallbacks.**
  - Where: `typecheck/type_paths.rs:298-395`. The type call is formatted to a display string, then resolved by trying four ways in turn. The last one assigns even `Type::Unknown`, with no diagnostic.
  - `split_top_level_qualified_name` (`:446`) ignores quotes, so `source:"a/b.ysa"::F(..)` is split inside the quoted path.
  - `substitute_call_type_args` (`model/utils.rs:76`) substitutes into these strings lexically.
  - Fix: a structured `Type::Call { factory, args: Vec<ComptimeArgKey> }`.
- **[med] There are two match-exhaustiveness implementations.** `typecheck/block.rs:781-930` and `typecheck/patterns.rs:376-430`. `non_exhaustive_match` doesn't list the missing variants. Fix: one engine, with the missing variants offered as a suggestion.
- **[med] About 20 recursive `Type` walkers are copy-pasted, and each misses different variants.**
  - `normalize_type` (`decls.rs:923`) misses `Atomic`.
  - `substitute_this_type` (`comptime/support.rs:326`) misses `Atomic` and `Proc`.
  - `type_syntax_from_semantic_type` (`comptime/type_syntax.rs:7`) returns `None` for `Atomic`, `Flags` and `DynamicProtocol`, and falls back to `Named("_")` (`:67`).
  - Fix: `Type::map_children` / `try_fold`, or a `TypeFolder`.
- **[med] Magic name sentinels `"Self"` and `"@This()"`.** `resolution.rs:636`, `calls.rs:889`, `comptime/support.rs:337`, `vm/types.rs:167`. Any aggregate named `Self` gets substituted, even a resolved one. Fix: dedicated `Type::ProtocolSelf` / `Type::This` variants.
- **[med] A missing body or const syntax silently becomes an empty proc or an `Int(0)` const.** `typecheck/module.rs:345-347`, `:94`, `:110`. Fix: report a located internal error.
- **[med] Imported struct tables are deep-cloned for every module typecheck, twice.** `typecheck/module.rs:399-434`. Fix: a layered lookup (local tables plus `&ModuleRegistry`).
- **[low] `StructTable::by_name` is a global bare-name index (last one wins).** `model/table.rs:122,152`. It is used for `aggregate_type("Gc")`. Fix: look up by `AggregateKey`.

### Comptime VM (`comptime/`)

- **[high] Instantiation identity comes from display strings, which collide.**
  - Where: `model/analysis.rs:48`, `comptime/support.rs:12`, `vm/calls.rs:31`, `instantiate.rs:757`, `conversion.rs:3`.
  - Arrays display as `<array:N>`, structs as `<struct-value:N>`, and aggregates as their bare name. So `Make([1,2])` and `Make([3,4])` share one key, and so do `List(a.Foo)` and `List(b.Foo)`: **the second call returns the first type**.
  - The collector path uses the syntax text instead, so `Make(N)` and `Make(3)` produce distinct types.
  - `format_type_arg_syntax` falls back to `{ty:?}` (`instantiate.rs:796`).
  - Fix: a structured, hashable `ComptimeArgKey`.
- **[high] Generated decl ids collide with protocol method ids.** `elaboration.rs:98-110` takes the max over head ids but ignores `ProtocolDecl.methods[*].decl_id`. If a module ends with a protocol, the first generated struct overwrites a method. `decl_table_capacities` (`decls.rs:57`) counts them, so this is duplicated logic that has drifted. Fix: record `next_decl_id` / `next_container_id` in `DeclaredModule`.
- **[high] Many VM failures abort with no diagnostic.** There are about 30 `ok_or(VmExit::Abort)` sites, for example `vm/mod.rs:85-92,131,134,147,157`, `vm/values.rs:28`, `vm/eval.rs:124`, `vm/control.rs:126,136`. They are covered by a catch-all `comptime_proc_could_not_evaluate` (`comptime.rs:160`). `comptime.rs:554` reports only `if diagnostics.is_empty()`, which also counts unrelated diagnostics, so a failure can end with **no error at all**. Fix: give each site a specific located diagnostic and remove the catch-all.
- **[med] The comptime IR lacks spans.** In `comptime/model.rs`, `Int`, `Bool`, `String`, `Not`, `Return`, `Assign`, `Bind`, `Give` and the type nodes have no span. `give` outside a catch reports the call span, and there are 7 `Span::new(0,0)` dummies (`comptime.rs:440-470`).
- **[med] The whole frame is cloned on every loop iteration.** `vm/loops.rs:42`: up to 100k copies of locals, arrays and structs by value. Name reads also clone values (`vm/values.rs:18`, `eval.rs:177`), so indexing an array in a loop is O(n²). Fix: a scope stack, and `Rc`-shared aggregate values.
- **[med] Module environments are rebuilt for every call, with O(N²) syntax-to-head matching.** `comptime.rs:303/355/414/500`, `environment.rs:45,142`. `ysa-db/src/program_graph.rs:800` triggers this per specialization. The matching duplicates `typecheck/syntax_maps.rs`. Fix: one syntax map keyed by `DeclId`, cached per module as a salsa query.
- **[med] There are four near-identical comptime entry points and five hand-built `ComptimeFrame`s.** Frames are built at `comptime.rs:110,282,455`, `vm/mod.rs:96` and `instantiate.rs:74`. Fix: `ComptimeSession::new` and `ComptimeFrame::for_call`.
- **[med] The primitive and target-enum name tables are duplicated.** `comptime/support.rs:279` vs `BuiltinTypeSyntax::from_name`, `typecheck/types.rs:810-840` and `type_syntax.rs:95`. `.linux` becomes `Enum("linux")` whatever the expected type.
- **[low] Avoidable clones in hot paths.**
  - `comptime.rs:211/227/249` clone `result.value` three times just to match on it.
  - `model.rs:417/428` clone the keys on every lookup.
  - `model.rs:440` scans all instantiations linearly.
  - `vm/mod.rs:51` runs `mangle()` per call, and `:97` clones a `ProcHead` per call.
- **[low] Hard-coded VM limits.** The call depth is a literal `32` (`vm/mod.rs:64`), while the iteration limit is a constant elsewhere (`loops.rs:11`). Fix: one documented `ComptimeLimits`, with a diagnostic that suggests the limit.

### Model, identity and infrastructure

- **[high] A salsa query reads and type-checks std from disk just to get a module id.** `typecheck/type_refs.rs:21` calls `builtin_module_registry().next_module_id()` (`builtins.rs:161-188`, which goes through the env, `current_exe` and manifest-dir fallback chain). It is reached from `type_references_query` (`ysa-db/src/lib.rs:483`). That is untracked I/O plus a full std check on every edit, and it also produces the wrong id. `analyze()` (`lib.rs:81`) and about 100 tests do the same. Fix: pass the real `ModuleId`, keep the registry as a db input, and make the std path one explicit input.
- **[med] `Name.symbol` is dead data from throwaway interners.** `model/primitives.rs:170`. The `Eq`/`Hash` derives compare symbols from unrelated interners (`comptime.rs:258`, `vm/generated.rs:94,265`, `decls.rs:300`), and `.symbol` is never read. Fix: one shared interner, or drop `Symbol`.
- **[med] `specialization_key_for_type` is a second key scheme, and it collides.** `model/utils.rs:117-178`. `Flags` and `DynamicProtocol` fall back to `display()` (the bare name), and aggregates ignore `generated_identity` and embed `{:?}`. Fix: unify it with `ComptimeArgKey`.
- **[med] LSP type references use a third, weaker resolver.** `typecheck/type_refs.rs:120-171`. `ModuleRegistry::default()` means cross-module references never resolve, `decl_table.iter().next()` is taken as the "local module", and `.or_else` makes go-to-definition on `List` in `List(Foo)` jump to `Foo`. Fix: derive references from the checker's `ResolvedName` / `ExprFact`.
- **[low] `current_module_key` infers the module from `heads.first()` and panics on empty input.** `typecheck/resolution.rs:10-15`. Fix: thread `&ModuleKey` through and delete the inferring wrappers.
- **[low] Misused diagnostics and docs.** Invalid `@atomic` storage is reported as `builtin_argument_expectation_mismatch` on the wrong span (`lib.rs:228`). The doc comment at `lib.rs:24` is misplaced. There are about 38 free-text `compile_error` uses in `comptime/`.
- **[low] Source paths are patched in quadratically.** `reference_safety.rs:28-32`, `vm/eval.rs:15-20`. Fix: attach the path at push time.
- **[low] Oversized files and duplicated `DeclId` vec-maps.** The large files are `typecheck/block.rs` (1022 lines), `decls.rs` (954), `typecheck/calls.rs` (924) and `resolution.rs` (880). `DeclIdMap`, `ComptimeProcDefsById`, `ContainerAggregatesById`, `DeclInfoById` and `ProcHeadsById` reimplement the same thing. Fix: one generic `IdVec<I, T>`.

### Tests

- **[med] Tests are slow and depend on the environment.** `tests/helpers.rs:44` and about 100 `analyze()` calls re-read and re-check std from disk. Fix: build the registry once per test binary, and add `analyze_with_registry`.
- **[med] Missing regression tests for the bugs above.**
  - same-named types from two modules passed to one factory;
  - array or struct comptime args;
  - `Make(N)` vs `Make(3)`;
  - a protocol as the last decl followed by a generated struct;
  - rejecting `^T`→`^(E!T)` and `proc(^mut T)`→`proc(^T)`;
  - calls to `@conforms(A, B)` methods.

## 3. MIR and midend

### ysa-mir

- **[high] Imported procedures get the root file's path and line table.**
  - Where: `crates/ysa-mir/src/lower.rs:145-191`, `model.rs:14-25,205-218`, `validate.rs:498-526`.
  - `MirLoweringContext.source_path` is the root module's path, and it is used for every proc, including std and imported ones. `MirModule::line_starts` is filled with the *root* text.
  - Effects: lowering and validation errors in imported code point at the wrong file. The backend's `mir.line_col` (`function_lowerer.rs:453`, `debug_info.rs:80,88,595`) emits **wrong DWARF lines for imported code**. The interpreter's non-exhaustive-match error (`ysa-runtime/src/eval.rs:190`) has the same problem.
  - Fix: delete `MirModule::{source_path, line_starts, line_col}`, resolve locations through each function's own `MirFunction.source: Arc<SourceFile>`, and pass the function to the error constructors.
- **[high] Lowering silently drops statements whose type is "not MIR lowerable".**
  - Where: `lower/flow.rs:19-20,32-33,45-46,196,286-287`, `lower/statements.rs:99-100,133-134`, `lower/inputs.rs:112-121`.
  - `match`, `for`, `while`, bindings, assignments, expression statements and return values become `Ok(current)` when their type is not lowerable. That includes `Type::Unknown`, so a leaked sema error makes code vanish.
  - `is_mir_lowerable_type` also doesn't recurse into `FixedArray`, `Atomic` or `Proc`.
  - Fix: erase only explicitly compile-time-only types (`Type`/`Module`), and make anything else a located `MirLowerError`.
- **[high] `give` with no target and `defer` with no scope are silently ignored.** `lower/flow.rs:129-131`, `:57-60`. The side effects of `give f()` disappear. Fix: report a located internal error.
- **[high] The struct table iterates in nondeterministic order, and lookups fall back to display names.**
  - Where: `model.rs:291-348`, `lower/state.rs:152-192`.
  - `MirStructTable` is a `HashMap`, and the backend iterates it to create LLVM named types (`module_setup.rs:33,343`). LLVM renames duplicates (`Foo` / `Foo.0`), so **builds are not reproducible**.
  - Lookups guess by display name and suffix-match through `rsplit_once('.')`, so they can pick another module's `Foo`, and every miss costs an O(n) scan.
  - `StructLoweringTable` has an extra `generated` tier, so it behaves differently from `MirStructTable`.
  - Fix: store shapes in a `Vec` keyed by an interned `AggregateId(u32)` in `Type::Aggregate`, and make a miss a hard error.
- **[med] `Switch.otherwise: Option` is handled differently by every consumer.** `ops.rs:114`, `lower/patterns.rs:46-53`. Lowering always sets it; the interpreter has a runtime fallback (`eval.rs:187-193`), while LLVM rejects it (`function_lowerer.rs:406`). Fix: make it mandatory.
- **[med] The validator does not check `Switch` arms.** `validate.rs:233-247`. Arm constant types, string arms on a non-String discriminant, and duplicates all go unchecked. The backend's `into_int_value()` (`function_lowerer.rs:419`) panics with no message, and duplicate cases produce invalid IR.
- **[med] `Call.safepoint` is redundant and never validated.** `ops.rs:469`, `lower/calls.rs:539-549`. GC rooting trusts it. Nothing checks that it matches `callee.gc_enabled`, or that a caller of a GC callee is itself GC-enabled (it has to pass the hidden GC parameter), so a wrong flag leaves **pointers unrooted**. Fix: derive the flag from the callee, or validate both invariants.
- **[med] A protocol call evaluates its receiver after the arguments.** `lower/calls.rs:489-499`. This contradicts the documented ordering rule and differs from direct calls. The `zip(params)` also truncates silently on an arity mismatch, and `:481` uses a dummy `&Type::Unknown`.
- **[med] `set_terminator` silently overwrites an existing terminator.** `lower/cfg.rs:52-54`. CFG edges can be lost without any error. Fix: report a located internal error.
- **[med] The verifier has no definite-initialization check.** `validate.rs:100-117`. A local can be read before assignment, which means reading garbage from allocas or GC slots. Fix: a forward maybe-uninit dataflow pass over the liveness bitsets.
- **[med] Liveness is unsound for address-taken locals, and only the backend corrects it.** `liveness.rs:27-86` vs `ysa-backend-llvm/src/function_lowerer_roots.rs:20-35,232`. Fix: move the address-taken handling into `ysa-mir::liveness`.
- **[med] Inline-asm `Out` operands carry a placeholder `value`.** `ops.rs:36-47`. That forces special cases in visit, liveness, validate, effects and lowering. Fix: `enum MirAsmOperand { In(Operand), Out(LocalId), InOut { local, input } }`.
- **[med] Error types are inconsistent.** There are four of them (`MirLowerError`, `MirValidationError`, `MirOptimizationError`, `MirTypeError`), with different path formats and a `source_path: None` at `validate.rs:166-179`. Fix: one `MirError { function, span, kind }` that carries suggestions.
- **[med] `Rvalue::Call` duplicates per-site data.** `ops.rs:459-474,642-652`. Each call stores `params: Arc<[Type]>`, and extern calls store an owned symbol `String` plus their contract. Fix: a module-level extern table (`ExternId`), with params derived from the callee.
- **[med] Scope maps are cloned heavily, and temporaries are unbounded.** `lower/state.rs:87-104` and others.
  - `LocalIds` is a `HashMap<String, LocalId>` cloned for every loop, arm and catch.
  - Every operand gets a `format!("tmp{}")` temp, and 8 hand-rolled `locals.push` sites exist.
  - Fix: a scoped stack with truncation marks, lazy temp names, and a single temp allocator.
- **[low] Dead parameter-mode filters and an unreachable `_ =>` branch.** `lower.rs:300`, `inputs.rs:92`, `calls.rs:619-661`. Also, `finish.rs:55` counts params from the unfiltered list.
- **[low] There are two ways to represent a missing span.** `source_info_or_default` invents `Span(0,0)`, while `Return.source` is an `Option` and `Goto` has no source, so break/continue lose their location. Fix: require a real `SourceInfo` on every terminator.
- **[low] GC classification re-walks bodies on every fixpoint pass.** `lower/gc.rs:14-25,51`. That is quadratic, and `unwrap_or(false)` hides missing IDs. Fix: a reverse-edge worklist, with a missing ID as an error.
- **[low] Successor enumeration is copy-pasted.** `liveness.rs:107-130`, `ysa-midend/src/effects/collect.rs:295-315`. Fix: `Terminator::successors()` plus a shared `reachable_blocks`.
- **[low] `validate.rs` has about 560 lines of inline tests, and test builders are duplicated across 4 crates.** Move the tests to `validate/tests.rs` and share one `#[cfg(test)]` builder module.

### ysa-midend

- **[high] Callable target analysis loses targets wrapped in `Option` or a cast.** `effects/targets.rs:273`. The `_ => Value::unknown()` branch never `expose`s operand targets. So `some(f)` passed to a `?proc` hides `f`, and `f`'s callback parameter can be inferred as `{pure}` only. Effects and recursion analysis are then **likely unsound**. Fix: expose operands in the fallthrough (or model Variant payloads), and add a regression test.
- **[med] Target analysis repeats whole-module passes and clones heavily.** `effects/targets.rs:68,85,120-176,289`. Each round re-evaluates every statement, `operand()` clones the whole `BTreeMap` value tree, and `value_path` allocates per place. Fix: a function-level worklist, and walk paths by reference.
- **[med] `validate_mir` runs up to 4× on the same module.** Calls are in `optimize.rs:53,61`, `effects.rs:266`, the backend (`lib.rs:173,196`) and the runtime (`eval.rs:42`). Fix: a `ValidatedMir` newtype; keep post-opt validation under `debug_assertions`.
- **[med] The optimizer does no CFG or copy cleanup.** `optimize.rs:52-63`. It only removes dead assignments and compacts locals. Every place read is copied into a temp, and empty goto, join and unreachable blocks remain. All of this feeds liveness, GC roots and LLVM. Fix: unreachable-block removal, goto threading, single-use temp forwarding and pure-`Eval` removal.
- **[low] Each removable statement is classified twice.** `optimize.rs:92,116`.
- **[low] There is no `Trap` effect.** `effects.rs:21-46`. Checked arithmetic, bounds checks and `Unreachable` can all abort the program, but the analysis doesn't record that, so a "cannot fail" policy would be wrong.
- **[low] Reachability is computed twice per function, and caller lists hold one entry per call site.** `effects/collect.rs:31`, `targets.rs:63`, `graph.rs:9-13`.

## 4. Codegen: `ysa-backend-llvm`, `ysa-target`

### Codegen correctness

- **[high] Release builds skip LLVM IR optimization unless the module uses GC.**
  - Where: `crates/ysa-backend-llvm/src/lib.rs:307-322`. `run_passes` (including `default<O2>`) only runs inside `if mir.uses_gc()`.
  - Effect: non-GC release output gets only target-machine codegen. That contradicts `docs/llvm-backend.md`. Dev builds also behave differently for GC and non-GC modules.
  - Fix: build one pipeline from `optimize`, and prepend `place-safepoints` only for GC modules.
- **[high] Passes run before the module is verified.** `lib.rs:181/204` verify only after `lower_module` has already run passes (`:317`). Malformed IR can abort the process instead of returning a `BackendFailure`. Fix: verify right after lowering, then run passes, and use `set_verify_each(true)` in dev builds.
- **[high] Rotating by 0 (or by a multiple of the width) produces poison.** `function_lowerer_ops.rs:1054-1092`. `inv = width - (rhs & (width-1))` becomes `width`, so the shift is poison. It works at O0 on x86 by accident. Fix: use `llvm.fshl` / `llvm.fshr`, and add a test.
- **[high] ABI temporaries are allocated at the current insertion point, so the stack grows on every loop iteration.** Affected: `function_lowerer_rvalue.rs:717-721` (`c_sret_result`), `native_abi.rs:236-244` (`reinterpret_aggregate_prefix`) and `function_lowerer.rs:783-786` (`abi_coerce_slot`). A loop that calls a C function returning a struct eventually overflows the stack. `entry_alloca` exists for exactly this. Fix: route all three through `entry_alloca`.
- **[high] Unions in extern C signatures are classified as structs.** `native_abi.rs:118-131`, plus a duplicate in `ysa-driver/src/native_validation.rs:76-80,142-146`. The lookup drops `shape.kind`, so `union {f64, f64}` becomes `Split[Float64, Float64]`. Every later float argument then shifts, and **C receives wrong values silently**. Fix: classify unions by max size and alignment, or reject them with a located error.
- **[med] There are two ABI-coercion implementations, and 12-byte aggregate *arguments* appear to fail.** `function_lowerer.rs:759-793` requires equal store sizes, while `native_abi.rs:208-269` copies a common prefix. `{u32,u32,u32}` → `{i64,i32}` (16 bytes vs 12) gives "cannot reinterpret LLVM value" after sema has accepted the signature. Tests cover only 12-byte returns. Fix: keep one routine (prefix copy through an entry slot).
- **[med] Pointer loads in place projections bypass the GC load path.** `function_lowerer_values.rs:320-330,398-403` use a plain `build_load`, while `load_traced_value` uses `Acquire`. That is a data race with `Release` stores from other threads. Fix: have projections call `load_value`.
- **[med] Slice and string values can be torn.** `function_lowerer_gc_access.rs:81-121`. Only the pointer half is atomic. If a mutable slice can be shared across `GcSpawn` threads, a reader can pair a new `len` with an old `ptr`. Fix: forbid unsynchronized sharing in sema, or publish the pair atomically. **This needs a language decision.**
- **[med] Debug info attributes every function to the module's source file.** `debug_info.rs:30-70`, `function_lowerer.rs:453`. This is the same root cause as the MIR `line_starts` item in §3. Fix: one `DIFile` per `function.source`.
- **[med] The entry wrapper picks the first MIR function named `main`.** `entry_wrapper.rs:12-17`. A dependency's `main` could win, and the signature errors (`:21-35`) carry no span. Fix: mark the entry function by canonical path, and check its signature in sema.

### GC root and barrier handling

- **[med] The statepoint machinery is dead: no RS4GC pass ever runs.**
  - Dead code: `lib.rs:657-702` (`statepoint-id` attributes), `gc_call.rs:1-90`, and `ysa-driver/src/native_link.rs:448` (`stackmaps.ld`).
  - Cost: `gc_call.rs` routes every aggregate-returning call in GC modules (including `String` and slices) through a `noinline` adapter with a memory round-trip.
  - Fix: delete it. Keep `gc "statepoint-example"` only for place-safepoints, and rename `function_requires_gc_statepoints`.
- **[med] Root liveness stores are emitted before every statement and terminator.** `function_lowerer_roots.rs:188-247`. That is O(statements × roots), and `slot_ty` is rebuilt per slot. Fix: store only when liveness changes, or only at safepoints; cache `slot_ty`.
- **[med] GC barriers and atomics also apply to stack locals.** `function_lowerer_gc_access.rs:11-39,381-394`. Every traced store becomes a `Release` store plus a `ysa_gc_write_barrier` call, and loads become `Acquire`. As a result **mem2reg never promotes pointer locals**. Fix: pass the place kind, and use plain accesses for non-address-taken locals.
- **[med] C-visible entry points never re-enter managed state.** `native_exports.rs:122-221` and the C callback path (`rvalue.rs:808-818`). A YSA function called back from C runs barriers concurrently with a collector that thinks the thread is parked. Exports with `gc_enabled` also omit the hidden GC parameter, and the only symptom is a span-less verifier error. Fix: emit enter/exit-managed transitions, and reject GC exports in MIR validation.
- **[low] GC trace functions are keyed by a 64-bit FNV hash of a `{ty:?}` string.** `gc.rs:66-110`. A collision would make two types share one tracer. The FNV loop is also duplicated (`lib.rs:683-698`). Fix: key by the identity itself.

### Inline assembly

- **[med] Registers are validated only in the backend, from a hardcoded list.** `asm_lowering.rs:14-44,67-83`. Sema checks only that names are alphanumeric, so bad registers never show up in the LSP. The list accepts `rsp`, `rbp` and `x29`/`x30`, although GC functions force `frame-pointer=all`. Fix: per-arch register sets in `ysa-target`, validated in sema with a suggestion.
- **[med] `${N:modifier}` operand references are not renumbered.** `asm_lowering.rs:374`. Outputs are reordered first, so `${0:w}` silently refers to a different operand.
- **[low] The narrowing path at `asm_lowering.rs:324-331` is dead,** because sema only allows 64-bit and bool operands.

### Kernel-direct runtime (`kernel_alloc.rs`, 1,251 lines)

- **[med] The runtime `memset`/`memcpy`/`memmove`/`memcmp`/`strlen` bodies lack `"no-builtins"`.** `kernel_alloc.rs:73-440`. LLVM can turn their loops into calls to themselves, which recurses forever. This becomes general once the optimization item above is fixed.
- **[med] Syscall numbers and syscall asm are hardcoded in 3 places.** `kernel_alloc.rs:20-26,1143`, `assertion.rs:347-354`. Fix: one per-arch Linux syscall table in `ysa-target`, or write these routines in YSA std.
- **[low] Panics and unchecked indexing.** `params[0..2]` at about 12 sites. It panics if the user declared `memset` with a different arity (`:77`). There is also `unreachable!()` at about `:817`.
- **[low] About 15 `unsafe` blocks have no SAFETY comment.** `kernel_alloc.rs:112,237,245,276,284,356,361,1013,1021,1223`, `entry_wrapper.rs:308,345,350,390`, `function_lowerer_gc_access.rs:283`, `function_lowerer_rvalue.rs:624`.
- **[low] Kernel mode does one `mmap` per allocation.** Track this in TODO as a known limitation.

### Duplication, dead code and rule violations

- **[med] Native call emission and ABI signatures are implemented twice.** `function_lowerer.rs:309-347` vs `rvalue.rs:681-795`, and `lib.rs:554-606` vs `native_exports.rs:86-121`. `emit_llvm_ir` and `emit_object` also share a prologue. Fix: one `native_c_signature`, one call emitter, and one `lower_and_verify`.
- **[med] Errors are plain strings, often without a span, and never carry a suggestion.** `BackendError` (`lib.rs:96-110`). Fix: add a span and a suggestion, and move user-facing checks into sema or MIR.
- **[low] Dead or redundant code.**
  - `CodegenOptions::emit_ir` is never read.
  - `hash & i64::MAX` is applied twice (`lib.rs:699-700`).
  - `module_setup.rs:271` has a redundant condition.
  - `display_type` duplicates `Type::display()`.
  - The context label at `function_lowerer.rs:178` is wrong.
- **[low] Panicking `assert!`s.** `lib.rs:624-627,638-641`.
- **[low] Hot-path inefficiencies.**
  - `aggregate_is_union` linearly scans all structs on every projection (`types_intrinsics.rs:22-33`).
  - `lower_place_ptr` clones `Type`s.
  - String literal parts allocate per match arm.
- **[low] Target hardcoding.** `USize`, `ISize` and slice lengths are fixed to `i64` (`types_intrinsics.rs:43,63`). `ConstInt` lowers silently while `ConstFloat` is rejected.

### Tests

- **[low] A legacy assertion checks for a removed design.** `tests.rs:302-306`. Remove it.
- **[med] Unit coverage gaps.**
  - Not tested at the IR level: C ABI Split/sret/HFA, Windows aggregates, union arguments, rotate, the non-GC optimized pipeline, and alloca placement inside loops.
  - Split the 1,364-line `tests.rs`.

### ysa-target

- **[med] Target ABI facts live outside `ysa-target`.** They are scattered across C aggregate classification (`ysa-sema/src/native_c_abi.rs:126-150`, duplicated verbatim at `:187-210`), the asm register sets, the syscall numbers and the `_start` asm. Fix: add `c_abi`, `registers` and `linux_syscalls` modules here.
- **[med] `TargetArch::None` / `TargetOs::None` plus Option-returning methods.** `lib.rs:17-36,155-207`. These cause 32 match sites in the backend with impossible arms. Fix: `Target::Native(NativeTarget) | Target::JavaScript`, with non-optional fields.
- **[low] Each target has two names, and the triple strings are duplicated.** `lib.rs:50-60`, and `name()` vs `llvm_triple()`.
- **[low] `host()` never returns Windows.** `ExecutionPlan` is run policy and belongs in the driver. `docs/llvm-backend.md:6` is outdated.
- **[low] There are no tests.** Add a round-trip table test.

## 5. Database, driver, CLI, LSP, editor

### ysa-db

- **[high] Import discovery is not a salsa firewall, so most queries depend on every transitively imported AST.**
  - Where: `crates/ysa-db/src/lib.rs:672-716` (`collect_import_paths`, `imported_source_programs*`). These are plain functions that re-walk the ASTs through `parse_query`, and they are used by `registration_requests_query` (`:98`), `imported_module_registry_query` (`module_registry.rs:30`) and others.
  - Effect: editing a function body in std makes every importer re-run instead of backdating, and each revision costs O(M²) AST visits.
  - Fix: tracked `direct_imports` / `transitive_imports` queries that return `Eq` `Arc<[SourceProgram]>`.
- **[high] Each `@import("std")` inside a tracked query reads the environment and the filesystem.** `lib.rs:733` → `standard_library_source_path()` (`ysa-sema/src/builtins.rs:112`) checks `YSA_STD_ROOT`, then `current_exe()`, then stats a file, then falls back to `CARGO_MANIFEST_DIR`. That is an impure, untracked input and a 3-level fallback. Fix: resolve it once when the `Database` is built and store it as an input.
- **[high] Two divergent import collectors.** `ImportPathCollector` (`lib.rs:718`) and `ImportCollector` (`source_loading.rs:147`). The loader prunes `match builtin.target.*` but ignores package imports, while the query side does the reverse, so the files on disk and the queried graph can differ. Fix: one target-parameterised tracked collector, which the loader also uses.
- **[med] Target-gated pruning matches on the literal identifier `builtin`.** `source_loading.rs:214-227`. After `b :: @import("builtin")` no pruning happens, so a Windows-only import becomes an I/O error on Linux. Fix: resolve the binding semantically, or reject aliasing `builtin`.
- **[high] Program-graph output order depends on `HashMap` iteration.** `program_graph.rs:512` uses `extract_if` on a RandomState map, and `:166-176` seeds the BFS from `self.entries`. The result is **non-deterministic MIR and objects**, and `ProgramGraph: PartialEq` never backdates. Fix: use `IndexMap`/`BTreeMap` or sort by canonical path. The `decls.iter().any` dedup at `:515,522` is O(n²); use a `HashSet`.
- **[high] The LSP re-resolves every project on each keystroke.** `ide_project.rs:48-127`, called from `ide.rs:167-181`. On every edit it:
  - builds a fresh build-script `Database` (re-type-checking std);
  - runs `git rev-parse`/`remote` and possibly `clone` (`config.rs:275-320`);
  - reloads every import graph;
  - calls `bump_source_catalog()` unconditionally;
  - toggles build-check inputs twice.

  Fix: re-resolve only when `build.ysa` changes, keep the build DB persistent, and bump only when the source set changes.
- **[high] Selecting a test entry mutates the shared source input.** `ide_project.rs:129-154`, `test_entry.rs:50`. Each test invalidates and recomputes the file's whole parse→MIR pipeline, then the non-test pipeline again, on every keystroke. `parse_query` (`source.rs:100`) also deep-clones the `ParseResult`. Fix: make the test entry an interned query key.
- **[med] Forgotten sources stay in the arena.** `source.rs:76-91`. `ids()` and `all_source_ids()` (`lib.rs:959`) still iterate deleted files and stale package versions, so rename edits dead files and memory grows without bound. Fix: keep a live set or `Vec<Option<_>>`.
- **[med] `references_at` type-checks the whole program per request.** `ide_queries.rs:172-235`. Fix: a tracked per-module reference index, searching only importing modules.
- **[med] Three typed-module queries and two body-checking paths.** `lib.rs:353,376,398`. The IDE uses `full_typed_module_query` while the compiler uses `proc_body_query`, so hovers can disagree with compiler errors, and the "merge missing header decls" step is a fallback. Fix: one body path (`proc_body_query`).
- **[med] Diagnostics are silently located against the wrong file.** `lib.rs:1093-1112` (`locate_diagnostics(fallback_source_id, …)`), and the same in the CLI at `main.rs:760-772`. Fix: carry a `SourceId` in `Diagnostic`, and treat an unresolved path as an invariant violation.
- **[med] The lockfile is written but never read.** `config.rs:356-400`. There is no `--locked` option. `ysa-driver` also declares `serde`/`toml` without using them. Fix: read and verify the lockfile, and add `--locked` for CI.
- **[high] `git clone` argument injection.** `config.rs:288-291` passes an unvalidated URL from any transitive `build.ysa`, so `--upload-pack=…` would be read as a git option. Fix: put `--` before the URL, and reject a leading `-` and `ext::`.
- **[med] A failed checkout poisons the git cache.** `config.rs:283-302`. Fix: clone into a temporary sibling and `rename` it after verifying.
- **[low] Project errors have no source location.** `config.rs:186-268`, where `ProjectError::Config(String)` carries no span. Diamond dependencies are also re-evaluated once per path. Fix: carry the dependency-literal span, and memoise by script path.
- **[low] `dedup_diagnostics` clones strings in the sort key on every comparison.** `lib.rs:619-633`. Use `sort_by` with borrowed comparisons.

### ysa-lsp

- **[high] Diagnostics are recomputed for every open document on each event, synchronously, with no debounce or cancellation.** `lib.rs:139-232`. Fix: debounce, recompute only the changed document and its reverse dependencies, and run off the reader thread so `$/cancelRequest` works.
- **[med] Malformed messages kill the server, and `exit` handling is wrong.** `lib.rs:288-322`, `:71`, `:124`.
  - Invalid JSON or `Content-Length` returns `Err`; it should answer with -32700 and continue.
  - `exit` without `shutdown` returns 0; the spec says 1.
  - Line 124 is unreachable.
  - Requests after `shutdown` are still served.
- **[med] Position mapping is implemented 3× and inconsistently.**
  - Sites: `lib.rs:753-791` (UTF-16), `ide.rs:325`, `SourceLocation::after_prefix` (Unicode-scalar columns), and `compute_line_starts` (`lib.rs:812`, `checks/source.rs:99`).
  - Problems: each call is O(file), which makes semantic tokens and inlay hints quadratic; offsets that are not char boundaries panic; the diagnostic fallback gives wrong columns for non-BMP text.
  - Fix: one tracked `LineIndex` per source, and negotiate `positionEncodings` (prefer UTF-8).
- **[med] URI handling is lossy.** `lib.rs:716-751`.
  - Non-`file://` URIs are returned unchanged as a path.
  - Windows `file:///C:/` becomes `/C:/`.
  - Only `%` and space are encoded.
  - The decoder slices bytes and can panic on multibyte input.
  - Fix: use a proper URI crate and reject unsupported schemes.
- **[med] Feature gaps.**
  - Diagnostics lack `code` (`LocatedDiagnostic` drops `kind`, `ide.rs:53`) and `relatedInformation`.
  - Completion items have no `kind` or `textEdit`.
  - Rename returns `null` instead of an error, has no `prepareRename`, and will edit std files.
  - There is no `documentSymbol`, `workspace/symbol`, `documentHighlight` or `foldingRange`, and sync is full-document only (`lib.rs:330`).
- **[low] `didClose` publishes the closed file's diagnostics and then immediately clears them.** `lib.rs:157-170`.
- **[low] Import-load errors go only to `logMessage`, without a location.** `lib.rs:234-242`. Build-script errors are pinned to `0..0` (`ide_project.rs:197`). Put them on the `@import` span.
- **[low] Text heuristics duplicate the parser.** `call_context_at` (`ide_queries.rs:738`) is a hand-written lexer, and inlay hints check `contains("::")` on source text (`:716`). Use syntax-tree positions.

### ysa-driver

- **[high] The build script and project are resolved 4–6× per command.** Call sites: `main.rs:832`, `build.rs:53`, `build.rs:235`, `object_cache.rs:51`, `native_link.rs:211`, `link_policy.rs:128`. Each creates a fresh DB, re-checks std, and spawns git. Fix: resolve once and pass `&ProjectManifest` through.
- **[high] Build-script diagnostics lose their messages and locations.** `compile.rs:100-101`, `:202-204` convert `NativeBuildError::Diagnostics` into `io::Error`, so the user only sees "3 compiler diagnostic(s)". Fix: return `NativeBuildError` and render it with the standard renderer.
- **[med] There are two pipelines with different semantics.** `compile.rs:22-66` vs `:112-198`. `compile_text` skips source and project checks, so the REPL and tests accept programs that `ysa check` rejects. Fix: share a single function.
- **[med] The default output location is relative to the working directory and named after the file stem.** `build.rs:463-488`, `native_link.rs:49-77`. `a/main.ysa` and `b/main.ysa` overwrite each other, and `build` and `test` disagree on where `out/` goes. Fix: `<project>/out/<target>/<exe name>`.
- **[med] Temp-dir names can collide under concurrency.** `build.rs:504-530` combines pid and nanoseconds with `create_dir_all`. The same pattern has about 127 call sites in tests. Fix: an atomic counter with exclusive `create_dir`, or `tempfile`.
- **[med] The object cache is effectively whole-program and never pruned.** `object_cache.rs:58-103`. The key hashes every source's text, so any edit recompiles std, and the cache also keys per test variant. Fix: a per-module key built from its own text plus the interface hashes of its imports, plus eviction.
- **[high] `CountingAllocator` is the global allocator in the shipped CLI.** `alloc_metrics.rs:37-58`, `apps/ysa-cli/src/main.rs:27`.
  - It overrides only `alloc`/`dealloc`, so every `realloc` becomes alloc+memcpy+free.
  - Each allocation does 2 atomic RMWs.
  - The CLI never reads the metrics, and the statics are wrong under concurrency.
  - Fix: use it only in tests and benches, or at least forward `realloc`/`alloc_zeroed`.
- **[low] Hygiene.**
  - `crates/ysa-driver/src/build_script/` is an empty directory.
  - `tests/misc.rs` (2,598 lines) and `ysa-db/src/tests.rs` (1,839 lines) are grab-bags.
  - The `Required` test trait is copy-pasted 4× or more.
- **[low] Native e2e child executables run without a timeout** (see §8).

### apps/ysa-cli

- **[high] `ysa run` buffers output and disconnects stdin.** `main.rs:375-401`. `.output()` closes stdin and only prints at exit, binary stdout goes through `from_utf8_lossy`, and death by signal becomes exit 1. Fix: `.status()` with inherited stdio, and exit with `128+signo`.
- **[med] `ysa test` compiles each test from scratch, sequentially, with no timeout.** `main.rs:418-493`. Each test re-resolves the project, creates a fresh DB, and runs a full LLVM build and link. Discovery also re-parses files (`:535`) and clones the source per test (`:568`). Fix: one DB per package, one harness executable (or at least shared std objects), parallel runs within the thread limit, and timeouts.
- **[med] Rendering an error recompiles the program.** `main.rs:1188-1194`, `:1217-1225`. There are 3 separate rendering paths that re-read files. Fix: return located diagnostics from the driver.
- **[low] CLI usability problems.**
  - `--bin` with no value says "unknown flag" (`main.rs:806-815`).
  - `check` rejects `--target`/`--profile`.
  - `help` goes to stderr, and there is no `--version`.
  - Extra arguments are silently ignored.
  - `ysa fmt <project>` skips `test_root` and `build.ysa` (`:869`).
  - The duplicate-test error is reported as a `parse_error` (`:598`).
  - `main.rs` is 1,336 lines of hand-written argument parsing; split it into modules.

### editors/vscode

- **[low] Extension gaps.** `src/extension.ts:11-24`.
  - There is no restart when `ysa.server.path` changes.
  - There is no `ysa.trace.server` setting or output channel.
  - The selector is `file`-only, so untitled buffers are unsupported.
  - A missing binary gives a generic error with no hint about `ysa.server.path`.

## 6. Runtimes: `ysa-kernel-gc-runtime`, `ysa-alloc-runtime`, `ysa-runtime`

### ysa-kernel-gc-runtime

- **[high] Store-load (Dekker) race between `enter_managed` and the collector.**
  - Where: `crates/ysa-kernel-gc-runtime/src/lib.rs:1181-1182` vs `784-801`, `1281-1304`.
  - The mutator does `state.store(RUNNING, Release)` then `collecting.load(Acquire)`. The collector does a CAS on `collecting` then `state.load(Acquire)`. Release/Acquire does not stop store-load reordering, which both x86-TSO and AArch64 allow.
  - Effect: both sides can proceed. The kernel write barrier is a no-op, so **live objects can be swept**. This is reachable from every native call, `@gcSpawn`/`@gcJoin` and `@asm`.
  - Fix: `SeqCst` on both sides, or a `fence(SeqCst)`.
- **[med] `ysa_gc_unregister_current_thread` can deadlock.** `lib.rs:437-457` → `1105`. The main thread blocks in `wait_for_collection` while still `RUNNING`. Fix: store `THREAD_FINISHED` and wake first, as the worker path already does (`1407-1412`).
- **[med] Registering the same thread twice silently corrupts the thread list.** `lib.rs:407-435`. The stale record stays `RUNNING` forever, so every collection hangs. The alloc runtime returns early in this case instead (`ffi.rs:69`). Fix: `fail_with` when the TLS is already set.
- **[high, perf] Marking is O(objects × edges), plus one mmap/munmap per object.** `lib.rs:951-969` scans the whole list per edge, `899-927` rescans until nothing changes, and `514-566` maps at least 4 KiB per allocation. Fix: size-class arenas, an address index and a mark stack.
- **[high, perf] Every `current_tls()` on x86_64 is an `arch_prctl(ARCH_GET_FS)` syscall.** `lib.rs:1448-1464`. That covers every root push/pop, every poll, and the registration check, which runs twice per native call. Fix: a self-pointer at `fs:[0]`. Raw std threads (`thread_kernel.ysa:30`, tls=0) then need a sentinel TLS block.
- **[high, perf] Every poll re-walks all root frames.** `lib.rs:719-747`. The snapshot is taken before `collecting` is checked, and polls sit on every loop back-edge and before every native call. Fix: take the snapshot only when parking.
- **[med] The saved register context is dead, and so is most of the asm.** `lib.rs:100-327`. `record.context` is never read, and the `stackmaps.ld` symbols are never read either. Fix: plain `extern "C"` functions; keep only the clone trampoline.
- **[med, perf] `realloc` validates the old pointer with an O(N) scan under the lock.** `lib.rs:586-603`. Vector growth becomes O(N²).
- **[med] 18 `unsafe` blocks have no SAFETY comment.** `lib.rs:548,564,586,603,764,774-775,784,802,816,818,830,835,852,1284,1298,1307,1316`. Fix: add the comments. Better, use `&Runtime` once validated plus a `FutexMutex<T>` wrapper, which removes most raw dereferences.
- **[low/med, perf] The futex lock always makes a wake syscall, and the futexes are shared.** `lib.rs:1075-1090,1418-1441`. Fix: a 3-state lock and `FUTEX_PRIVATE_FLAG`, except for `join_word`.
- **[med] About 30 aborts print one generic message.** `fail()` at `lib.rs:1528`. Fix: a specific `fail_with` message at each site.
- **[med] A hard 4,096-frame root-chain limit aborts deep but legal recursion.** `lib.rs:875`, and the alloc runtime has the same limit (`lib.rs:252`). Fix: detect cycles by checking that frame addresses increase monotonically.
- **[low] Missing checks.** There are no `size_of` asserts for `Runtime`, `ThreadLocal` or `ThreadControl`. `runtime_destroy` ignores a bad handle silently. `gc_alloc_raw` accepts calls from unregistered threads.
- **[low] Magic numbers are duplicated with `std/platform/linux/thread_kernel.ysa`, and errno values are bare literals.**
- **[med] There are no unit tests and no lints, and the crate is rebuilt with raw `rustc` on every native build** (see §8).

### ysa-alloc-runtime

- **[high] The safepoint rendezvous compares against a stale thread count.**
  - Where: `lib.rs:774-821` reads `thread_count` once.
  - Registering a thread mid-wait (`thread_spawn.rs:132-162`) lets the collector **skip a running thread's roots and free reachable objects**.
  - Unregistering the main thread (`ffi.rs:107-124`) doesn't adjust the count, so the collector **waits forever**.
  - Fix: keep the threads and the safepoint state under one mutex, and wait until every record is parked.
- **[med-high, design] The "concurrent" collector holds the FFI exclusion for the whole cycle.** `lib.rs:877-926`, `ffi.rs:463-479`. Every allocation is `.gc_unsafe`, so allocating threads block for the whole cycle. As a result `poll_for_requested_collection` and the realloc `shade_active_edge` are dead code. Fix: pick one model, either true STW or allocate-black during marking.
- **[med, latent] The allocation snapshot is taken before the initial rendezvous.** `lib.rs:880-885`. Only the exclusion gate above prevents a use-after-free. Fix: take the snapshot inside the pause.
- **[high, perf] Hot paths take global mutexes.**
  - The write barrier does a TLS lookup, takes a mutex and clones an `Arc` on **every GC pointer store** (`ffi.rs:344-370`).
  - Each poll allocates a `Vec` and takes 2 mutexes (`ffi.rs:543-589`).
  - A single `gc_alloc_raw` costs about 10 lock acquisitions plus a root walk.
  - Fix: an atomic `marking` fast path, and capture roots only when parking.
- **[med] There are three overlapping allocation indexes.** `allocations` (HashMap), `live_ranges` (BTreeMap) and a per-cycle sorted `AllocationAddressIndex`. Each cycle also clones the whole map and the mark set. Fix: one index keyed by base address.
- **[med, perf] `realloc` does an O(N) scan.** `ffi.rs:293-298`. `live_ranges.get` already gives O(log n).
- **[med] Mutators busy-spin while the background collector holds the lock.** `lib.rs:861-876`. Fix: block on the condvar.
- **[med] A panic in the background worker hangs the program instead of aborting.** `lib.rs:703-742`. Fix: `catch_unwind` → `abort`, or `panic=abort`.
- **[med] The GC trigger ignores heap size, and two of its fields are dead.** `lib.rs:650-662` uses a fixed 4 MiB, which is quadratic with a large live heap. `total_allocated` and `gc_trigger_threshold` are dead. The kernel runtime never auto-triggers, so the two link modes behave differently. Fix: trigger at a multiple of the live bytes.
- **[low/med] Fallbacks for unsupported architectures and a wrong extern declaration.** `ffi.rs:503-518`, `lib.rs:603` (`ysa_gc_collect()` is declared with no arguments). Fix: `compile_error!`, and consistent `cfg` pairs.
- **[low] `ysa_gc_collect_impl` ignores the handle argument.** Also, `runtime_from_handle` has no magic check, and `runtime_destroy` does not check for registered threads.
- **[low] Mutex poisoning is swallowed at 51 sites (`p.into_inner()`).** That is a fallback. Fix: one `lock()` helper that panics with context.
- **[low] The Windows shims share one id counter and use process-global registries.** `windows/thread.rs:7-26`. Consider moving the OS shims out of the allocator crate.
- **[low, tests] Test gaps.** There are no tests for registration during a rendezvous, a running mutator during the concurrent phase, or a worker panic. `tests.rs:44` depends on a 1 s timing, and `tests.rs:229` has an unsafe block with no SAFETY comment.

### Shared between the two GC runtimes

- **[med] Two GC implementations sit behind one ABI, with duplicated code.** The duplicated parts are `RootSlot`/`RootFrame`/`TraceFn`, the root walk (same 4096 limit), `NEXT_PUBLIC_HANDLE`, the asm shims and the errno codes. Their semantics already differ:
  - double registration;
  - handle validation;
  - auto-triggering;
  - STW vs concurrent collection.

  Fix: a shared `no_std` ABI module plus a layout test against the backend's struct shapes (`function_lowerer_roots.rs:114-117`).

### ysa-runtime (MIR interpreter)

- **[med] There is no call-depth or step limit.** `eval.rs:73-200`, `calls.rs:88`. Deep recursion crashes the host process and infinite loops hang the tests. Fix: a depth limit plus a fuel budget, reported as a `RuntimeError` with a span.
- **[low] Frames are not popped on the `?` error paths.** `eval.rs:118-145`.
- **[low/med, perf] Reads clone whole values.** `place.rs:701` clones a whole local per field read, `sequence.rs:47` clones per element, and `RuntimePointer::String` owns a `String`. Fix: project by reference, and use `Arc<str>`.
- **[low] About 30 `RuntimeError::message(.., None, None)` calls have no path or span.** `place.rs`, `sequence.rs`, `state.rs`.
- **[low] Dead code.** `RuntimeConfig` is never used. `ysa-runtime` is a normal dependency of `ysa-cli` but is only used by tests, so it belongs in `[dev-dependencies]`.

## 7. Standard library, docs, examples, language design

### std

- **[high] Raw syscalls and pointer forging are reachable from user code.** The chain `std.ysa` → `pub platform` → `pub linux` exposes `std/platform/linux/signal.ysa:1` (`pub sys`), `syscall_x86_64.ysa:634` (`pub int_to_pointer`) and `memory.ysa:222` (`pub attach`/`view`). Any safe program can forge a `[*]mut u8` or call `munmap`/`fork`. That breaks `reference.md:349-358` and contradicts `io-and-protocols.md:181-184` and TODO. Fix: make these non-`pub`, and stop re-exporting `std.platform.linux`.
- **[high] Hidden allocations break the explicit-allocator rule.** `env.set`/`unset` (`environment.ysa:331`), `dns.resolve_ipv4` (`dns.ysa:49,632`) and `io.sync()` (`io/context.ysa:606`) call `default_allocator()`. Fix: take an `alloc` parameter, and delete the doc exceptions (`std-design.md:85-86`, `process-and-environment.md:11-14`).
- **[high] DNS silently truncates `/etc/hosts` (4 KB) and `resolv.conf` (512 B).** `dns.ysa:50-51,68,153-212`. A name cut at the buffer boundary can match truncated entries, EINTR is treated as "no file", and the code bypasses `std.file`. Fix: read through `std.file` with an allocator, retry on `interrupted`, and return `too_large` instead of truncating.
- **[high] InitAllocator panics after seal, but the reference says operations "fail".** `mem.ysa:131,139,147` vs `reference.md:444-445`. The test never exercises behaviour after seal. Fix: return a failure, or document the panic, and add a test.
- **[high] `Map`/`Set` have no remove, iteration, clear or read-only lookup.** `hash_map.ysa:24-120`. `collections.md:30` claims `clear()` exists, and `get`/`contains` take `^mut self`. Fix: add `remove` (backward-shift delete), an iterator, `clear`, `get_ptr`, and non-mut lookups.
- **[med] The hash table clusters and can return a wrong slot.** `hash_table.ysa:10-31`. It uses `% len` on a power-of-two capacity with no hash mixing, and the tests use an identity hash. If the table is full, `find_slot` returns an occupied, non-matching slot. Fix: a mix plus a mask, `@assert` on full, and add `fnv1a_64`.
- **[med] `Map` and `Set` duplicate each other.** Insert, grow and deinit are copy-pasted, and both store `hash`/`equal` procedure pointers per instance (an indirect call on every probe). Fix: `Set(T) = Map(T, void)` or a shared core, with comptime hash parameters.
- **[med] Method visibility is inconsistent and apparently not enforced on instance calls.** For example `vec.ysa`, `iter.ysa` and `random.ysa` vs `buffer.ysa`. `std/tests/random_hash.ysa` calls a non-`pub` `next_u64()` from another module, and `resolution.rs` only checks static members. Privacy is not a language goal (decision 2026-11-14), so `pub` on methods should either mean something documented or be removed. It should not stay half-applied.
- **[med] The `Text` invariant can be broken, and `Scalars.next` can loop forever.** `text.ysa:8-58`, `text/builder.ysa:65`. On invalid UTF-8 the width is 0, so the cursor never advances. Fix: `@assert(width != 0)` in `next`, and validate in `append_validated_bytes` (or rename it so its contract is explicit). Privacy is not an option (decision 2026-11-14).
- **[med] Future errors round-trip through a hand-written u8 code table.** `io.ysa:19-28,187-244`. 24 variants are mapped both ways by hand, unknown codes silently become `unexpected`, and the separate state fields allow contradictory states. `TaskFuture` already stores `?Error`. Fix: store `?Error`, use a tag for the state, and keep one future type.
- **[med] `std.io` has duplicate API surfaces.** `io.ysa:246-284`: `limit_*` and `buffer_reader`/`buffer_writer` are one-to-one wrappers, and void tasks are methods while value tasks are free functions.
- **[med] `read_all_alloc` silently truncates at the limit and grows from capacity 1.** `io/transfer.ysa:69-86`. Fix: return `limit_exceeded`, and start with a sensible capacity.
- **[med] `process` maps every failure to `launch_failed`, even for `id()`.** `process.ysa:42-199`. Error conventions also differ across modules. Fix: focused error sets per module.
- **[med] The platform file layer mixes typed results with raw `i32` codes.** `platform/file.ysa:59-145`. `getdents64` takes a pointer and a count, and the "neutral" layer hard-codes Linux `O_*`/`AT_*`/`S_IF*` constants.
- **[med] `std.file` exposes Linux internals and uses an `eof: bool` iterator instead of `?Entry`.** `file.ysa:4-45,576-635` (`pub linux_dirent`, `CLOSED_FD`, the magic `19`).
- **[med] HTTP responses allow header injection.** `http/response.ysa:11-44` does not check `reason` or `content_type` for CR/LF. Fix: reject control bytes. Also replace the byte-by-byte `append_literal`.
- **[med] `std.thread` can only join, and `join` creates a GC.** `thread.ysa`, `platform/thread.ysa:22-26`. Users must call the raw `@gcSpawn` with an untyped `^mut u8`. Fix: a typed `spawn(io, T, entry, arg)`.
- **[med] Algorithms and formatting are too thin.**
  - Sort is insertion sort only (O(n²)).
  - `format` only has `append_u64`, `parse` only `u64_decimal`, and `binary` only u32 LE.
  - `Vec` lacks insert/remove/swap_remove/reserve, and `Queue` lacks peek/clear/len.
- **[low] The JSON writer doesn't validate UTF-8.** `json.ysa:4-31`. It also spells `null` and `true` as ASCII codes.
- **[low] Small API inconsistencies.**
  - `mutex_destroy` and `condition_destroy` return different types.
  - Timeouts and backlog are `i32` in some places and `io.Timeout`/`u32` in others.
  - `signal` uses raw Linux `i32` values.
  - `build.ysa` uses camelCase (`pathDependency`, `llvmOptions`) and stringly-typed `Dependency` fields with empty-string sentinels.
- **[low] Clutter.**
  - A placeholder `pub Debug :: struct {}` (`debug.ysa:1`).
  - `buffer` is re-exported from about 6 modules.
  - Several bodies are misformatted (`dns.ysa:9-11`, `process.ysa:18-149`, `file.ysa:686-700`, `io/context.ysa:96-140`).
  - Fix: add `ysa fmt --check std` to CI.

### docs

- **[high] The reference omits core constructs.**
  - Not defined: `string`, struct methods and `@This()`, `tag`, `comptime proc`/`type`, `protocol`, `give` (listed at `:211` but never defined), `not`, the `bAnd`/`bShl`/`bRotL` operators, floats, `_ =`, the two pattern spellings, and valid `main` signatures.
  - The examples disagree on `pub main` vs `main` and on `main(args)`.
- **[high] Builtins have no index.** `@ptrCast`, `@null`, `@This`, `@intCast`, `@truncate`, `@atomicInit`, `@compileError`, `@conforms`, `@extern` and the `Gc` API are undocumented, although AGENTS.md requires that builtins are clearly documented. Fix: a builtins table giving signature, comptime vs runtime, traps and safety notes.
- **[high] The docs contradict themselves on the external-contract boundary.** Compare "FFI is the only boundary" (`reference.md:709`, TODO:13) with `@asm` and `[*]T` described as unchecked (TODO:103-105, `reference.md:955-958`, `memory-and-sequence-types.md:44-45` vs `:72`). Fix: list every unchecked construct in one place.
- **[med] Getting-started has no error-handling example.**

### examples

- **[med] `http_server` teaches incorrect patterns.** It does a single `read` of the request head, treats `incomplete` as fatal, clones string literals, and leaves unused `catch` bindings.
- **[med] `concurrent_data_processor` leaks on error and avoids `defer`.** `processor.ysa:68-70`. No example demonstrates `defer`/`errdefer`.
- **[med] `build_tool` can trap on Windows exit codes.** `tool.ysa:19` does `@intCast(i32, u32)`, and `0xC0000005` traps.
- **[med] `demo.ysa`, `raylib` and `multi_target` are never compiled by any test.** The raylib wrapper passes `string.ptr` to C and relies on literals being NUL-terminated. Fix: compile-only checks, and `[:0]u8` in the wrapper.
- **[low] No examples for protocols, `Map`/`Set`, UTF-8 text, futures and groups, pipes, or `defer`/`errdefer`.**

### Language design

- **[done 2026-11-14] Boolean `and`/`or` operators.** Implemented with defined semantics: `bool` operands only (located error otherwise), left-to-right short-circuit, `and` binds tighter than `or`, and both bind looser than comparisons. Native code, the MIR interpreter and the comptime VM all follow the same rule (documented in `docs/reference.md` under Evaluation order). std was rewritten on 2026-11-15: 54 nested or consecutive guard matches in 18 files now use `and`/`or` (−334 lines). Conditions never mix `and` and `or`, and lines stay at 100 columns or fewer. **Decision:** there will be no `if`/`else`; `match` remains the only way to branch.
- **[high] The "no unsafe mode" claim rests on unchecked escapes.** `[*]T` indexing, `@sliceFromPtr` and `@ptrCast` are all unchecked, and std itself uses `slice.ptr[i]` 41 times to bypass bounds checks. Fix: index slices directly in std, and gate the raw constructs behind a named capability.
- **[med] Resource handles (`File`, `Child`, `TcpStream`) can be copied freely.** A copy keeps the fd, so a double close can close an unrelated reused descriptor. Fix: a non-copyable (affine) marker, or a lint.
- **[med] There is no `noreturn` type.** `exit` and `abort` are typed `void`.
- **[med] The semantics of `@createGC()` are undefined.** The reference doesn't say whether it returns a singleton or a new GC, or what its lifetime is across threads.
- **[low] The `usize` vs `u64` split forces casts for no reason.** `@sizeOf` returns `usize`, while lengths are `u64`.

## 8. Repo hygiene, CI, tooling and tests

### Tracked artifacts

- **[high] Four 41 MB qemu core dumps are tracked in git.** `qemu_sync_wait_*.core` (2 in the repo root, 2 in `crates/ysa-driver/`). They were committed in `3129972 wip`, and `*.core` was added to `.gitignore` only later, which does not affect files that are already tracked. They come from the aarch64 `sync_wait` binary (`crates/ysa-driver/src/tests/std_sync.rs:71`), so they also point to a **real aarch64 crash in the condition-wait test**. Fix: `git rm --cached` all four, investigate the crash, and run test binaries with `current_dir(temp_dir)`.
- **[high] Compiled ELF executables and `.o` files are tracked under `e2e/`.** These are `e2e/cases/gc/basic_alloc{,.o}` (5.9 MB), `e2e/cases/allocator/array_list_method_basic{,.o}` and `e2e/for_range_inclusive_u8_max_once{,.o}`. Fix: `git rm` them, add `*.o` to `.gitignore`, and check why the CLI writes outputs next to the sources.
- **[med] Stray files.**
  - `.codex` is tracked, 0 bytes.
  - `ysa.lock` is tracked even though there is no root `ysa.toml`. The compiler apparently writes a lock file without a manifest, which is unexpected behaviour.
  - `rootfs/bin/` is empty.
  - `scripts/__pycache__/` should not be there.
  - Fix: remove them, and require a manifest before writing a lock file.
- **[low] Missing ignores, and `out/` is 684 MB.** Add `dist/`, `__pycache__/` and `*.o` to `.gitignore`. The driver hard-codes `PathBuf::from("out")` relative to the working directory (`crates/ysa-driver/src/native_link.rs:63-75`). Move generated test artifacts under `target/`.
- **[low] `tools/split_model.py` is dead.** It splits a `model.rs` that no longer exists. Delete it and `tools/`.

### CI and toolchain

- **[med] The Docker image lacks rustfmt, clippy, `aarch64-linux-gnu-gcc`, `qemu-aarch64` and the aarch64 Rust target.** As a result, no single environment can run `test-all-platforms`.
- **[med] `test-all-platforms` skips the e2e corpus, fuzzing and GC stress.** `xtask/src/platforms.rs:19-45`. About 200 e2e cases only run through a manual `xtask e2e`.

### Tests: thread limit and determinism

- **[med] The 10-thread limit can be overridden and is set twice.** `.cargo/config.toml:5` lacks `force = true`, there is no nextest config, and `platforms.rs:24,35` passes `--test-threads=10` again. Fix: `RUST_TEST_THREADS = { value = "10", force = true }` and a `.config/nextest.toml`.
- **[med] About 87 `.output()` calls in the driver tests run native executables with no timeout.** One hang blocks the whole suite. A timeout helper already exists (`xtask/src/e2e.rs:449`). Move it into shared test support and use it everywhere.
- **[low] e2e discovery silently skips misnamed or orphaned cases.** `xtask/src/e2e.rs:146-165`. Make an orphaned case an error, and move helper modules into `_support/`.

### Cargo profiles and build speed

- **[med] No cargo profiles are tuned, and `target/` is 21 GB.** Suggested settings:
  - `[profile.dev] debug = "line-tables-only"`
  - `[profile.dev.package."*"] opt-level = 1, debug = false`
  - `[profile.release] lto = "thin", codegen-units = 1`
  - lld or mold as the linker in `.cargo/config.toml`
- **[low] `warnings = "deny"` in the manifest breaks local iteration and toolchain bumps.** Set it to `warn` in the manifest and pass `-D warnings` in CI.

### Dependencies

- **[low] Duplicate versions.** `syn` 2 and 3 both appear (3 comes only from `inkwell_internals`), and so do `hashbrown` 0.15 and 0.16. Add `cargo-deny` or `cargo tree -d` to CI. inkwell 0.11.0 on crates.io supports LLVM 23 but predates the `DbgRecord` fix and the `TargetData` → `DataLayout` API the backend uses, so the workspace pins inkwell git `52c6aea`. Move to crates.io at the next release.
- **[low] Inkwell has no global-alias API.** `module_setup.rs` `define_export_aliases` still calls `LLVMAddAlias2`/`LLVMSetLinkage`/`LLVMSetVisibility` through raw `llvm_sys`. Upstream a `GlobalAlias` wrapper (`Module::add_alias`, alias linkage/visibility) and drop the unsafe block.
- **[low] `fuzz/Cargo.lock` has drifted from the workspace, and `fuzz/` has no lints and is never built.**

### Fuzzing

- **[med] There are two overlapping front-end fuzzers, and the corpus is never replayed.** `fuzz/fuzz_targets/{parser,typechecker}.rs` overlap with `xtask/src/fuzz.rs`. `fuzz/corpus/*` contains regression inputs (for example `qualified-alias-no-progress.ysa`, which looks like a hang) that nothing replays, and there are no per-input timeouts.
- **[med] Most compiler stages are not fuzzed.** Missing are formatter idempotence, multi-module `ysa-db` and the program graph, the comptime VM, a MIR optimize-vs-interpreter differential, and LSP edit sequences. `fuzz-mir` mutates a single seed with about 5 mutations.
- **[low] The xtask fuzzer's token table has drifted from the lexer.** It is missing `if`, `comptime`, `errdefer`, `test`, `pub`, `union`, `not`, `true`/`false`, the `bAnd`/`bShl` operators, `+%`, `*|` and `/.`. Export the keyword table from `ysa-syntax`.

### Kernel GC runtime (excluded from the workspace)

- **[high] `ysa-kernel-gc-runtime` is built by a raw `rustc` call at user compile time, from the build machine's checkout path.** `crates/ysa-driver/src/native_link.rs:387-441,459` locates it through `env!("CARGO_MANIFEST_DIR")`.
  - It gets no clippy and no lints, and it has 142 `unsafe` uses but only 63 SAFETY comments.
  - It has zero tests.
  - The release bundle doesn't ship it, so released `--nolibc` GC builds point at a path that doesn't exist.
  - Fix: prebuild per-target staticlibs in xtask, ship them in `lib/`, and lint and test the crate in CI.
- **[med] There are three ways to locate and ship `std`, one of which is a fallback chain.** These are `crates/ysa-sema/src/builtins.rs:113-130` (`YSA_STD_ROOT`, then a `std/` beside the exe, then a compile-time path), `apps/ysa-cli/build.rs:6-21` (copies outside `OUT_DIR`) and `xtask/src/release.rs:193`. Fix: one resolution rule and one copy step.

### xtask, scripts and benchmarks

- **[med] An unknown xtask subcommand exits 0.** `xtask/src/main.rs:41-44`. A typo in CI passes. Return `Err`.
- **[med] `scripts/native-matrix.py` duplicates xtask and driver logic.** It covers timeouts, the Wine runner and path mapping, the Wine env vars and the target lists, and it adds a Python dependency. Port it to `xtask native-matrix`, and consider porting `arm-qemu-test.sh` too.
- **[med] The benchmark's "incremental check" is a no-op re-check.** `xtask/src/benchmarks.rs:71-88`. Its temporary target directory (several GB) also leaks on error, and wall-clock time is a single cold sample. Fix: touch a leaf crate between runs, clean up with a drop guard, and take a median of N.
- **[med] A prototype second type-identity implementation lives in a bench.** `crates/ysa-sema/benches/structural/mod.rs`. Its own asserts (`:19`) show that `AggregateType`'s `PartialEq` is **non-transitive**, so it is inconsistent with `Hash` as a map key, which is a real sema bug. Either land structural identity or delete the prototype.
- **[low] The bench harness is copy-pasted 6×, and the `[[bench]]` manifest entries point at bench files that are still untracked.** Commit the manifests together with the bench files.
- **[low] There are three copies of `repo_root` in xtask.** They are in `support.rs:20` (panics), `benchmarks.rs:287` and `release.rs:92`. Keep one. `release.rs:208` also has an unused `_version` parameter.

