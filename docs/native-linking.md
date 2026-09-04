# Native Linking

Native dependencies are declared in YSA source. The compiler does not accept
arbitrary linker arguments, linker search paths, or dependency paths from its
CLI or `ysa.toml`. Typed output metadata such as a shared object's SONAME and a
kernel-direct executable's ELF interpreter remain compiler configuration.

Linking a native input does not make YSA source unsafe. Only an explicit FFI
declaration can expose a foreign operation. The declaration must use a
supported ABI and state its ownership rules.

`@link` accepts one compile-time `Link` or `LinkSet` value:

```ysa
@link(@systemLibrary("m"))
@link(@objectFile("../native/helper.o"))
@link(@libraryFile("../native/libcodec.a"))

@link(@linkSet(
    @systemLibrary("pthread"),
    @libraryFile("../native/libwork.so"),
))
```

`@systemLibrary(name)` names a library supplied by the selected platform.
`@objectFile(path)` names an exact relocatable object. `@libraryFile(path)` names
an exact static or shared library. File paths must be relative and are resolved
against the YSA module containing the declaration. This also applies inside a
path or Git dependency, so native files remain owned by that package.

Missing files, absolute paths, JavaScript-only requirements in native builds,
and output combinations that cannot represent a dependency are located compile
errors. The compiler never retries with a search path or alternate filename.

## Target selection

Link values are ordinary compile-time values. Select platform files inside YSA
using `builtin :: @import("builtin")` and a compile-time procedure:

```ysa
builtin :: @import("builtin")

platform_codec :: comptime proc() Link {
    match builtin.target.arch {
        .x86_64 => {
            return @libraryFile("../native/x86_64/libcodec.a")
        }
        .aarch64 => {
            return @libraryFile("../native/aarch64/libcodec.a")
        }
        _ => {
            @compileError("codec is unsupported on this architecture")
        }
    }
}

@link(platform_codec())
```

This keeps target knowledge with the dependency and lets normal compile-time
composition build larger link sets. It does not expose a stringly typed escape
hatch for raw linker flags.

## Toolchain boundary

The source declares what must be linked. A versioned compiler bundle supplies
or discovers the linker and target runtime needed to produce the selected output.
Those implementation tools are not package dependencies and are not configured
by YSA source, environment escape hatches, or arbitrary compiler flags.

The C ABI is the current foreign boundary. YSA will add a checked Fil-C ABI in
the future. Unsupported ABIs produce a located compile error.

## Shared-object identity

Every shared output contains an ELF SONAME. The default is the output filename.
Use `--soname` when the dependency identity differs from the complete output
filename:

```text
ysa build --emit shared --soname libcodec.so.1 -o out/libcodec.so.1.4
```

A library target can store the same metadata in `ysa.toml`:

```toml
[library]
path = "lib.ysa"
soname = "libcodec.so.1"
```

The SONAME must be one filename, not a path. A consumer that links the shared
file records this value in `DT_NEEDED`. The SONAME does not configure where the
runtime loader searches for the file.

## Kernel-direct executables

Use `ysa build --nolibc` to build a static Linux executable without libc. This
mode supports x86-64 and AArch64. The compiler selects the kernel runtime at
compile time and exposes it as `builtin.runtime`. The backend emits the YSA CRT:
an architecture-specific `_start` reads the initial stack, records the
environment, constructs the argument slice, calls `main`, and exits through
`exit_group`. The driver links with `-nostdlib` and uses `_start` as the explicit
ELF entry point.

Add an explicit target-visible loader path to produce a dynamic position-
independent executable while keeping the same YSA CRT and excluding the host C
runtime:

```text
ysa build app.ysa --nolibc \
    --dynamic-linker /lib64/ld-linux-x86-64.so.2
```

For AArch64 GNU systems, the conventional path is
`/lib/ld-linux-aarch64.so.1`. YSA does not select a loader implicitly. The path
is embedded unchanged in `PT_INTERP`; it must exist in the target filesystem or
the QEMU target sysroot. This mode does not add libc or any dummy shared-library
dependency. Source-declared shared libraries remain explicit `@link` inputs.

Projects can configure the target path. The CLI value overrides this setting:

```toml
[targets."x86_64-linux".link]
dynamic_linker = "/lib64/ld-linux-x86-64.so.2"
```

The target setting takes effect only for `--nolibc` executables. A custom loader
is rejected for hosted executables, library outputs, and a source-defined
freestanding `_start`.

The kernel runtime provides process startup, allocation, files, time,
networking, processes, signals, synchronization, threaded I/O, and io_uring.
The standard library sends system calls through architecture-specific modules.
Raw veneers receive failures as Linux values from -1 through -4095. The Linux
result boundary validates that range and maps file and socket byte-transfer
failures into typed `std.io.Error` results; no thread-local errno state or
host-libc error helper is used.

GC builds link a separate `no_std` kernel runtime. It uses `mmap` for storage,
futexes for synchronization, and `clone` for registered workers. A retained
linker section exposes LLVM stack maps without `/proc` or executable-file I/O.
Collection walks generated frame-pointer chains on x86-64 and AArch64.

### Kernel workers

`gc.spawn` creates a worker that is registered with the garbage collector. Use
it for every callback that allocates, collects, or keeps managed pointers.
`gc.join(handle)` claims and joins that worker. It returns `22` (`EINVAL`) when
the handle was not issued by the same collector or was already claimed. The
runtime therefore rejects forged, concurrent, and repeated joins without
dereferencing the supplied integer.

`std.platform.thread.worker` is a low-level native worker backend. Its callback
runs with an empty thread-local-storage base and cannot use the managed garbage
collector. `join` waits for the worker, writes the callback result when the
result pointer is not null, and releases the worker stack mapping.

### io_uring

The Linux io_uring wrapper queues NOP, READ, and WRITE operations. A queued
buffer must remain live until its completion is consumed. `peek` and `wait_one`
do not release a completion. Call `advance` exactly once after consuming it.

```ysa
std :: @import("std")
ring :: std.platform.linux.iouring

main :: proc() u8 {
    queue : mut ring.Ring = ring.zero()
    match ring.init(4, ^queue) == 0 {
        true => {}
        false => { return 1 }
    }
    match queue.prep_nop(42) == 0 {
        true => {}
        false => { return 2 }
    }
    match queue.submit() == 1 {
        true => {}
        false => { return 3 }
    }
    completion : mut ring.Cqe = ring.Cqe.{user_data: 0, result: 0, flags: 0}
    match queue.wait_one(^completion) == 0 {
        true => {}
        false => { return 4 }
    }
    queue.advance()
    queue.deinit()
    return 0
}
```
