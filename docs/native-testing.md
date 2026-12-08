# Native runtime tests

The shared runtime matrix tests `x86_64-linux` and `x86_64-windows` in debug and release builds.
It covers files, directories, sockets, polling, futures, manual storage, and GC.
Process tests cover a 128 KiB stdin transfer, separate output capture, EOF, broken pipes, polling, and termination.
File tests cover positioned transfers, cursor preservation, resizing, and handle duplication.
Socket tests cover half-close and boolean options. Randomness tests check buffer boundaries.
GC tests retain live roots across C calls, condition waits, and blocking socket reads.
The matrix also runs the Rust allocator runtime tests for each target and profile.

The matrix is the `xtask native-matrix` command. It builds the fixtures in
process through the driver, so it needs no separately built `ysa` executable.

## CI gate

`cargo run -p xtask -- ci` is the single gate the GitHub workflow
(`.github/workflows/ci.yml`) runs. It stops at the first failing step and names it:

1. `cargo fmt --all --check`
2. `ysa fmt` check: every `.ysa` file in `std`, `examples`, `tests/native`, and
   `crates` is already formatted
3. `cargo clippy --workspace --all-targets --locked -- -D warnings`
4. `cargo test --workspace --locked --no-fail-fast`
5. `xtask e2e` on the host target
6. `ysa test` on every file in `std/tests`
7. the native matrix for the host target only (`xtask native-matrix --target
   x86_64-linux` on Linux); it fails on hosts other than x86_64 Linux or Windows
8. `xtask fuzz-front-end` and `xtask fuzz-mir` with fixed seeds and small iteration counts
9. `xtask fuzz-corpus`: every file under `fuzz/corpus/` through the front end, one
   process per input with a 10-second timeout
10. clippy (`-D warnings`) and a build of `crates/ysa-kernel-gc-runtime` through its own manifest

The manifest sets `warnings = "warn"` so local builds are not blocked; the gate
enforces `-D warnings` through clippy. The gate does not build the Windows side
of the matrix, which needs MinGW and Wine; run `xtask native-matrix` for it.

## Host linker

`.cargo/config.toml` links `x86_64-unknown-linux-gnu` builds with `clang -fuse-ld=lld`.
Install `clang` and `lld` (both part of LLVM 23) on Linux hosts.

## Docker

The image pins the Arch base digest and the package archive date. Its Rust version
comes from `rust-toolchain.toml`, the single toolchain pin for the repository.
It installs LLVM 23, lld, MinGW, and Wine inside the container.

Build the image from the repository root:

```sh
docker build -t ysa-native-tests \
  --build-arg RUST_TOOLCHAIN="$(sed -n 's/^channel = "\(.*\)"$/\1/p' rust-toolchain.toml)" \
  ci/native
mkdir -p target/native-container
```

Run the matrix:

```sh
docker run --rm --cpus=10 \
  --user "$(id -u):$(id -g)" \
  --volume "$PWD:/workspace" \
  --volume "$PWD/target/native-container:/workspace/target" \
  --workdir /workspace \
  --env HOME=/tmp --env CARGO_HOME=/tmp/cargo \
  ysa-native-tests cargo run --locked -p xtask -- native-matrix
```

Cargo builds and runtime tests use at most 10 threads each.
Test programs run in a temporary working directory that is removed afterwards.
Exported executables and `manifest.json` remain in `target/native-matrix`
(`target/native-container/native-matrix` on the host for the Docker run).
Each test process has a 60-second timeout.

## Installed toolchains

With LLVM 23, MinGW, Wine, and both Rust targets installed, run:

```sh
cargo run --locked -p xtask -- native-matrix
```

Use `--target x86_64-linux` or `--target x86_64-windows` to select one target.
Use `--build-only` to export artifacts without running them, or `--run-only` to
run artifacts exported earlier.
Use `--output PATH` to change the artifact directory.

Windows executables run through `wine` on Linux. The process I/O fixture receives
its own path as an argument, mapped to Wine's `Z:` drive.

## Native Windows

Export the artifacts on Linux with `--build-only`, then copy `manifest.json` and its
`x86_64-windows` directory to Windows, keeping their relative paths.

xtask does not build on Windows yet: it links the compiler and LLVM 23, and the
release bundler uses Unix file permissions. On Windows, run each `x86_64-windows`
entry of `manifest.json` from an empty working directory, passing the entry's `args`.
`process_io` also takes the absolute path of its own executable as its last argument.
Set `YSA_REQUIRE_DIRECTORY_RENAME=1` and give each process at most 60 seconds.
On Linux, this command runs the same entries through Wine:

```text
cargo run --locked -p xtask -- native-matrix --run-only --target x86_64-windows --output PATH
```

The directory rename test requires successful handle resolution on native Windows.
Under Wine, the test permits an explicit `unsupported` result for a stale directory path.
Both environments reject operations that redirect to a replacement directory.

The GitHub workflow does not run this matrix.
Run the native Windows step manually after a Linux build.
