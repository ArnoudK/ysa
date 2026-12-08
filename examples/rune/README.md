# Rune task list

A task list written in ysa whose window [Rune](https://github.com/anomalyco/rune)
draws. Rune is a Rust UI framework; `bridge/` exports what the example needs as
C functions, and `rune.ysa` binds them.

```sh
cargo run -p xtask -- rune-example          # build, then check the snapshots
cargo run -p xtask -- rune-example render   # rewrite the snapshots
out/rune-example/tasks window               # open the task list in a window
```

The `tasks` scene is the starting list. The `edited` scene adds a task by
typing into the field, removes one, clears the finished ones, checks two,
switches the filter, and turns on dark mode. See
[docs/applications.md](../../docs/applications.md#rune-snapshots) for the
layout of the example and how `check` compares pixels.
