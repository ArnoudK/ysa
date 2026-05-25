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
- an aarch64 Linux sysroot

Sysroot resolution order:

1. `--aarch64-sysroot <path>`
2. `YSA_AARCH64_LINUX_SYSROOT`
3. `aarch64-linux-gnu-gcc -print-sysroot`
4. `/usr/aarch64-linux-gnu`
5. `/usr/aarch64-linux-gnu/libc`

Explicit sysroot example:

```sh
cargo run -p xtask -- test-all-platforms --aarch64-sysroot /usr/aarch64-linux-gnu
```

Equivalent environment form:

```sh
YSA_AARCH64_LINUX_SYSROOT=/usr/aarch64-linux-gnu \
cargo run -p xtask -- test-all-platforms
```

## Driver E2E Only

Run the driver native e2e suite for the host target:

```sh
cargo test -q -p ysa-driver
```

Run the same driver native e2e suite for `aarch64-linux`:

```sh
YSA_NATIVE_E2E_TARGET=aarch64-linux \
YSA_AARCH64_LINUX_SYSROOT=/usr/aarch64-linux-gnu \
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
cargo run -p xtask -- e2e-matrix --target x86_64-linux --target aarch64-linux \
  --sysroot /usr/aarch64-linux-gnu
```
