# Native runtime tests

The shared runtime matrix tests Linux and Windows in debug and release builds.
It covers files, directories, sockets, polling, futures, arena allocation, and GC.
Process tests cover a 128 KiB stdin transfer, separate output capture, EOF, broken pipes, polling, and termination.
File tests cover positioned transfers, cursor preservation, resizing, and handle duplication.
Socket tests cover half-close and boolean options. Randomness tests check buffer boundaries.
GC tests retain live roots across C calls, condition waits, and blocking socket reads.
The matrix also runs the Rust allocator runtime tests for each target and profile.

## Docker

The image pins the Arch base digest, the package archive date, and Rust 1.97.1.
It installs LLVM 22, MinGW, Python, and Wine inside the container.

Build the image from the repository root:

```sh
docker build -t ysa-native-tests ci/native
mkdir -p target/native-container
```

Build the compiler and run the matrix:

```sh
docker run --rm --cpus=10 \
  --user "$(id -u):$(id -g)" \
  --volume "$PWD:/workspace" \
  --volume "$PWD/target/native-container:/workspace/target" \
  --workdir /workspace \
  --env HOME=/tmp --env CARGO_HOME=/tmp/cargo \
  ysa-native-tests sh -ec '
    cargo build --locked -p ysa-cli -j 10
    python scripts/native-matrix.py
  '
```

Cargo builds and runtime tests use at most 10 threads each.
Test programs use system temporary directories. Exported executables and
`manifest.json` remain in `out/native-matrix`.
Each test process has a 60-second timeout.

## Installed toolchains

With LLVM 22, MinGW, Wine, and both Rust targets installed, run:

```sh
cargo build --locked -p ysa-cli -j 10
python scripts/native-matrix.py
```

Use `--target x86_64-linux` or `--target x86_64-windows` to select one target.
Use `--build-only` to export artifacts without running them.
Use `--output PATH` to change the artifact directory.
Use `--ysa PATH` to select the compiler executable.

## Native Windows

Copy `out/native-matrix/manifest.json` and its `x86_64-windows` directory to Windows.
Keep their relative paths. Run the repository script with Python:

```text
python scripts/native-matrix.py --run-only --target x86_64-windows
```

This command executes the Windows programs directly.
The directory rename test requires successful handle resolution on native Windows.
Under Wine, the test permits an explicit `unsupported` result for a stale directory path.
Both environments reject operations that redirect to a replacement directory.

The `Native runtime` GitHub Actions workflow builds and tests the matrix on Linux with Wine.
It then transfers the Windows artifacts to a native Windows runner.
The workflow runs on pushes, pull requests, and manual dispatches.
