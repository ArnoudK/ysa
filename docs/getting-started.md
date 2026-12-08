# Getting Started

This is the supported project workflow. The
[platform support matrix](../README.md#platform-support) lists the targets. Build and
install the compiler from a pinned source checkout:

```text
cargo install --path apps/ysa-cli
ysa init hello
cd hello
ysa check
ysa run
```

`ysa init` creates `build.ysa` and `src/main.ysa`. Development builds are the
default and retain source locations and debug information.

## Write a program

Replace `src/main.ysa` with a program that prints a line:

```ysa
std :: @import("std")

main :: proc() i32 {
    io :: std.io.sync()
    streams : mut std.file.Process = std.file.process()
    greeting :: std.bytes.of_string("hello, world\n")
    std.io.transfers.write_all(std.file.File, io, ^streams.stdout, greeting) catch |_| {
        return 1
    }
    return 0
}
```

`ysa run` prints `hello, world` and exits with the status that `main` returns.
Every effect is explicit: `std.io.sync()` is the IO capability, `std.file.process()`
returns the standard streams, and `std.bytes.of_string` views the string's bytes
without copying. Writing can fail, so `write_all` returns an error union. `catch`
handles the error at the call site; `try` would pass it to the caller instead.
The [language reference](reference.md) and the
[IO guide](io-and-protocols.md) describe these forms.

Format and test the whole package before publishing an artifact:

```text
ysa fmt --check
ysa test
ysa doc -o build/docs
ysa build --profile dev -o build/hello-debug
```

## Add a dependency

Dependencies are declared in `build.ysa`. Add a local package:

```ysa
build :: comptime proc(config: std.build.Config) std.build.Graph {
    graph : mut std.build.Graph = std.build.graph("hello", config)
    graph.dependencies = [std.build.pathDependency("math", "../math")]
    return graph
}
```

Or pin a Git dependency to a full commit identifier:

```ysa
graph.dependencies = [
    std.build.gitDependency("codec", "https://example.com/codec.git", "0123456789abcdef0123456789abcdef01234567"),
]
```

Import the dependency explicitly in source:

```ysa
math :: @import("math")
```

`ysa check`, `ysa build`, and `ysa run` resolve the graph and reproduce
`ysa.lock`. Commit the lockfile with applications. Libraries can omit it when
downstream projects select dependency revisions.

## Cross-build

Build Linux and Windows targets with the LLVM backend. Install the cross-toolchain for each target:

```text
ysa build --target x86_64-linux --profile release -o build/hello-x86_64
ysa build --target aarch64-linux --profile release -o build/hello-aarch64
ysa build --target x86_64-windows --profile release -o build/hello.exe
ysa run --target x86_64-windows
```

Run target binaries on native machines. A project can configure an explicit
runner for development and CI. The default cross-target runners are QEMU for AArch64 Linux and Wine for Windows.

Windows builds require `x86_64-w64-mingw32-gcc` on `PATH`. Windows runs also require `wine`.
Install the Windows Rust target for programs that use GC, arenas, or native standard-library services:

```text
rustup target add x86_64-pc-windows-gnu
```

The repository includes a runnable project with all three targets:

```text
ysa run examples/multi_target --target x86_64-linux
ysa run examples/multi_target --target x86_64-windows
```

This example returns the number of program arguments as its exit code.

The compiler currently runs on Linux hosts. Windows supports native executables, C calls, objects, static libraries, and DLLs.
Windows also supports GC, arena allocation, files, networking, clocks, environment access, processes, and threads.
Path helpers recognize Windows drive roots, UNC paths, and both directory separators.
POSIX signal masks and Linux kernel-direct startup remain Linux-specific.

Native libraries belong in source through `@link`, `@systemLibrary`,
`@objectFile`, or `@libraryFile`. The build script intentionally has no raw linker,
sysroot, or search-path escape hatch. See
[Projects and Packages](projects-and-packages.md) and
[Native Linking](native-linking.md) for the complete reference.

## Standard library guides

- [IO and protocols](io-and-protocols.md)
- [Collections, bytes, and text](collections.md)
- [Networking](networking.md)
- [HTTP](http.md)
- [Processes and environment](process-and-environment.md)
- [Supported applications](applications.md)
