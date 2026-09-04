# Projects and Packages

`ysa.toml` is the project boundary for YSA source code. Commands accept either
an explicit `.ysa` file or a project directory. When no input is given they use
the project containing the current directory.

Create a project with:

```text
ysa init my_app
ysa check my_app
ysa run my_app
```

The minimal manifest is:

```toml
[package]
name = "my_app"
source = "src"
```

`source` defaults to `src`. A package without explicit executable targets has
one executable named after the package at `src/main.ysa`.
Test discovery defaults to the package-relative `tests` directory and can be
changed with `tests = "another/directory"` in `[package]`.

## Targets

Explicit executable and library roots are relative to the package source root:

```toml
[package]
name = "tools"
source = "source"

[[executable]]
name = "index"
path = "index.ysa"

[[executable]]
name = "serve"
path = "server/main.ysa"

[library]
path = "lib.ysa"
soname = "libtools.so.1"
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
on table order.

## Path dependencies

Local dependencies use named tables and paths relative to the manifest:

```toml
[dependencies.math]
path = "../math"
```

Dependency aliases and package names use identifier spelling: ASCII letters,
digits, and underscores, with a letter or underscore first. The project loader
validates each dependency manifest and retains dependencies in lexical alias
order. A dependency must expose an explicit `[library]` target.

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

```toml
[dependencies.codec]
git = "https://example.com/codec.git"
rev = "0123456789abcdef0123456789abcdef01234567"
```

Git checkouts are cached beneath `.ysa/dependencies` using the repository URL
and revision as their stable identity. The resolved full commit is recorded in
`ysa.lock`. Path and Git dependencies are resolved recursively. Cycles and an
alias resolving to different packages at different points in the graph are
rejected; aliases currently must identify one package throughout the graph.

## Build configuration

Toolchain configuration remains namespaced separately from package metadata:

```toml
[build]
default_target = "x86_64-linux"
backend = "llvm"
profile = "dev"

[targets."x86_64-linux".llvm]
cpu = "generic"
features = []

[targets."x86_64-linux".link]
dynamic_linker = "/lib64/ld-linux-x86-64.so.2"
```

Command-line target and profile flags override matching manifest build settings.
Native libraries and objects are declared in YSA source with `@link(...)`;
arbitrary linker paths and arguments are intentionally not package or CLI
configuration. `dynamic_linker` is the target-visible ELF interpreter used only
by `--nolibc` dynamic executables.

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
testing :: @import("std").testing

test "parser accepts ranges" {
    testing.assert(app.check_invariant())
}
```

`std.testing.assert(bool)` aborts only the current isolated test. The test runner
attributes a single assertion failure to its source call. Run every test or
filter by display-name or package-relative source-path substring:

```text
ysa test
ysa test --filter parser
```

Discovery and reporting order is deterministic. A parse, compile, assertion, or
runtime failure does not prevent later tests from running. Exit status is zero
only when every selected test passes; invalid command usage is reported with a
distinct usage status.
