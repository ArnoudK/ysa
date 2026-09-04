# Getting Started

This is the supported project workflow for Linux x86_64 and AArch64. Build and
install the compiler from a pinned source checkout:

```text
cargo install --path apps/ysa-cli
ysa init hello
cd hello
ysa check
ysa run
```

`ysa init` creates `ysa.toml` and `src/main.ysa`. Development builds are the
default and retain source locations and debug information. Format and test the
whole package before publishing an artifact:

```text
ysa fmt --check
ysa test
ysa doc -o build/docs
ysa build --profile dev -o build/hello-debug
```

## Add a dependency

Dependencies are explicit manifest entries. Add a local package that exposes a
`[library]` target:

```toml
[dependencies.math]
path = "../math"
```

Or pin a Git dependency to a full commit identifier:

```toml
[dependencies.codec]
git = "https://example.com/codec.git"
rev = "0123456789abcdef0123456789abcdef01234567"
```

Import the dependency explicitly in source:

```ysa
math :: @import("math")
```

`ysa check`, `ysa build`, and `ysa run` resolve the graph and reproduce
`ysa.lock`. Commit the lockfile with applications. Libraries can omit it when
downstream projects select dependency revisions.

## Cross-build

Build both supported Linux targets with the LLVM backend. A cross linker and
the target runtime must be installed for AArch64:

```text
ysa build --target x86_64-linux --profile release -o build/hello-x86_64
ysa build --target aarch64-linux --profile release -o build/hello-aarch64
```

Run target binaries on native machines. A project can configure an explicit
runner for development and CI. QEMU is a supplemental AArch64 runner.

Native libraries belong in source through `@link`, `@systemLibrary`,
`@objectFile`, or `@libraryFile`. The manifest intentionally has no raw linker,
sysroot, or search-path escape hatch. See
[Projects and Packages](projects-and-packages.md) and
[Native Linking](native-linking.md) for the complete reference.

## Standard library guides

- [IO and protocols](io-and-protocols.md)
- [Collections, bytes, and text](collections.md)
- [Networking](networking.md)
- [HTTP](http.md)
- [Processes and environment](process-and-environment.md)
- [Supported applications](applications.md)
