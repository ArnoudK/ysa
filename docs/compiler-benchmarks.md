# Compiler benchmarks

The compiler benchmarks measure optimizer scaling, liveness, parsing, query reuse, and compile-time execution.
They use deterministic inputs and require no benchmark dependencies.

## Run the benchmarks

Run each command separately from the repository root:

```sh
cargo bench -p ysa-midend --bench optimize -j 10
cargo bench -p ysa-syntax --bench parse -j 10
cargo bench -p xtask --bench architecture -j 10
cargo bench -p xtask --bench generics -j 10
cargo bench -p ysa-sema --bench comptime -j 10
cargo bench -p ysa-sema --bench specialization -j 10
cargo run -p xtask -j 10 -- benchmark --quick --no-check
```

The Cargo benchmarks report the median of nine samples.
Each output states its time unit.
The optimizer benchmark excludes input construction and cloning from its measurements.
It includes MIR validation, optimization, and destruction of the result.
The liveness and parser benchmarks include destruction of their results.

The optimizer workloads contain chains of 100, 1,000, and 5,000 locals.
The dead chains have no observable result.
The live chains return their final local.
The parser workloads contain 100, 1,000, and 5,000 procedures with arithmetic and comparison operators.

The quick `xtask` benchmark measures compilation and LSP operations on `examples/file_indexer/main.ysa`.
Without `--quick`, it also measures clean and incremental Cargo checks.
Without `--no-check`, it enforces `xtask/benchmark-budgets.toml`.

## Local refactor measurements

Measurements from 2026-10-16 used Linux x86-64, a Ryzen 9 5900X, and Rust 1.97.1.
The Cargo microbenchmarks use optimized builds and one thread.
Builds use at most 10 jobs.

| Workload | Before | After | Ratio |
| --- | ---: | ---: | ---: |
| Dead chain, 1,000 locals | 1,969 µs | 119 µs | 16.5× |
| Dead chain, 5,000 locals | 59,804 µs | 611 µs | 97.9× |
| Live chain, 5,000 locals | 2,059 µs | 1,168 µs | 1.8× |
| Liveness, 5,000 locals | 9,277 µs | 134 µs | 69.2× |

The liveness comparison isolates the storage change after the shared visitor refactor.
Packed snapshots use 3,160,632 bytes for this workload, compared with 25,005,000 bytes for byte snapshots.
One allocation holds all statement and terminator snapshots.

An interleaved comparison of the original and current parser measured 6.71 ms and 6.65 ms for 5,000 procedures.
This difference does not establish a parser throughput improvement.
The quick compilation sample measured 500 ms before and 505 ms after.
These measurements establish no overall compilation speedup from that earlier refactor.

The existing allocation budgets fail before and after this refactor.
The baseline uses 990,922 allocations and 295,308,483 allocated bytes.
The result uses 990,870 allocations and 295,156,152 allocated bytes.
The stored limits remain 400,000 allocations and 125,000,000 allocated bytes.

Timings depend on the host and system load.
The microbenchmarks report measurements without timing thresholds.

## Architecture workloads

The `architecture` benchmark measures source-to-optimized-MIR queries, without LLVM or native compilation.
Its inputs contain 32 aggregate declarations and a reachable chain of 32, 128, or 512 procedures.
A separate case contains 128 procedures with 32 statements each.
Database construction occurs outside the measurement.
Cold queries include parsing and semantic analysis.
Warm parse and MIR queries each run 100 times per sample.
The body-edit case changes one literal without changing source lengths.
This preserves unrelated source spans and measures reuse after a body-only change.
Allocation counts and allocated bytes cover the measured operation, rather than retained memory.

The shared-context change builds declaration and aggregate tables once per module revision.
Shared ownership removes syntax, analyzed-body, and final-MIR copies at query boundaries.
These changes combine with procedure-input queries to preserve unchanged semantic bodies after edits.

| Workload | Before architecture changes | After architecture changes |
| --- | ---: | ---: |
| Cold MIR, 512 small procedures | 194.99 ms | 19.17 ms |
| Allocated bytes, same query | 1,688.25 MB | 106.28 MB |
| Body edit, same module | 192.38 ms | 16.14 ms |
| Cached parse, same module | 190.68 µs | 0.03 µs |
| Cached MIR, same module | 374.40 µs | 0.12 µs |
| Cold MIR, 128 procedures with 32 statements | 36.05 ms | 19.10 ms |
| Body edit, same module | 41.33 ms | 11.95 ms |

