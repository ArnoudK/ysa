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

The corresponding `e2e/cases/apps` cases compile the shared application modules
and exercise the concurrent and command-execution paths natively.
