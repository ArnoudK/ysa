# Test Commands

The platform test runner lives in `xtask` so the logic stays in Rust.

## All Supported Platforms

Run the full host workspace suite and the native driver e2e suite for
`aarch64-linux` through QEMU:

```sh
cargo run -p xtask -- test-all-platforms
```

The command requires:

- `cargo`
- `clang`
- `aarch64-linux-gnu-gcc`
- `qemu-aarch64`

The compiler discovers the target runtime from the installed cross toolchain;
the test task has no sysroot flag or environment-variable override.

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

Run the curated cross-target matrix:

```sh
cargo run -p xtask -- e2e-matrix --target x86_64-linux --target aarch64-linux
```

## Threaded GC Stress

Build the concurrent allocation/collection workload once in release mode and
run it repeatedly, requiring the same status and empty output on every run:

```sh
cargo run -p xtask -- gc-stress --iterations 1000
```

Native CI runs this gate independently on x86_64 and AArch64 runners.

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
