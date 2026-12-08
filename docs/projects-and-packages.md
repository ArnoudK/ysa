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
    return std.build.graph("my_app", config)
}
```

Build scripts use the same type checker as application code before interpretation.
Struct literals must supply every field. Missing fields and incorrect types are errors, including in inactive branches.
The `std.build` constructors are ordinary compile-time procedures that return complete values.
The compiler interprets the graph on the host before it selects output options.
`config.target` contains the typed `std.build.Target` host target. `config.profile` is `"dev"`.
Use `defaults` and `targets` to configure output targets and profiles.

`std.build.graph` sets `source` to `src` and `tests` to `tests`.
It declares one executable named after the package at `src/main.ysa`.
Set `graph.executables = []` for a library-only package.
Set `graph.tests = "another/directory"` to change the test directory.

The compile-time interpreter supports bindings, procedure calls, matches, and assignments to bindings and struct fields.
Compile-time array literals can initialize plain read-only slices such as `[]std.build.Executable`; the interpreter owns these values.
Each array element must match the slice's element type. Runtime array and slice rules remain unchanged.
Scripts cannot access the filesystem, environment, or network. Unsupported interpreter operations produce errors.

## Targets

Explicit executable and library roots are relative to the package source root:

```ysa
std :: @import("std")

build :: comptime proc(config: std.build.Config) std.build.Graph {
    graph : mut std.build.Graph = std.build.graph("tools", config)
    graph.source = "source"
    graph.executables = [
        std.build.executable("index", "index.ysa"),
        std.build.executable("serve", "server/main.ysa"),
    ]
    graph.library = Some(std.build.library("lib.ysa", "libtools.so.1"))
    return graph
}
```

An empty `soname` selects the default and applies only to shared output. Shared output otherwise
uses its output filename as the ELF SONAME.

Select among multiple executables with `--bin`:

```text
ysa check --bin index
ysa build --bin index
ysa run --bin serve
```

Commands reject an ambiguous project instead of selecting an executable based
on declaration order.

A library-only build procedure can construct its graph as follows:

```ysa
graph : mut std.build.Graph = std.build.graph("math", config)
graph.executables = []
graph.library = Some(std.build.library("lib.ysa", ""))
return graph
```

`ysa build --emit static` and `ysa build --emit shared` select the library target.

## Path dependencies

Local dependencies are declared with an import alias and a path relative to the
declaring script:

```ysa
graph.dependencies = [
    std.build.pathDependency("math", "../math"),
]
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

## Modules and imports

Every source file is one module. `@import` takes one of four forms:

| Form | Names |
| --- | --- |
| `@import("std")` | The standard library shipped with the compiler. |
| `@import("builtin")` | The generated description of the compilation target. |
| `@import("math")` | A dependency declared with alias `math`, or the project's own library by its package name. |
| `@import("./parse.ysa")` | A file relative to the importing file. The path starts with `.` and ends with `.ysa`. |

A file is the same module on every path that reaches it. A package's library
imported as `@import("math")` from one file and as `@import("../math/lib.ysa")`
from another is still one module with one set of types. The compiler names each
file by where it lives: `std:/<path>` inside the standard library,
`package:<alias>/<path>` inside a package's library directory (the directory
that holds its `library` root), and the file path otherwise. Diagnostics and
generated symbol names use these names. Two packages cannot use the same alias
for different directories, and a dependency alias cannot reuse the project's
own package name.

Imports are unrestricted: any file can import any other `.ysa` file, including
files inside the standard library or another package.

Project-level `check`, `build`, `run`, and `test` write `ysa.lock` next to
`build.ysa`. Lockfile entries are sorted by dependency alias and store
checkout-relative package and library paths, so the file does not depend on the
checkout's absolute location. Source without a `build.ysa` has no dependencies
and gets no lockfile.

Git dependencies require a full commit id; branches, tags, and abbreviated ids
are rejected because they can resolve differently in a clean checkout:

```ysa
graph.dependencies = [
    std.build.gitDependency("codec", "https://example.com/codec.git", "0123456789abcdef0123456789abcdef01234567"),
]
```

Git checkouts are cached beneath `.ysa/dependencies` using the repository URL
and revision as their stable identity. The resolved full commit is recorded in
`ysa.lock`. Path and Git dependencies are resolved recursively. Cycles and an
alias resolving to different packages at different points in the graph are
rejected; aliases currently must identify one package throughout the graph.

## Build configuration

Build constructors select the host target, the `llvm` backend, the `dev` profile, and a generic LLVM CPU.
Assignments change individual fields after construction:

```ysa
graph.defaults.profile = "release"
linux : mut std.build.TargetOptions = std.build.targetOptions(std.build.Target.x86_64_linux)
linux.dynamic_linker = "/lib64/ld-linux-x86-64.so.2"
linux.llvm.cpu = "x86-64-v3"
graph.targets = [linux]
```

