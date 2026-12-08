//! Module identities: the one name the compiler gives each source file.
//!
//! A source file has exactly one module identity, however it is reached — as
//! the compiled root, through `@import("package")`, or through a relative path:
//!
//! - a file inside the standard-library directory is `std:/<relative path>`;
//! - a file inside a package library directory is `package:<alias>/<relative path>`;
//! - the compiler-generated builtin module is `builtin:builtin`;
//! - any other file is its normalized physical path.
//!
//! [`ModuleRoots`] holds the directories behind the compiler identities. The
//! source loader and semantic import resolution both name files through it, so
//! the same file is always the same module.

use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
};

use ysa_diagnostics::{Diagnostic, Span};

use crate::ModuleKey;

/// Module identity prefix of the compiler-generated builtin module.
const BUILTIN_MODULE_PREFIX: &str = "builtin:";

/// Module identity prefix shared by every package module.
const PACKAGE_MODULE_PREFIX: &str = "package:";

/// Module identity prefix shared by every standard-library module.
const STANDARD_LIBRARY_MODULE_PREFIX: &str = "std:/";

/// File of the standard-library entry module, relative to the library directory.
const STANDARD_LIBRARY_ENTRY_FILE: &str = "std.ysa";

/// Returns the stable source identity of the compiler-generated builtin module.
#[must_use]
pub const fn builtin_module_path() -> &'static str {
    "builtin:builtin"
}

/// Returns the canonical module identity of the standard-library entry module.
///
/// Standard-library modules are identified independently of the directory the
/// library is installed in, so semantic analysis never reads the environment or
/// the filesystem. [`StdRoot`] maps these identities to physical files.
#[must_use]
pub const fn standard_library_source_path() -> &'static str {
    "std:/std.ysa"
}

/// Returns the module identity of the standard-library file at `relative`,
/// a path relative to the standard-library directory.
#[must_use]
pub fn standard_library_module_path(relative: &str) -> String {
    format!("{STANDARD_LIBRARY_MODULE_PREFIX}{relative}")
}

/// Returns whether a module identity names a standard-library module.
#[must_use]
pub fn is_standard_library_module(module_path: &str) -> bool {
    module_path.starts_with(STANDARD_LIBRARY_MODULE_PREFIX)
}

/// Returns whether a module identity names one of the compiled program's own
/// files, rather than the standard library, a package, or the builtin module.
#[must_use]
pub fn is_program_module(module_path: &str) -> bool {
    !is_standard_library_module(module_path)
        && package_alias(module_path).is_none()
        && !module_path.starts_with(BUILTIN_MODULE_PREFIX)
}

/// Returns the alias of the package a module identity belongs to, or `None`
/// for a module outside every package.
#[must_use]
pub fn package_alias(module_path: &str) -> Option<&str> {
    let (alias, _) = module_path
        .strip_prefix(PACKAGE_MODULE_PREFIX)?
        .split_once('/')?;
    Some(alias)
}

/// Whether `target` has the form of a package import: an identifier.
#[must_use]
pub fn is_package_import_name(target: &str) -> bool {
    let mut chars = target.chars();
    chars
        .next()
        .is_some_and(|character| character.is_ascii_alphabetic() || character == '_')
        && chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// Whether `target` has the form of a relative source import: a path that
/// starts with `.` and names a `.ysa` file.
#[must_use]
pub fn is_relative_import(target: &str) -> bool {
    target.starts_with('.')
        && Path::new(target)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("ysa"))
}

/// Physical directory holding the standard-library sources of one compiler.
///
/// A compiler session resolves this value once and passes it explicitly, inside
/// [`ModuleRoots`], to every component that reads standard-library files.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct StdRoot {
    directory: String,
}

impl StdRoot {
    /// Uses an explicit standard-library directory. A relative directory is
    /// resolved against the current directory.
    #[must_use]
    pub fn new(directory: &Path) -> Self {
        Self {
            directory: absolute_path(directory),
        }
    }

    /// Returns the release layout: a `std/` directory beside the running compiler.
    ///
    /// # Errors
    /// Returns an I/O error when the running executable cannot be located.
    pub fn beside_executable() -> std::io::Result<Self> {
        let executable = std::env::current_exe()?;
        let directory = executable.parent().ok_or_else(|| {
            std::io::Error::other(format!(
                "compiler executable `{}` has no containing directory",
                executable.display()
            ))
        })?;
        Ok(Self::new(&directory.join("std")))
    }

    /// Returns the `std/` directory of the source checkout this compiler was built
    /// from. Only dev and test builds read the checkout; release builds ship
    /// `std/` beside the executable.
    #[cfg(debug_assertions)]
    #[must_use]
    pub fn source_checkout() -> Self {
        Self::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../std"))
    }

