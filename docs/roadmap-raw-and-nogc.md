# Roadmap: Manual Memory and Raw Capability

This roadmap describes how YSA reaches C/Zig-grade low-level power without
introducing undefined behavior. It is organized into four workstreams with a
milestone ordering. The [language reference](reference.md) remains the
authority on current behavior; nothing here changes the language contract
until the corresponding work lands.

Two constraints from the project guidelines shape every item:

- No undefined behavior, ever. A raw operation is either statically checked,
  defined to trap, or governed by an explicit external contract (assembly,
  FFI). Missing validation is a compiler defect.
- No fallbacks or parallel implementations. When a raw path exists, it becomes
  the single implementation for that feature.

## Workstream A — Manual memory as a first-class path

Goal: a complete, documented program can run with the GC runtime unlinked and
provable zero collections, with all standard collections participating.

Current state: allocation is always explicit through allocator values
(`.c_alloc`, `.arena_alloc`, `.stack` policies plus the GC allocator; see
[memory-and-sequence-types.md](memory-and-sequence-types.md)). Standard
collections such as `std.vec` and `std.hash_map` already take an `Allocator`
in their constructors. Kernel-direct builds already link mmap-backed non-GC
allocator symbols (`ysa_kernel_*`) emitted from the backend, so non-GC
executables need no runtime archive.

### A1. Audit silent GC assumptions

Catalog every place that assumes GC storage is reachable or that a safepoint
may occur:

- Backend: confirm statepoints and stack maps are only emitted when a GC
  allocator is reachable in the call graph, and define what happens when they
  are absent (today they may still be emitted into executables that never
  allocate from GC).
- Runtime crates: `ysa-alloc-runtime` (hosted) and `ysa-kernel-gc-runtime`
  must remain fully optional link-time dependencies of any non-GC executable.
- Standard library: find modules that construct GC allocators internally
  (for example DNS and environment snapshots) and convert them to take an
  `Allocator` parameter with the caller's policy.

Deliverable: an audit note in this document listing each finding and its
resolution.

### A2. Close stdlib allocator gaps

- Every public collection and I/O module accepts an allocator (or allocator
  policy context) end to end; no module constructs a GC allocator implicitly.
- Verify per-policy restrictions are enforced with located diagnostics:
  `.arena_alloc` and `.stack` do not support per-allocation reallocation;
  `.stack` references cannot appear in struct fields, parameters, or returns.

### A3. Zero-GC milestone

A full example application (the `file_indexer` family is the natural
candidate) builds and runs with:

- the GC runtime unlinked, verified at link time;
- the interpreter, native x86_64, and native AArch64 all agreeing;
- an executable assertion that collection counts are zero where the runtime
  exposes them.

This becomes a permanent `e2e` case so the path cannot silently regress.

### A4. Self-referential and intrusive data

Linked lists, trees with parent pointers, and graphs are the classic manual
memory workloads. Evaluate, in order:

1. Whether current lifetime inference already admits arena-based intrusive
   structures (arena outlives all interior pointers by construction).
2. Whether any construct requires a compiler change (for example, a node
   struct holding an optional pointer to its own arena allocation).

Document the working patterns in the memory guide; only extend the compiler
where a pattern is sound but rejected, and record each such case with its
diagnostic as a work item.

## Workstream B — Opt-in raw capability

Goal: a narrow, documented boundary where callers can perform operations the
safe core cannot prove, with every operation having defined behavior. This is
not C-style `unsafe`; it is an explicit external-contract layer consistent
with how assembly and FFI already work (`docs/reference.md`: "Inline-assembly-
written locals may now escape their frame: assembly is the documented
external-contract boundary").

Design principles:

- Each raw operation is a builtin with a source-level contract: inputs it
  requires, what it traps on, and what the caller must prove.
- Each raw operation site carries a located justification in source (a
  required attribute or documented call convention) so audits and diagnostics
  can always point at who authorized the operation.
- Raw builtins are the single implementation for their capability. They do
  not grow a parallel checked variant that silently falls back.

Candidate operations, each currently forced through awkward workarounds:

- Integer-to-pointer minting at syscall and FFI boundaries. This directly
  unblocks the standing TODO item: the public virtual-memory mapping owner is
  blocked on "a representation that callers cannot forge." A raw mint builtin
  with a proof obligation (for example, pointer plus length produced only by
  a validated kernel result) gives the mapping owner its representation.
- Unaligned loads and stores over raw byte ranges.
- Reinterpreting raw bytes as a value of a fixed-size type (typed views over
  network and file buffers), which today is reimplemented per module in
  `std/binary.ysa` and `std/parse.ysa`.
- Explicit `noreturn` divergence and unconditional trap, so platform code
  does not need sentinel returns.

Each candidate needs: a reference.md contract section, a diagnostic for
missing justification, semantic validation, MIR representation, interpreter
support, and both native backends — the full seven-layer coverage rule.

## Workstream C — Performance enablers

Falls out of A and B; not a separate optimization effort.

- Strip statepoints, stack maps, and GC call edges from executables where the
  A3 analysis proves no GC allocation is reachable. Benchmarks compare before
  and after.
- Feed the midend (`crates/ysa-midend`) the raw-capability provenance facts
  from B: a pointer minted by a validated kernel result has known provenance,
  which the backend can pass to LLVM as stronger assumptions than conservative
  defaults.
- Add benchmark comparisons against equivalent C and Zig programs to the
  existing `xtask benchmark` harness with budgets, so regressions are visible.

## Workstream D — Sequencing and rollout

1. **A1 audit** — read-only; produces findings, no language change.
2. **A2 + A3** — stdlib parameterization and the zero-GC milestone; the
   largest concrete user-visible win and it exercises everything B needs.
3. **B design** — one candidate at a time, contract-first: write the
   reference.md section, then implement with full coverage. Start with
   pointer minting since it unblocks the mapping-owner TODO item.
4. **A4 and C** — interleave: intrusive-data patterns inform which midend
   facts matter most.

Every milestone lands with the standing release gate (`TODO.md`) and the
seven-layer coverage rule (parser, diagnostic, semantic, MIR, interpreter,
native x86_64, native AArch64).

## Open design questions

- What source syntax marks a raw operation's justification (attribute,
  required comment, or call-shape convention)? Must be greppable and located.
- Does the mapping owner become the first standard type whose constructor is
  only callable from raw-mint sites?
- Should `.stack` and `.arena_alloc` policy restrictions (no realloc, no
  escaping) be relaxed once raw builtins exist, or do policies stay strict
  and raw bypasses them explicitly?
- How do interpreter and native execution agree on trapping semantics for
  each raw operation, so the e2e corpus can diff them like everything else?