Each `std.build.Target` value names a target from the
[platform support matrix](../README.md#platform-support).
Default artifacts go under `out/<target>/`. An explicit `-o` overrides this path.
Windows executables use `.exe`. The compiler appends `.exe` to extensionless Windows `-o` paths. Windows shared libraries use `.dll` and produce a `.dll.a` import library.

For Windows development on Linux, add this target configuration:

```ysa
graph.defaults.default_target = std.build.Target.x86_64_windows
graph.targets = [std.build.targetOptions(std.build.Target.x86_64_windows)]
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

[Shadowing](reference.md#names-and-scopes) is always an error and has no build option.

The build graph configures compiler and editor checks:

```ysa
graph.checks = std.build.Checks.{
    forbid_recursion: true,
    no_external_dependencies: true,
    max_line_width: Some(100),
    max_function_body_length: Some(70),
    max_nesting: Some(3),
    require_fixed_width_integers: true,
}
```

| Setting | Type | Default | Effect |
| --- | --- | --- | --- |
| `forbid_recursion` | `bool` | `false` | Reject runtime recursion and unknown recursion boundaries. |
| `no_external_dependencies` | `bool` | `false` | Reject Git packages, including transitive dependencies. Allow local path packages. |
| `max_line_width` | `?u32` | `None` | Limit source columns per physical line. |
| `max_function_body_length` | `?u32` | `None` | Limit physical lines per procedure or test body. |
| `max_nesting` | `?u32` | `None` | Limit nested control-flow bodies. Zero forbids these bodies. |
| `require_fixed_width_integers` | `bool` | `false` | Reject written `usize` and `isize` type names. Allow inferred types. |

Line-width and body-length limits must be positive. The nesting limit also accepts zero.
Use `None` to disable a limit. The `std.build.checks()` constructor disables all checks.
Negative values, values above `4294967295`, and incorrect field types produce located build-script errors.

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

Nesting depth starts at zero in each procedure and test body.
Each `match`, `for`, `while`, `defer`, or `catch` body adds one level.
Match arms share the match's level. Guards receive checks at their arm's level.
Loop conditions, loop sources, match values, and expressions before `catch` receive checks at the enclosing level.
Sibling bodies do not add to each other's depth. A method inside a generic factory starts its own count at zero.
Methods embedded in type arguments also receive checks, including types in fields and procedure signatures.
The diagnostic identifies each control-flow keyword that exceeds the limit.
Struct literals, calls, operators, and parentheses do not add levels. This limit measures source nesting, not call-stack depth.

The fixed-width check rejects written `usize` and `isize` names in annotations, aliases, casts, and type arguments.
It does not restrict inferred types, including array lengths, indices, and the results of layout queries.
Imported aliases without these written names remain allowed. Qualified field names, comments, and strings do not count as type uses.
Array and slice bounds checks remain independent of this setting.

Source checks cover the build script and each output's loaded import graph, including relative imports and imports of the package's own library.
Each dependency retains its own source checks. The compiler's standard library is exempt.
Files outside the loaded graph are not scanned. Imported files follow the compilation target's source loading.
Within a loaded file, all definitions receive checks, including unselected tests, inactive branches, and unused generic definitions.
These checks use original source text and syntax, independent of formatting and successful type checking.

`Checks.forbid_recursion` is a `bool` with a default of `false`.
When enabled, the compiler rejects direct and mutual recursion after generic specialization.
Each call within a recursive group receives a diagnostic with its source location.
Calls in generated methods retain their original definition locations.

Procedure-pointer and protocol calls participate in the same call graph when
all targets are known.
Known YSA callbacks passed to native functions also participate. A native
`.non_recursive` contract does not exempt those callback targets.
The compiler follows callable values through struct
fields, fixed arrays, parameters, returns, closures, and protocol method tables.
Unresolved procedure pointers and protocol tables, native calls, and assembly
also cause errors.
The compiler cannot prove that recursion is absent across these boundaries.
A native call, an `@asm` statement, or a `@globalAsm` directive is accepted when it declares
the `.non_recursive` option. The compiler cannot verify the contract. The diagnostic for an
uncontracted boundary names the missing option.
A contract resolves recursion only, so the boundary's other effects stay unknown. A
procedure-pointer call and a protocol call have no declaration site for a contract.
Fixed arrays merge targets from every element; constant indices do not narrow
that set. Splats and writes to array elements participate.
Reference aliases, slices, unknown-length views, external inputs, and unsupported
value representations still leave targets unknown. Branch and loop assignments
merge their targets; a later assignment does not remove an earlier target.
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

The output depends only on the syntax, plus three choices the author makes:

- **Blank lines.** One blank line is kept wherever the source has at least one,
  except directly after an opening brace or before a closing brace.
- **Short blocks and struct values.** A match arm, `catch`, `defer`, or
  `errdefer` block holding one statement stays as `{ statement }` when it is
  written on one line. A struct value written on one line stays as
  `Point.{x: 1, y: 2}`. Otherwise each statement or field gets its own line.
  Proc, test, and loop bodies always put each statement on its own line.
- **Parameter lists.** A list ending in a trailing comma puts one parameter
  per line; any other list stays on one line.

Comments must sit on their own line. Each is written, unchanged, before the
declaration, member, statement, match arm, struct value field, or closing
brace that follows it. A comment after code on the same line, or inside an
expression, is reported with its location instead of being moved.

CI checks that `std`, `examples`, `tests/native`, and the `.ysa` files under
`crates` are already formatted.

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
the current isolated test. The runner continues with the remaining tests. Run every test,
filter by display-name or package-relative source-path substring, or run the tests of one file:

```text
ysa test
ysa test --filter parser
ysa test tests/parser.ysa
```

A file outside any project still runs its own tests with the default build
settings. The standard library's tests in `std/tests` run this way.

A running test is the program's entry, so a file's own `main` is left out
while one of its tests runs. `ysa build` and `ysa run` never analyze test
bodies; `ysa check` and the editor check every test in the program's own
modules, so a type error in a test is reported before the test runs.

Discovery and reporting order is deterministic. A parse, compile, assertion, or
runtime failure does not prevent later tests from running. Exit status is zero
only when every selected test passes; invalid command usage is reported with a
distinct usage status.