    /// Returns the standard library that belongs to this compiler build: the
    /// source checkout for dev and test builds.
    ///
    /// # Errors
    /// This build variant cannot fail; the signature matches release builds.
    #[cfg(debug_assertions)]
    pub fn for_compiler_build() -> std::io::Result<Self> {
        Ok(Self::source_checkout())
    }

    /// Returns the standard library that belongs to this compiler build: the
    /// `std/` directory shipped beside release executables.
    ///
    /// # Errors
    /// Returns an I/O error when the running executable cannot be located.
    #[cfg(not(debug_assertions))]
    pub fn for_compiler_build() -> std::io::Result<Self> {
        Self::beside_executable()
    }

    /// Returns the standard library of this compiler build.
    ///
    /// # Panics
    /// Panics with the I/O error when the running compiler executable cannot be
    /// located, because no module can be compiled without its standard library.
    #[must_use]
    pub fn locate() -> Self {
        Self::for_compiler_build().unwrap_or_else(|error| {
            panic!("failed to locate the standard library of this compiler: {error}")
        })
    }

    /// Returns the normalized absolute standard-library directory.
    #[must_use]
    pub fn directory(&self) -> &str {
        &self.directory
    }

    /// Returns the physical file of a standard-library module identity, or `None`
    /// when the identity does not name a standard-library module.
    #[must_use]
    pub fn module_file(&self, module_path: &str) -> Option<String> {
        let relative = module_path.strip_prefix(STANDARD_LIBRARY_MODULE_PREFIX)?;
        Some(normalize_path(&Path::new(&self.directory).join(relative)))
    }

    /// Returns the physical file of the standard-library entry module.
    #[must_use]
    pub fn entry_file(&self) -> String {
        normalize_path(&Path::new(&self.directory).join(STANDARD_LIBRARY_ENTRY_FILE))
    }
}

/// The directories whose files carry compiler-assigned module identities: the
/// standard library and every package library of one compilation.
///
/// A package directory is the directory of the package's library file. When
/// directories nest, the innermost one names the file; between equal
/// directories the standard library wins, then the alphabetically first alias.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ModuleRoots {
    std: StdRoot,
    packages: BTreeMap<String, PackageRoot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct PackageRoot {
    /// Normalized absolute directory of the library file.
    directory: String,
    /// Normalized absolute library file that `@import("<alias>")` names.
    library_file: String,
}

impl ModuleRoots {
    /// Roots of a compilation without packages.
    #[must_use]
    pub fn new(std: StdRoot) -> Self {
        Self {
            std,
            packages: BTreeMap::new(),
        }
    }

    /// Returns the standard-library root.
    #[must_use]
    pub fn std(&self) -> &StdRoot {
        &self.std
    }

    /// Registers package `alias`, whose library entry module is `library_file`.
    /// A relative file is resolved against the current directory.
    ///
    /// # Errors
    /// Returns a message when `alias` already names a different library file.
    pub fn add_package(&mut self, alias: &str, library_file: &Path) -> Result<(), String> {
        let library_file = absolute_path(library_file);
        if let Some(previous) = self.packages.get(alias) {
            if previous.library_file == library_file {
                return Ok(());
            }
            return Err(format!(
                "package alias `{alias}` names both `{}` and `{library_file}`; an alias must name one package",
                previous.library_file
            ));
        }
        let directory = Path::new(&library_file)
            .parent()
            .map_or_else(String::new, normalize_path);
        self.packages.insert(
            alias.to_owned(),
            PackageRoot {
                directory,
                library_file,
            },
        );
        Ok(())
    }

    /// Returns the package aliases in deterministic order.
    pub fn package_aliases(&self) -> impl Iterator<Item = &str> {
        self.packages.keys().map(String::as_str)
    }

    /// Returns the module identity of the physical `file`.
    #[must_use]
    pub fn module_path_for_file(&self, file: &str) -> String {
        let file = normalize_path(Path::new(file));
        let absolute = absolute_path(Path::new(&file));
        let mut innermost = relative_to(self.std.directory(), &absolute).map(|relative| {
            (
                self.std.directory().len(),
                standard_library_module_path(relative),
            )
        });
        for (alias, package) in &self.packages {
            if let Some(relative) = relative_to(&package.directory, &absolute)
                && innermost
                    .as_ref()
                    .is_none_or(|(length, _)| package.directory.len() > *length)
            {
                innermost = Some((
                    package.directory.len(),
                    format!("{PACKAGE_MODULE_PREFIX}{alias}/{relative}"),
                ));
            }
        }
        innermost.map_or(file, |(_, module_path)| module_path)
    }

