# YSA guidelines

## General guidelines

These are for both the language and the compiler.

Never create unexpected behavior, it's better to panic (with a message) or give a clear error message than to have undefined behavior or unexpected behavior. We want to have a clear and consistent behavior for the language and compiler.

## Language design for ysa

The language should be simple with no unclear behavior.
The only exceptions are built-in functions these start with `@` and should be clearly documented.

### Settled design decisions

These are decided. Do not propose changing them in reviews or suggestions.
The reference (`docs/reference.md`) is the normative text for each.

- **`match` is the only branching construct.** There is no `if`/`else`; `if` only appears as a match-arm guard. (Reference: Matching.)
- **`and` / `or` have defined semantics:** `bool` operands only, left-to-right short-circuit evaluation, `and` binds tighter than `or`, both looser than comparisons. (Reference: Evaluation order.)
- **No field privacy.** Struct fields are always accessible. `pub` only selects module exports and is not a safety boundary; keep invariants with types, constructors, and `@assert`. (Reference: Source, declarations, and modules.)
- **Imports are unrestricted.** Any file may import any `.ysa` path, including std or package internals. Do not flag import reach or propose package confinement. (Reference: Source, declarations, and modules.)

### Compiler behavior

We should always give a source location for any error or warning. We also want the compiler have a LSP built-in, so we should have enough information in the compiler to be able to give good error messages and warnings. We want to be able to give suggestions for how to fix errors and warnings.

## Rust and compiler

We want the compiler to be fully modular and extensible we focus on future proofing the language and compiler. We want to be able to add new features without breaking old code and without having to rewrite the entire compiler.

We never want to have legacy or backwards compatibility in the code. We are still version 0 so we can break the language and compiler as much as we want. We want to be able to iterate quickly and add new features without having to worry about breaking old code. Instead remove legacy and backwards code, focus on one clean implementation.

There should never be fallbacks or multiple implementations of the same feature. We want to have one clean implementation of each feature and we want to remove any old or legacy code that is no longer needed. Fallbacks means code is wrong and did not resolve the issue, never have fallbacks, instead fix the issue and remove the old code. We want to have a clean and maintainable codebase.

### Rust best practices

We want the compiler to be fast and efficient.
We want to avoid unnecessary allocations and copying in hot paths.
Keep in mind that we want to have multi-threading support in the future, so we should avoid global state and mutable static variables.

Avoid `unsafe` there should only be shims for the runtime and FFI, there should be an explanation in the comments WHY we need to use it.
We want to use `Result` and `Option` for error handling, and we want to avoid using `unwrap` and `expect` in the code. We want to handle errors gracefully and provide good error messages.

### Testing

Make sure to limit the cores 10 threads.
Make sure that tests are deterministic.
Test should have a clear purpose.

The tests should be fast and not take too long to run. We want to have a fast feedback loop for the tests, so we can quickly catch any issues that arise. We want to have a good test coverage for the language and compiler, so we can catch any issues that arise.

We do not want to tests removals or legacy crap. Remove old test that have little or no value. We want to have a clean and maintainable test suite.
