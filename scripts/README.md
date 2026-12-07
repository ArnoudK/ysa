# Test Commands

The `xtask` platform runner coordinates workspace tests and the shared runtime matrix.

## All Supported Platforms

Run the host workspace suite, AArch64 driver tests through QEMU, and the
shared Linux/Windows runtime matrix in debug and release:

```sh
cargo run -p xtask -- test-all-platforms
```

The command requires:

- `cargo`
- `clang`
- `aarch64-linux-gnu-gcc`
- `qemu-aarch64`
- `x86_64-w64-mingw32-gcc`
- `wine`

Install the Rust target `x86_64-pc-windows-gnu` before running the command.
Builds and test suites use at most 10 threads each.
See [Native runtime tests](../docs/native-testing.md) for the Docker setup
and exported tests for native Windows.

The compiler discovers the target runtime from the installed cross toolchain;
the test task has no sysroot flag or environment-variable override.

## Shared Runtime Matrix Only

Build and run the Linux and Windows runtime fixtures in debug and release:

```sh
cargo run -p xtask -- native-matrix
```

## CI Gate

Run every check the GitHub workflow runs, stopping at the first failing step:

```sh
cargo run -p xtask -- ci
```

## Driver E2E Only

Run the driver native e2e suite for the host target:

```sh
cargo test -q -p ysa-driver
```

Run the same driver native e2e suite for `aarch64-linux`:

```sh
YSA_NATIVE_E2E_TARGET=aarch64-linux \
cargo test -q -p ysa-driver
```

## Xtask E2E Cases

List all file-based e2e cases:

```sh
cargo run -p xtask -- e2e --list
```

Run all file-based e2e cases on the host target:

```sh
cargo run -p xtask -- e2e
```

Run the discovered e2e corpus for both Linux targets:

```sh
cargo run -p xtask -- e2e-matrix --target x86_64-linux --target aarch64-linux
```

## Threaded GC Stress

Build the concurrent allocation/collection workload once in release mode and
run it repeatedly, requiring the same status and empty output on every run:

```sh
cargo run -p xtask -- gc-stress --iterations 1000
```

The native runtime CI matrix separately checks roots across threads, blocking I/O, and C calls.

## AArch64 Kernel-Direct Smoke Test

Boot one kernel-direct program as an AArch64 init process under a full-system
QEMU Linux kernel. The optional second argument is the expected process status
and defaults to zero:

```sh
scripts/arm-qemu-test.sh path/to/program.ysa [expected-status]
```

The script requires `curl`, `cpio`, `gzip`, `sha256sum`, GNU `timeout`, and
`qemu-system-aarch64`. It builds the YSA CLI and downloads a checksum-pinned
Alpine AArch64 kernel on first use. Linux reports the init process status and
then remains halted, so the script accepts the QEMU timeout only after it finds
the exact expected kernel `exitcode` report. Build failures, early QEMU
failures, checksum mismatches, and unexpected statuses fail the smoke test.

## Malformed MIR Fuzzing

Exercise deterministic malformed-MIR mutations through validation,
optimization, interpretation, and LLVM emission:

```sh
cargo run -p xtask -- fuzz-mir --iterations 10000 --seed 6436483183887043162
```