    /// Returns the physical file behind a module identity, or `None` for the
    /// builtin module and for a package alias these roots do not register.
    #[must_use]
    pub fn file_for_module_path(&self, module_path: &str) -> Option<String> {
        if let Some(package_path) = module_path.strip_prefix(PACKAGE_MODULE_PREFIX) {
            let (alias, relative) = package_path.split_once('/')?;
            let package = self.packages.get(alias)?;
            return Some(normalize_path(
                &Path::new(&package.directory).join(relative),
            ));
        }
        if is_standard_library_module(module_path) {
            return self.std.module_file(module_path);
        }
        if module_path.starts_with(BUILTIN_MODULE_PREFIX) {
            return None;
        }
        Some(module_path.to_owned())
    }

    /// Returns the module identity `@import("<alias>")` names, or `None` when
    /// these roots register no package `alias`.
    #[must_use]
    pub fn package_module_path(&self, alias: &str) -> Option<String> {
        let package = self.packages.get(alias)?;
        Some(self.module_path_for_file(&package.library_file))
    }

    /// Returns the module identity a relative import `target` names from the
    /// module `current_module_path`, or `None` when the current module has no
    /// physical file.
    #[must_use]
    pub fn relative_import_module_path(
        &self,
        current_module_path: &str,
        target: &str,
    ) -> Option<String> {
        let current_file = self.file_for_module_path(current_module_path)?;
        Some(self.module_path_for_file(&relative_import_file(&current_file, target)))
    }
}

/// Resolves the module an `@import(target)` in `current_module` names. Reports
/// a diagnostic at `span` and returns `None` for an invalid or unknown target.
pub(crate) fn resolve_import_target(
    roots: &ModuleRoots,
    current_module: &ModuleKey,
    target: &str,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<ModuleKey> {
    let module_path = match target {
        "std" => standard_library_source_path().to_owned(),
        "builtin" => builtin_module_path().to_owned(),
        package if is_package_import_name(package) => {
            let Some(module_path) = roots.package_module_path(package) else {
                diagnostics.push(Diagnostic::unknown_package(package, Some(span)));
                return None;
            };
            module_path
        }
        relative if is_relative_import(relative) => {
            let resolved = match current_module {
                ModuleKey::SourcePath(current) => {
                    roots.relative_import_module_path(current, relative)
                }
                ModuleKey::Builtin(_) | ModuleKey::Synthetic(_) => None,
            };
            let Some(module_path) = resolved else {
                diagnostics.push(Diagnostic::invalid_import_path(Some(span)));
                return None;
            };
            module_path
        }
        _ => {
            diagnostics.push(Diagnostic::invalid_import_path(Some(span)));
            return None;
        }
    };
    Some(ModuleKey::SourcePath(module_path.into()))
}

/// Returns the file a relative import names: `target` joined onto the directory
/// of `current_file`, normalized.
#[must_use]
pub fn relative_import_file(current_file: &str, target: &str) -> String {
    let base_dir = Path::new(current_file)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    normalize_path(&base_dir.join(target))
}

/// Normalizes a path lexically, without requiring the file to exist. Leading
/// `..` components of a relative path are kept, and an absolute path never
/// rises above its root.
#[must_use]
pub fn normalize_path(path: &Path) -> String {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match normalized.components().next_back() {
                Some(Component::Normal(_)) => {
                    normalized.pop();
                }
                Some(Component::ParentDir) | None if !normalized.has_root() => {
                    normalized.push("..");
                }
                Some(
                    Component::Prefix(_)
                    | Component::RootDir
                    | Component::CurDir
                    | Component::ParentDir,
                )
                | None => {}
            },
            Component::Normal(part) => normalized.push(part),
            Component::RootDir => normalized.push("/"),
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
        }
    }
    normalized.to_string_lossy().replace('\\', "/")
}

/// Normalizes `path` against the current directory. The empty path, which names
/// no file, stays empty.
///
/// # Panics
/// Panics when a relative path meets an unreadable current directory: no file
/// could then be named consistently.
fn absolute_path(path: &Path) -> String {
    if path.as_os_str().is_empty() {
        return String::new();
    }
    match std::path::absolute(path) {
        Ok(absolute) => normalize_path(&absolute),
        Err(error) => panic!(
            "cannot resolve `{}` against the current directory: {error}",
            path.display()
        ),
    }
}

