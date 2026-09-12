# Projects and Packages

`build.ysa` is the project boundary for YSA source code. Commands accept either
an explicit `.ysa` file or a project directory. When no input is given they use
the project containing the current directory.

Create a project with:

```text
ysa init my_app
ysa check my_app
ysa run my_app
```

The minimal build script is:

```ysa
std :: @import("std")

build :: comptime proc(config: std.build.Config) std.build.Graph {
    _ = config
    return std.build.Graph.{
        name: "my_app",
    }
}
```

The compiler evaluates the graph on the host before it selects output options.
`config.target` contains the typed `std.build.Target` host target. `config.profile` is `"dev"`.
Use `defaults` and `targets` to configure output targets and profiles.

`source` defaults to `src`. If both `executables` and `library` are omitted,
the package has one executable named after the package at `src/main.ysa`.
An explicit `executables: []` declares no executables. A library package has
only its library unless it also declares executable targets.
Test discovery defaults to the package-relative `tests` directory and can be
changed with `tests: "another/directory"` in the returned `Graph`.

## Targets

Explicit executable and library roots are relative to the package source root:

```ysa
std :: @import("std")

build :: comptime proc(config: std.build.Config) std.build.Graph {
    _ = config
    return std.build.Graph.{
        name: "tools",
        source: "source",
        executables: [
            std.build.executable("index", "index.ysa"),
            std.build.executable("serve", "server/main.ysa"),
        ],
        library: Some(std.build.library("lib.ysa", "libtools.so.1")),
    }
}
```

`soname` is optional and applies only to shared output. Shared output otherwise
uses its output filename as the ELF SONAME.

Select among multiple executables with `--bin`:

```text
ysa check --bin index
ysa build --bin index
ysa run --bin serve
```

Commands reject an ambiguous project instead of selecting an executable based
on declaration order.

A library-only graph can use a named field without an empty SONAME argument:

```ysa
return std.build.Graph.{
    name: "math",
    library: Some(std.build.Library.{path: "lib.ysa"}),
}
```

`ysa build --emit static` and `ysa build --emit shared` select the library target.

## Path dependencies

Local dependencies are declared with an import alias and a path relative to the
declaring script:

```ysa
dependencies: [
    std.build.pathDependency("math", "../math"),
],
```

Dependency aliases and package names use identifier spelling: ASCII letters,
digits, and underscores, with a letter or underscore first. The project loader
validates each dependency's build script and retains dependencies in lexical alias
order. A dependency must expose an explicit library target.

Dependencies are never imported implicitly. Source code uses the same single
import mechanism as every other module:

```ysa
math :: @import("math")
```

Project-level `check`, `build`, and `run` write `ysa.lock`. Lockfile entries are
sorted by dependency alias and store checkout-relative package and library paths,
so the file does not depend on the checkout's absolute location.

Git dependencies require a full commit id; branches, tags, and abbreviated ids
are rejected because they can resolve differently in a clean checkout:

```ysa
dependencies: [
    std.build.gitDependency("codec", "https://example.com/codec.git", "0123456789abcdef0123456789abcdef01234567"),
],
```

Git checkouts are cached beneath `.ysa/dependencies` using the repository URL
and revision as their stable identity. The resolved full commit is recorded in
`ysa.lock`. Path and Git dependencies are resolved recursively. Cycles and an
alias resolving to different packages at different points in the graph are
rejected; aliases currently must identify one package throughout the graph.

## Build configuration

Build configuration uses named fields. Omitted fields keep their defaults:
the host target, the `llvm` backend, the `dev` profile, and a generic LLVM CPU.
Only `TargetOptions.target` is required within a target entry.

```ysa
defaults: std.build.Defaults.{profile: "release"},
targets: [
    std.build.TargetOptions.{
        target: std.build.Target.x86_64_linux,
        dynamic_linker: "/lib64/ld-linux-x86-64.so.2",
        llvm: std.build.LlvmOptions.{cpu: "x86-64-v3"},
    },
],
```

The native targets are `x86_64-linux`, `aarch64-linux`, and `x86_64-windows`.
Default artifacts go under `out/<target>/`. An explicit `-o` overrides this path.
Windows executables use `.exe`. The compiler appends `.exe` to extensionless Windows `-o` paths. Windows shared libraries use `.dll` and produce a `.dll.a` import library.

For Windows development on Linux, add this target configuration:

```ysa
defaults: std.build.Defaults.{default_target: std.build.Target.x86_64_windows},
targets: [
    std.build.TargetOptions.{target: std.build.Target.x86_64_windows, runner: ["wine"]},
],
```

The compiler uses `x86_64-w64-mingw32-gcc` to link Windows binaries.
An empty `runner` array selects the default runner: Wine for Windows and QEMU for cross-compiled AArch64 Linux.
Runner entries form a command and its arguments. The compiler appends the executable path and program arguments.

