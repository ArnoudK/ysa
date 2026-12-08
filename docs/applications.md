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

The checks in `examples/tests/apps` compile all five applications. The checks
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
  run and row matches), CRC-32, and Adler-32.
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