/// Returns `file` relative to `directory` when the file lies inside it.
fn relative_to<'a>(directory: &str, file: &'a str) -> Option<&'a str> {
    if directory.is_empty() {
        return None;
    }
    let rest = file.strip_prefix(directory)?;
    let relative = if directory.ends_with('/') {
        rest
    } else {
        rest.strip_prefix('/')?
    };
    (!relative.is_empty()).then_some(relative)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots() -> ModuleRoots {
        let mut roots = ModuleRoots::new(StdRoot::new(Path::new("/opt/ysa/std")));
        let added = roots.add_package("demo", Path::new("/work/demo/src/lib.ysa"));
        assert_eq!(added, Ok(()));
        let added = roots.add_package("tools", Path::new("/work/tools/src/tools.ysa"));
        assert_eq!(added, Ok(()));
        roots
    }

    #[test]
    fn std_entry_file_is_the_file_of_the_entry_module_identity() {
        let root = StdRoot::new(Path::new("/opt/ysa/std"));
        assert_eq!(
            Some(root.entry_file()),
            root.module_file(standard_library_source_path())
        );
    }

    #[test]
    fn a_file_has_one_identity_however_an_import_reaches_it() {
        let roots = roots();
        let named = roots.package_module_path("demo");
        let relative = roots.relative_import_module_path("/work/demo/src/main.ysa", "./lib.ysa");
        let physical = Some(roots.module_path_for_file("/work/demo/src/lib.ysa"));
        assert_eq!(named.as_deref(), Some("package:demo/lib.ysa"));
        assert_eq!(relative, named);
        assert_eq!(physical, named);
    }

    #[test]
    fn package_entries_keep_their_file_name() {
        let roots = roots();
        assert_eq!(
            roots.package_module_path("tools").as_deref(),
            Some("package:tools/tools.ysa")
        );
        assert_eq!(
            roots.relative_import_module_path("package:tools/tools.ysa", "./lib.ysa"),
            Some("package:tools/lib.ysa".to_owned())
        );
    }

    #[test]
    fn imports_leaving_a_package_name_the_file_outside_it() {
        let roots = roots();
        assert_eq!(
            roots.relative_import_module_path("package:demo/lib.ysa", "../shared/util.ysa"),
            Some("/work/demo/shared/util.ysa".to_owned())
        );
        assert_eq!(
            roots.relative_import_module_path("package:demo/lib.ysa", "../../tools/src/x.ysa"),
            Some("package:tools/x.ysa".to_owned())
        );
    }

    #[test]
    fn standard_library_files_are_standard_library_modules_from_anywhere() {
        let roots = roots();
        assert_eq!(
            roots.relative_import_module_path("/opt/ysa/app.ysa", "./std/list.ysa"),
            Some("std:/list.ysa".to_owned())
        );
        assert_eq!(
            roots.relative_import_module_path("std:/list.ysa", "./os/linux.ysa"),
            Some("std:/os/linux.ysa".to_owned())
        );
    }

    #[test]
    fn the_innermost_root_names_a_file() {
        let mut roots = roots();
        let added = roots.add_package("vendored", Path::new("/work/demo/src/vendor/lib.ysa"));
        assert_eq!(added, Ok(()));
        assert_eq!(
            roots.module_path_for_file("/work/demo/src/vendor/x.ysa"),
            "package:vendored/x.ysa"
        );
        assert_eq!(
            roots.module_path_for_file("/work/demo/src/x.ysa"),
            "package:demo/x.ysa"
        );
    }

    #[test]
    fn files_outside_every_root_keep_their_path() {
        let roots = roots();
        assert_eq!(roots.module_path_for_file("src/./main.ysa"), "src/main.ysa");
        assert_eq!(
            roots.relative_import_module_path("src/main.ysa", "../lib/x.ysa"),
            Some("lib/x.ysa".to_owned())
        );
        assert_eq!(roots.file_for_module_path(builtin_module_path()), None);
    }

    #[test]
    fn an_alias_names_one_library() {
        let mut roots = roots();
        assert_eq!(
            roots.add_package("demo", Path::new("/work/demo/src/lib.ysa")),
            Ok(())
        );
        assert!(
            roots
                .add_package("demo", Path::new("/elsewhere/lib.ysa"))
                .is_err()
        );
    }

    #[test]
    fn unknown_packages_are_reported_at_the_import() {
        let mut diagnostics = Vec::new();
        let resolved = resolve_import_target(
            &roots(),
            &ModuleKey::SourcePath("src/main.ysa".to_owned().into()),
            "math",
            Span::new(3, 9),
            &mut diagnostics,
        );
        assert_eq!(resolved, None);
        assert!(matches!(
            diagnostics.as_slice(),
            [diagnostic] if diagnostic.span == Some(Span::new(3, 9))
                && matches!(&diagnostic.kind, ysa_diagnostics::DiagnosticKind::UnknownPackage { name } if name == "math")
        ));
    }
}
