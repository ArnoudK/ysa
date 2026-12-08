# Supported Applications

The repository keeps each application entry point thin and places reusable
work in a focused module beside it.

- `examples/file_indexer` lists one directory with `std.file`. It stores names
  in `std.vec`, copies bytes with `std.bytes`, and orders names with `std.sort`.
- `examples/concurrent_data_processor` partitions immutable input across
  registered native workers and joins every worker before releasing storage.
- `examples/http_server` accepts one TCP connection. It parses an HTTP/1.1
  request head and writes a caller-buffered response.
- `examples/build_tool` forwards structured arguments to `/usr/bin/cc` through
  `std.process.Command`, without shell parsing or raw linker configuration.
- `examples/gui` draws a settings window with an immediate-mode widget toolkit
  into a software framebuffer and encodes it as a PNG. It needs no windowing
  system: scripted mouse and keyboard input drives each scene, so a scene
  renders to the same bytes on every run.
- `examples/rune` is a task list whose window [Rune](https://github.com/anomalyco/rune)
  draws, through a small Rust bridge with a C ABI. The same scripted input
  runs headless and renders to PNG snapshots.

The checks in `examples/tests/apps` compile the first five applications. The checks
also run the file, thread, and process paths on native targets.

## GUI snapshots

`examples/gui` is split by layer:

- `font.ysa`: a 6×10 bitmap font for printable ASCII, from the public-domain
  X11 `misc-fixed` font.
- `canvas.ysa`: clipped rectangles, rounded panels, circles, alpha blending,
  and text on a `0xRRGGBB` pixel buffer.
- `ui.ysa`: themes and widgets (window, label, button, checkbox, radio,
  slider, progress bar, text field, and list box). Widgets track the hot,
  active, and focused widget by id.
- `png.ysa`: a PNG encoder with its own zlib stream (fixed Huffman codes with
  run and row matches), CRC-32, and Adler-32, and a decoder for 8-bit RGB and
  RGBA PNGs (stored, fixed, and dynamic Huffman blocks, and all row filters).
- `app.ysa`: the settings window and the input script of each scene.
- `cli.ysa`: the `render` and `check` commands.

```sh
ysa build examples/gui/main.ysa -o gui
./gui render examples/gui/snapshots   # rewrite settings.png and interaction.png
./gui check examples/gui/snapshots    # compare; status 1 names the first differing byte
```

Both commands print each scene's event log. The `apps/gui_snapshots` e2e case
runs `check`, so a change that alters a rendered pixel or the event log fails
until the snapshots are rendered again and reviewed.

## Rune snapshots

`examples/rune` builds its window with Rune, a GPU-rendered Rust UI framework:

- `bridge/`: a Rust static library that exports Rune's elements, rune-kit
  controls, windows, and headless sessions as C functions. It pins Rune's
  revision and Rust toolchain.
- `rune.ysa`: the ysa bindings. A program owns its state and gives Rune a view
  callback that describes the element tree with builder calls, and an event
  callback that receives each action a control fires.
- `tasks.ysa`: the task list's state, view, and event handling.
- `cli.ysa`: the `window`, `render`, and `check` commands. `check` decodes each
  snapshot with `examples/gui/png.ysa`.

```sh
cargo run -p xtask -- rune-example          # build the bridge and the app, then check
cargo run -p xtask -- rune-example render   # rewrite tasks.png and edited.png
```

The `edited` scene clicks controls by their keys (`task3/done`,
`filter/segment1`) and types into the text field, and both commands print the
event log. GPU adapters blend a little differently, so `check` accepts each
channel within 4 of the snapshot and otherwise reports how many pixels differ
and by how much. The command needs the bridge's toolchain, network access on
the first build, and a GPU adapter (llvmpipe works), so `ci` does not run it.
