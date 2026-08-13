# YSA Active Milestone: Pre-1.0 Release Validation

The language, compiler, standard-library foundations, supported applications,
IDE query layer, LSP, and compiler bundle assembly are implemented.

The [language reference](docs/reference.md) defines the language. The
[compiler architecture](docs/compiler-architecture.md) describes the pipeline.
The [getting started guide](docs/getting-started.md) describes the supported
project and release workflow.

## Active Work

- Run the full release gate on native Linux x86_64 and AArch64 runners.
- Build each compiler bundle on its matching native runner.
- Publish both bundles only after they pass the same release gate.
- Convert each fuzzing panic into a located error and a regression seed.

The release gate includes the workspace tests, end-to-end corpus, sanitizers,
benchmark budgets, front-end fuzzing, MIR fuzzing, and threaded-GC stress.
QEMU remains a supplemental development runner.

## Required Coverage

Each applicable change requires parser, diagnostic, semantic, MIR, interpreter,
native x86_64, and native AArch64 coverage.

Each corrected compiler panic requires a small regression and deterministic
fuzz seed. Each public standard-library API requires documentation and an
executable example.

## Acceptance Gate

Both native architectures must pass the same release gate. The four supported
applications must use only documented public APIs.

Each compiler bundle must reproduce its dependency inputs and use its included
standard library. Each published archive must have a matching SHA-256 checksum.