The compiler validates every declared target when it loads the graph, including
targets that the command does not select. Invalid fields, duplicate names, and
unknown profiles or LLVM models produce diagnostics that identify the build script.

Command-line target and profile flags override matching script build settings.
Native libraries and objects are declared in YSA source with `@link(...)`;
arbitrary linker paths and arguments are intentionally not package or CLI
configuration. `dynamic_linker` is the target-visible ELF interpreter used only
by `--nolibc` dynamic executables.

## Semantic checks

The build graph configures compiler and editor checks:

```ysa
checks: std.build.Checks.{
    forbid_recursion: true,
    no_external_dependencies: true,
    max_line_width: Some(100),
    max_function_body_length: Some(70),
},
```

| Setting | Type | Default | Effect |
| --- | --- | --- | --- |
| `forbid_recursion` | `bool` | `false` | Reject runtime recursion and unknown recursion boundaries. |
| `no_external_dependencies` | `bool` | `false` | Reject Git packages, including transitive dependencies. Allow local path packages. |
| `max_line_width` | `?u32` | `None` | Limit source columns per physical line. |
| `max_function_body_length` | `?u32` | `None` | Limit physical lines per procedure or test body. |

Numeric limits must be positive. Use `None` or omit the field to disable a limit.
Zero, negative values, values above `4294967295`, and incorrect field types produce located build-script errors.

`no_external_dependencies` rejects Git declarations before checkout, including declarations in local path packages.
A dependency cannot disable an inherited Git restriction.
This setting permits the compiler's standard library, relative source imports, native calls, and linked libraries.

Line width counts Unicode scalar values as one column each.
Tabs advance to four-column stops. Indentation, comments, and trailing whitespace count; LF and CRLF terminators do not.
The diagnostic highlights the first character beyond the limit through the line's end.
These are source columns, independent of the editor's font and tab settings.

Body length counts lines from the opening brace through the closing brace, inclusive.
Comments, blank lines, and nested bodies count. Signature lines before the opening brace do not count.
An empty or single-line body counts as one line.
The limit covers ordinary and compile-time procedures, methods, and declaration tests, including unused definitions.
Methods in generic struct definitions are checked at their original source locations, before instantiation.
Protocol signatures have no body and receive no body-length check.

Source limits check the build script and each output's loaded import graph, including relative imports and imports of the package's own library.
Each dependency retains its own source limits; the compiler's standard library is exempt.
Files outside the loaded graph are not scanned. Imported files follow the compilation target's source loading.
Within a loaded file, all bodies count, including unselected tests and inactive branches.
These checks use original source text, independent of formatting and successful type checking.

`Checks.forbid_recursion` is a `bool` with a default of `false`.
When enabled, the compiler rejects direct and mutual recursion after generic specialization.
Each call within a recursive group receives a diagnostic with its source location.
Calls in generated methods retain their original definition locations.

Unresolved procedure pointers, dynamic protocol calls, native calls, and assembly also cause errors.
The compiler cannot prove that recursion is absent across these boundaries.
External recursion contracts and complete indirect-target analysis remain planned.
The check covers the reachable YSA call graph. Compiler runtime routines remain trusted primitives.
Compile-time evaluation uses its existing limits.
Worker procedures receive checks on their own call stacks. Spawning a worker does not create synchronous recursion.

`ysa check`, `ysa build`, `ysa run`, and `ysa test` enforce these settings.
Explicit source-file commands discover the governing `build.ysa`.
Target and profile flags preserve the restriction. Cached native objects cannot bypass it.

The language server uses the same project evaluator and policy analysis for the host target.
It reads open build-script buffers and checks declaration-test bodies separately.
Build-script edits refresh diagnostics for open sources. Invalid scripts produce errors.
Save and watched-file notifications reload closed sources.
The server registers source-file watchers when the client supports dynamic registration.
Dependency aliases must identify one package throughout a language-server workspace.

Allocation restrictions, loop bounds, stack budgets, and additional source checks remain planned.
Unimplemented check fields are rejected. The [TigerStyle roadmap](roadmap-tigerstyle.md) records the remaining work.

## Formatting

`ysa fmt` formats one file or every `.ysa` file under a project's source root.
`ysa fmt --check` performs the same traversal without writing and exits with a
failure status if any file would change.

## Tests

Declaration-level tests may appear in the package source or test directory. Test
display names are unique within the package. Each body is non-callable, takes no
arguments, and is compiled and executed in its own process:

```ysa
app :: @import("app")

test "parser accepts ranges" {
    @assert(app.check_invariant())
}
```

`@assert` reports captured values and the exact failure location, then terminates
the current isolated test. The runner continues with the remaining tests. Run every test or
filter by display-name or package-relative source-path substring:

```text
ysa test
ysa test --filter parser
```

Discovery and reporting order is deterministic. A parse, compile, assertion, or
runtime failure does not prevent later tests from running. Exit status is zero
only when every selected test passes; invalid command usage is reported with a
distinct usage status.
