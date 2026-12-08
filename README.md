# YSA

YSA is a compiled language for native Linux and Windows targets.
The compiler includes an interpreter, an LLVM backend, an LSP server, and a formatter.

Note: very experimental AI-made for fun.

YSA 0.1.0 is an alpha release. [Platform support](#platform-support) lists the
targets and how each one is tested.
Source and ABI compatibility can change before 1.0. C FFI is the only boundary
where safety depends on external code.

## Start

Install the compiler from this source tree:

```text
cargo install --path apps/ysa-cli
ysa init hello
cd hello
ysa check
ysa run
```

Read the [language overview](docs/language.md) and the
[language reference](docs/reference.md) for the current language.
Read [Getting Started](docs/getting-started.md) for the project workflow.
The [VS Code extension](editors/vscode/) connects the editor to `ysa lsp`.

## Platform support

The compiler runs on Linux x86_64 and Linux AArch64 hosts. It cross-builds every
native target. This table is the single list of supported targets.

| Target | Status | Compiler host | How it is tested |
| --- | --- | --- | --- |
| `x86_64-linux` | Supported | Yes | Workspace tests, the e2e matrix, and the native runtime matrix run natively. |
| `aarch64-linux` | Tested under emulation | Yes | Native e2e tests run under `qemu-aarch64`. Kernel-direct programs run under `qemu-system-aarch64` through `scripts/arm-qemu-test.sh`. |
| `x86_64-windows` | Tested under emulation | No | The native runtime matrix and the `tests::windows` driver tests run under Wine with MinGW. Running the matrix on native Windows is a manual step. |

`cargo run -p xtask -- test-all-platforms` runs the checks for all three targets.
[Native runtime tests](docs/native-testing.md) describes the Wine and native
Windows runs.

Windows does not support POSIX signal masks or kernel-direct startup. It
rejects ELF SONAMEs, ELF interpreters, weak exports, and export aliases.
Release bundles exist only for the two Linux hosts.

## Develop

Install LLVM 23.1 with `llvm-config` and the shared LLVM libraries.
YSA pins an Inkwell revision with LLVM 23 support. YSA supports LLVM 23.1.x. We validated LLVM 23.1.1.

Make sure that `llvm-config` is on `PATH`. If LLVM uses a different prefix, set `LLVM_SYS_231_PREFIX` before you build YSA.

Run the full gate before you commit. It runs the Rust and YSA formatting
checks, clippy, the workspace tests, the end-to-end corpus, the standard library
tests, the native runtime tests for the host, and the fuzz smoke runs, and
stops at the first failure:

```text
cargo run --locked -p xtask -- ci
```

`cargo run -p xtask -- e2e-matrix` runs the end-to-end corpus for every target.

The [compiler architecture](docs/compiler-architecture.md) describes the compiler pipeline.
The [example applications](examples/) provide native application checks.
Their executable cases are in `examples/tests/apps`.

## License

YSA uses the [Zero-Clause BSD license](LICENSE).
