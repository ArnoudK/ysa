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
their release policy requires downstream resolution.

## Cross-build and release

Build both supported Linux targets with the LLVM backend. A cross linker and
the target runtime must be installed for AArch64:

```text
ysa build --target x86_64-linux --profile release -o build/hello-x86_64
ysa build --target aarch64-linux --profile release -o build/hello-aarch64
```

Run target binaries on native machines for release validation. A project can
configure an explicit runner for development and CI. QEMU is supplemental and
does not replace the native AArch64 release gate. Release the binaries together
with `ysa.lock`, generated API documentation, compiler/runtime version details,
and checksums.

Compiler maintainers create installable bundles on the matching native runner.
First, all conformance, sanitizer, documentation, application, and GC stress
gates must pass.

```text
cargo run -p xtask -- release-bundle --target x86_64-linux
cargo run -p xtask -- release-bundle --target aarch64-linux
```

The command makes sure that
[`release/toolchain.toml`](../release/toolchain.toml) matches the host tools.
It builds with the locked dependency graph and includes the pinned LLVM shared
library, standard library, and documentation. It normalizes archive metadata
and writes a SHA-256 sidecar. Then it makes sure that the checksum is correct.

The command extracts the archive in isolation and compiles a standard-library
import. The isolated process does not inherit YSA or LLVM paths. The launcher
sets a bundle-relative `YSA_STD_ROOT`. It prefixes `LD_LIBRARY_PATH` with the
bundle library directory. Tagged CI publishes after both native architectures
produce their gated bundle.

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
