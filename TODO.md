# YSA Alpha Milestone

YSA 0.1.0 meets the alpha acceptance gate for Linux on x86_64 and AArch64.
Version 0 can still make breaking source and ABI changes.

The [language reference](docs/reference.md) defines the language. The
[compiler architecture](docs/compiler-architecture.md) describes the pipeline.
The [getting started guide](docs/getting-started.md) describes the supported
project workflow.

## Completed Work

- FFI is the only boundary that can depend on an external safety contract.
- Invalid lifetimes, bounds, alignment, provenance, and atomic operations are
  rejected or trapped.
- C FFI remains explicit. A checked Fil-C ABI is not part of this release.
- All four supported applications run through the example test suite.
- Invalid source and malformed MIR are covered by located diagnostics,
  regressions, and deterministic fuzzing. Remaining panics enforce internal or
  runtime invariants and include explicit messages.

## Required Coverage

Each applicable change continues to require parser, diagnostic, semantic, MIR,
interpreter, native x86_64, and native AArch64 coverage.

Each corrected compiler panic requires a small regression and deterministic
fuzz seed. Each public standard-library API requires documentation and an
executable example.

## Release Gate

Run these commands before an alpha release:

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p xtask -- test-all-platforms
cargo run -p xtask -- e2e-matrix --target x86_64-linux --target aarch64-linux --release
cargo run -p xtask -- fuzz-front-end
cargo run -p xtask -- fuzz-mir
cargo run -p xtask -- gc-stress --target x86_64-linux
cargo run -p xtask -- gc-stress --target aarch64-linux
cargo run -p xtask -- benchmark
```

Build each release bundle with the versions in `release/toolchain.toml`. The
bundle command verifies its checksum, compiler, LSP, and bundled standard
library in an isolated directory.