Cached reads allocate zero bytes after the changes.
These workloads establish query-level improvements; they do not measure native compilation or arbitrary editor edits.

A later quick native-compilation sample measured 469 ms, 853,777 allocations, and 256,313,312 allocated bytes.
The earlier quick sample measured 505 ms after the local optimizer and lexer refactor.
These single samples do not establish a reliable native-compilation speedup.
The architecture changes reduce measured allocations, but the stored allocation budgets still fail.

Five interleaved runs of saved executables isolate tracked procedure lowering after those changes:

| 128 procedures, 32 statements each | Without MIR cache | With MIR cache |
| --- | ---: | ---: |
| Cold MIR query | 18.31 ms | 19.10 ms |
| Body edit | 14.34 ms | 11.95 ms |
| Allocated bytes during body edit | 69.57 MB | 43.84 MB |

The cache adds cold-query overhead.
For 512 tiny procedures, cold queries measured 17.62 ms without the cache and 19.17 ms with it.
Body edits measured 15.66 ms without the cache and 16.14 ms with it.
The larger-body case improves edit latency by 17% and reduces allocated bytes by 37%.
Whole-module validation, optimization, and source attachment still run after a body edit.

## Compile-time lowering

The `comptime` benchmark measures helpers with 1, 32, and 128 statements.
Each helper runs zero, one, or 1,000 times per environment.
Parsing and declaration collection occur outside the measurement.
Environment creation, execution, and destruction occur inside it.
The benchmark checks the returned sum.

Five interleaved runs of saved executables produced these medians for 1,000 calls:

| Helper body | Repeated lowering | Shared lowering | Ratio |
| --- | ---: | ---: | ---: |
| 1 statement | 2,430 µs | 2,061 µs | 1.18× |
| 32 statements | 16,490 µs | 10,125 µs | 1.63× |
| 128 statements | 61,028 µs | 33,995 µs | 1.80× |

Unused helpers measured 2–3 µs in both versions.
Single calls measured 5, 20, and 66 µs in both versions.
These results support lazy body lowering within each immutable compile-time environment.

## Structural identity and type interning

The `specialization` benchmark compares string keys with strict structural keys in hash sets.
Both cases include key construction, hashing, equality, and destruction.
Inputs exist before the measurement.
The structural implementation is a benchmark prototype; production identities still use the current representation.

| 5,000 specialization keys | String keys | Structural keys |
| --- | ---: | ---: |
| Primitive type | 181 µs | 118 µs |
| Distinct nominal array types | 1,541 µs | 1,461 µs |
| Pointer type, depth 32 | 11,849 µs | 1,580 µs |
| Procedure type with 16 nested parameters | 42,403 µs | 7,399 µs |

The `generics` benchmark measures complete MIR queries for 32 or 128 distinct specializations.
Each argument is a nominal type, optionally nested in four compile-time `Wrap` factories.
It checks that compilation succeeds.
A temporary instrumented source copy measured time inside `specialization_key_from_type_args`, including its recursive formatting calls.
The instrumentation does not remain in production code.

| Specializations | Factory depth | MIR query | Key construction | Share of total |
| --- | ---: | ---: | ---: | ---: |
| 32 | 0 | 15.74 ms | 18.00 µs | 0.115% |
| 32 | 4 | 52.67 ms | 19.55 µs | 0.037% |
| 128 | 0 | 410.50 ms | 78.49 µs | 0.019% |
| 128 | 4 | 999.29 ms | 98.43 µs | 0.010% |

These measurements do not justify a compiler-wide identity migration for performance.
The generic workload still scales poorly, but specialization-key formatting does not explain that cost.
Generated-declaration processing needs separate profiling before another architectural change.

The type-interning cases compare current shared `Type` clones with structural lookup and numeric-ID copies.
Numeric-ID copies measure only the cost after every caller already carries an ID.
They exclude the cost to intern incoming types.
Nested type nodes and procedure parameter lists already use shared storage.
Semantic aggregate equality also permits unresolved-to-resolved compatibility and cannot serve as a hash-key equality relation.
A production interner needs strict identity and explicit resolution boundaries.

| Operation, 100,000 repetitions of a complex procedure type | Time |
| --- | ---: |
| Shared type clone and drop | 1.63 ms |
| Structural interning lookup, including incoming type clone | 150.28 ms |
| Structural lookup with a prebuilt key | 147.81 ms |
| Copy an existing numeric type ID | 0.042 ms |

Repeated conversion at existing type boundaries costs more than current shared clones in this workload.
The numeric-ID result alone does not justify an interner migration.
