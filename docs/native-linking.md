# Native Linking

Native dependencies are declared in YSA source. The compiler does not accept
arbitrary linker arguments, linker search paths, or dependency paths from its
CLI or `ysa.toml`.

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
