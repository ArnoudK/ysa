# YSA for VS Code

This extension connects VS Code to the language server built into the YSA
compiler.

Install `ysa` on `PATH`, or set `ysa.server.path` to the compiler executable.
Open a `.ysa` file to start `ysa lsp` automatically.
The extension provides syntax highlighting and the `YSA: Restart LSP` command.

## Development

```sh
vp install
vp run check
vp pack
vp run package
```
