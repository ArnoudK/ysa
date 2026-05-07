# raylib

Native raylib examples for YSA built around a local wrapper module.

Files:
- `raylib.ysa`: typed wrappers, shared structs, and key constants
- `main.ysa`: simple bouncing-rectangle demo
- `input_demo.ysa`: keyboard-controlled `Vector2` demo

Requirements:
- `raylib` installed and visible to the system linker
- native Linux target support in the current compiler

Run the simple demo:

```bash
cargo run -p ysa-cli -- run examples/raylib/main.ysa
```

Run the keyboard input demo:

```bash
cargo run -p ysa-cli -- run examples/raylib/input_demo.ysa
```

Build either example:

```bash
cargo run -p ysa-cli -- build examples/raylib/main.ysa -o /tmp/ysa-raylib-demo
cargo run -p ysa-cli -- build examples/raylib/input_demo.ysa -o /tmp/ysa-raylib-input-demo
```

Notes:
- The wrapper keeps the raw `@extern(.c, ...)` declarations in one file so example code can stay idiomatic.
- `draw_text` and `init_window` currently pass `string.ptr` through the wrapper. That works because string literals lower to null-terminated global storage.
- `input_demo.ysa` is a good end-to-end check for floats, struct field updates, vector ABI, and raylib input APIs.
