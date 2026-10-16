# YSA

YSA is a compiled language for native Linux on x86_64 and AArch64.
The compiler includes an interpreter, an LLVM backend, an LSP server, and a formatter.

YSA 0.1.0 is an alpha release. It supports Linux on x86_64 and AArch64.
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

## Develop

Install LLVM 23.1 with `llvm-config` and the shared LLVM libraries.
YSA pins an Inkwell revision with LLVM 23 support. YSA supports LLVM 23.1.x. We validated LLVM 23.1.1.

Make sure that `llvm-config` is on `PATH`. If LLVM uses a different prefix, set `LLVM_SYS_231_PREFIX` before you build YSA.

Run the workspace checks:

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p xtask -- e2e-matrix
```

The [compiler architecture](docs/compiler-architecture.md) describes the compiler pipeline.
The [example applications](examples/) provide native application checks.
Their executable cases are in `examples/tests/apps`.

## License

YSA uses the [Zero-Clause BSD license](LICENSE).
