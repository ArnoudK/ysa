//! Build script location, comptime evaluation, and graph interpretation.

use std::path::{Path, PathBuf};

use crate::Database;
use ysa_diagnostics::{Diagnostic, DiagnosticKind, Severity, Span};
use ysa_sema::{
    BuiltinRuntime, ComptimeModuleInput, ComptimeValue, DeclHead,
    evaluate_comptime_proc_with_modules,
};
use ysa_syntax::ItemSyntax;
use ysa_target::Target;

use super::{
    BUILD_SCRIPT_FILE, ProjectBuildConfig, ProjectDependency, ProjectDependencySource,
    ProjectError, ProjectLibrary, ProjectTargetConfig,
    paths::{default_package_name, resolve_source_path, resolve_source_root},
};

use super::graph::interpret_graph;

/// Finds the build script governing a file or directory by walking upward.
pub(crate) fn find_build_script_path(
    db: &Database,
    input_path: &Path,
) -> Result<Option<PathBuf>, ProjectError> {
    let input_path = PathBuf::from(super::normalize_path(&std::path::absolute(input_path)?));
    if is_standard_build_module(&input_path) {
        return Ok(None);
    }
    if input_path
        .file_name()
        .is_some_and(|name| name == BUILD_SCRIPT_FILE)
    {
        return Ok((input_path.is_file()
            || db
                .source_id_for_path(&super::normalize_path(&input_path))
                .is_some())
        .then_some(input_path));
    }
    let mut dir = if input_path.is_dir() {
        input_path
    } else {
        input_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    };
    loop {
        let candidate = dir.join(BUILD_SCRIPT_FILE);
        if !is_standard_build_module(&candidate)
            && (candidate.is_file()
                || db
                    .source_id_for_path(&super::normalize_path(&candidate))
                    .is_some())
        {
            return Ok(Some(candidate));
        }
        let Some(parent) = dir.parent() else {
            return Ok(None);
        };
        dir = parent.to_path_buf();
    }
}

// The compiler's standard build API is a module, not a project build entry.
fn is_standard_build_module(path: &Path) -> bool {
    let standard =
        PathBuf::from(ysa_sema::standard_library_source_path()).with_file_name(BUILD_SCRIPT_FILE);
    std::path::absolute(path)
        .is_ok_and(|path| super::normalize_path(&path) == super::normalize_path(&standard))
}

/// A build graph returned by an evaluated build script.
pub(crate) struct BuildGraph {
    /// Declared package name, empty for the directory-name default.
    pub(crate) name: String,
    pub(crate) checks: crate::BuildChecks,
    /// Declared source root, empty for the `src` default.
    pub(crate) source: String,
    /// Declared test root, empty for the `tests` default.
    pub(crate) tests: String,
    /// Declared executable targets as `(name, path)` pairs.
    pub(crate) executables: Vec<(String, String)>,
    /// Declared library target as `(path, soname)` with an empty soname when unset.
    pub(crate) library: Option<(String, String)>,
    /// Declared dependencies as `(alias, path, git, rev)` tuples.
    pub(crate) dependencies: Vec<(String, String, String, String)>,
    /// Declared default target, empty when unset.
    pub(crate) default_target: String,
    /// Declared default backend, empty when unset.
    pub(crate) backend: String,
    /// Declared default profile, empty when unset.
    pub(crate) profile: String,
    /// Declared per-target options keyed by target key.
    pub(crate) targets: Vec<(String, ProjectTargetConfig)>,
}

impl BuildGraph {
    /// Converts the graph defaults into a build configuration.
    pub(crate) fn build_config(&self) -> ProjectBuildConfig {
        ProjectBuildConfig {
            checks: self.checks,
            default_target: (!self.default_target.is_empty()).then(|| self.default_target.clone()),
            backend: (!self.backend.is_empty()).then(|| self.backend.clone()),
            profile: (!self.profile.is_empty()).then(|| self.profile.clone()),
            targets: self
                .targets
                .iter()
                .cloned()
                .collect::<std::collections::HashMap<String, ProjectTargetConfig>>(),
        }
    }

    /// Resolves the graph library target against the package source root.
    pub(crate) fn resolved_library(&self, source_root: &Path) -> Option<ProjectLibrary> {
        self.library.as_ref().map(|(path, soname)| ProjectLibrary {
            path: resolve_source_path(source_root, Path::new(path)),
            soname: (!soname.is_empty()).then(|| soname.clone()),
        })
    }
}

/// Evaluates the build script at `script_path` and returns its graph.
///
/// The script declares `build :: comptime proc(config: std.build.Config)
/// std.build.Graph`. Evaluation happens in the compile-time interpreter with
/// no filesystem, environment, or network access, so the graph is fully
/// determined by the script source.
///
/// # Errors
///
/// Returns an error when the script cannot be loaded, does not declare a
/// suitable `build` procedure, produces evaluation diagnostics, or returns a
/// malformed graph.
pub(crate) fn evaluate_build_graph(
    db: &mut Database,
    script_path: &Path,
    forbid_git: bool,
) -> Result<BuildGraph, ProjectError> {
    let script_string = script_path.to_str().ok_or_else(|| {
        ProjectError::Config(format!(
            "build script path `{}` is not valid UTF-8",
            script_path.display()
        ))
    })?;
    db.set_runtime(BuiltinRuntime::Hosted);
    let target = Target::host().ok_or_else(|| {
        ProjectError::Config("YSA does not support the current host target".to_string())
    })?;
    db.set_target(target);
    let root_source_id = crate::source_loading::load_source_graph(
        db,
        script_string,
        &mut std::collections::HashSet::new(),
        Some(target),
    )?;
    let root_source = db.lookup_source(root_source_id);
    let sources = std::iter::once(root_source)
        .chain(crate::imported_source_programs_recursive(db, root_source))
        .collect::<Vec<_>>();
    validate_script_syntax(db, &sources)?;
    let module_entries = sources
        .iter()
        .map(|source| {
            (
                std::sync::Arc::clone(&crate::parse_query(db, *source).module),
                crate::declared_module_query(db, *source),
            )
        })
        .collect::<Vec<_>>();
    let root_index = 0;
    let mut module_inputs = Vec::with_capacity(module_entries.len());
    for (module, declared) in &module_entries {
        module_inputs.push(ComptimeModuleInput { module, declared });
    }
    let current = module_inputs.swap_remove(root_index);

    let (root_syntax, root_declared) = &module_entries[root_index];
    let (proc_syntax, proc_head) = build_entry(root_syntax, root_declared, script_path)?;
    let target_type = validate_build_entry(
        db,
        root_source,
        proc_head.decl_id,
        proc_syntax.name_span,
        script_path,
    )?;

    let arguments = vec![ComptimeValue::StructValue(vec![
        (
            "target".to_string(),
            target_enum_value(target, target_type)?,
        ),
        (
            "profile".to_string(),
            ComptimeValue::String("dev".to_string()),
        ),
    ])];
    let evaluation = evaluate_comptime_proc_with_modules(
        current,
        &module_inputs,
        proc_syntax,
        proc_head,
        arguments,
    );
    if !evaluation.diagnostics.is_empty() {
        return Err(ProjectError::Diagnostics(
            evaluation
                .diagnostics
                .into_iter()
                .map(|diagnostic| crate::source::diagnostic_source_path(diagnostic, script_string))
                .collect(),
        ));
    }
    let Some(value) = evaluation.value else {
        return Err(build_script_error(
            script_path,
            proc_syntax.name_span,
            "`build` did not evaluate to a graph".to_string(),
        ));
    };
    let graph = interpret_graph(&value, script_path).map_err(|error| match error {
        ProjectError::Config(message) => {
            build_script_error(script_path, proc_syntax.name_span, message)
        }
        error => error,
    })?;
    check_build_graph(
        db,
        root_source_id,
        script_path,
        proc_syntax.name_span,
        graph,
        forbid_git,
    )
}

fn validate_build_entry(
    db: &Database,
    root_source: crate::SourceProgram,
    decl_id: ysa_sema::DeclId,
    span: Span,
    script_path: &Path,
) -> Result<ysa_sema::AggregateType, ProjectError> {
    let typed = crate::program_graph::build_program_graph(db, root_source, Some(decl_id));
    let diagnostics = typed
        .modules
        .iter()
        .flat_map(|module| {
            module.typed.diagnostics.iter().cloned().map(|diagnostic| {
                crate::source::diagnostic_source_path(diagnostic, &module.source.path(db))
            })
        })
        .collect::<Vec<_>>();
    if !diagnostics.is_empty() {
        return Err(ProjectError::Diagnostics(diagnostics));
    }

    let entry = typed
        .modules
        .iter()
        .find(|module| module.source == root_source)
        .and_then(|module| {
            module
                .typed
                .module
                .decls
                .iter()
                .find_map(|decl| match decl {
                    ysa_sema::Decl::Proc(proc) if proc.decl_id == decl_id => Some(proc),
                    _ => None,
                })
        })
        .ok_or_else(|| {
            build_script_error(
                script_path,
                span,
                "compiler could not type the build entry".into(),
            )
        })?;
    if !entry
        .params
        .first()
        .is_some_and(|param| is_build_type(&param.binding.ty, "Config"))
        || !is_build_type(&entry.return_type, "Graph")
    {
        return Err(build_script_error(
            script_path,
            span,
            "`build` must take `std.build.Config` and return `std.build.Graph`".into(),
        ));
    }

    typed
        .modules
        .iter()
        .flat_map(|module| &module.typed.module.decls)
        .find_map(|decl| {
            let ysa_sema::Decl::Struct(item) = decl else {
                return None;
            };
            let aggregate = ysa_sema::AggregateType {
                decl_id: item.decl_id,
                module_key: Some(item.canonical_path.module.clone()),
                generated_identity: item.generated_identity.clone(),
                name: item.name.clone().into(),
            };
            is_build_type(&ysa_sema::Type::Aggregate(aggregate.clone()), "Target")
                .then_some(aggregate)
        })
        .ok_or_else(|| {
            build_script_error(
                script_path,
                span,
                "compiler could not resolve `std.build.Target`".into(),
            )
        })
}

fn is_build_type(ty: &ysa_sema::Type, name: &str) -> bool {
    let standard =
        PathBuf::from(ysa_sema::standard_library_source_path()).with_file_name(BUILD_SCRIPT_FILE);
    matches!(ty, ysa_sema::Type::Aggregate(aggregate)
        if aggregate.name.as_ref() == name
            && aggregate.generated_identity.is_none()
            && aggregate.module_key.as_ref().is_some_and(|key|
                matches!(key, ysa_sema::ModuleKey::SourcePath(path) if Path::new(path.as_ref()) == standard)))
}

fn check_build_graph(
    db: &mut Database,
    root_source_id: crate::SourceId,
    script_path: &Path,
    span: Span,
    mut graph: BuildGraph,
    forbid_git: bool,
) -> Result<BuildGraph, ProjectError> {
    graph.checks.no_external_dependencies |= forbid_git;
    if graph.checks.no_external_dependencies
        && let Some((alias, _, _, _)) = graph
            .dependencies
            .iter()
            .find(|(_, _, git, _)| !git.is_empty())
    {
        return Err(build_script_error(
            script_path,
            span,
            format!(
                "checks.no_external_dependencies: Git dependency `{alias}` is forbidden; local path packages are allowed"
            ),
        ));
    }
    // Source limits govern the build script too; runtime restrictions do not.
    db.set_build_checks(
        root_source_id,
        crate::BuildChecks {
            forbid_recursion: false,
            ..graph.checks
        },
    );
    let diagnostics = db.source_check_diagnostics(root_source_id);
    if !diagnostics.is_empty() {
        return Err(ProjectError::Diagnostics(diagnostics));
    }
    Ok(graph)
}

fn target_enum_value(
    target: Target,
    tag: ysa_sema::AggregateType,
) -> Result<ComptimeValue, ProjectError> {
    let name = match target.config_name() {
        "x86_64-linux" => "x86_64_linux",
        "aarch64-linux" => "aarch64_linux",
        "x86_64-windows" => "x86_64_windows",
        other => {
            return Err(ProjectError::Unsupported(format!(
                "native target `{other:?}` has no `std.build.Target` enum member"
            )));
        }
    };
    Ok(ComptimeValue::Variant {
        tag,
        name: name.to_string(),
        payload: None,
    })
}

/// Evaluates the dependency build script in `dependency_dir` and resolves its library.
pub(crate) fn resolve_dependency_project(
    db: &mut Database,
    alias: &str,
    dependency_dir: &Path,
    source: ProjectDependencySource,
    forbid_git: bool,
) -> Result<(ProjectDependency, BuildGraph), ProjectError> {
    let script_path = dependency_dir.join(BUILD_SCRIPT_FILE);
    if !script_path.is_file() {
        return Err(ProjectError::Config(format!(
            "dependency `{alias}` at {} has no {BUILD_SCRIPT_FILE}; a dependency must declare a library target",
            dependency_dir.display()
        )));
    }
    let graph = evaluate_build_graph(db, &script_path, forbid_git)?;
    let package_name = default_package_name(&graph.name, dependency_dir);
    super::paths::validate_package_name(&package_name, &script_path)?;
    let library_path = graph
        .library
        .as_ref()
        .map(|(path, _)| path.clone())
        .ok_or_else(|| {
            ProjectError::Config(format!(
                "dependency `{alias}` at {} must declare a library target",
                dependency_dir.display()
            ))
        })?;
    let source_root = resolve_source_root(dependency_dir, &graph.source);
    Ok((
        ProjectDependency {
            package_name,
            script_path,
            library_path: resolve_source_path(&source_root, Path::new(&library_path)),
            source,
            checks: graph.checks,
        },
        graph,
    ))
}

/// Returns the effective package name, defaulting to the directory name.
pub(crate) fn effective_package_name(graph: &BuildGraph, project_dir: &Path) -> String {
    default_package_name(&graph.name, project_dir)
}

fn validate_script_syntax(
    db: &Database,
    sources: &[crate::SourceProgram],
) -> Result<(), ProjectError> {
    let mut diagnostics = Vec::new();
    for source in sources {
        diagnostics.extend(
            crate::parse_query(db, *source)
                .diagnostics
                .iter()
                .cloned()
                .map(|diagnostic| diagnostic.with_source_path(source.path(db))),
        );
    }
    if !diagnostics.is_empty() {
        return Err(ProjectError::Diagnostics(diagnostics));
    }

    Ok(())
}

fn build_script_error(script_path: &Path, span: Span, message: String) -> ProjectError {
    ProjectError::Diagnostics(vec![Diagnostic {
        severity: Severity::Error,
        kind: DiagnosticKind::InvalidBuildScript {
            message: message.clone(),
        },
        message,
        span: Some(span),
        source_path: Some(script_path.to_string_lossy().into_owned()),
    }])
}

fn build_entry<'a>(
    root_syntax: &'a ysa_syntax::ModuleSyntax,
    root_declared: &'a ysa_sema::DeclaredModule,
    script_path: &Path,
) -> Result<(&'a ysa_syntax::ProcSyntax, &'a ysa_sema::ProcHead), ProjectError> {
    let mut entries = root_syntax.items.iter().filter_map(build_proc);
    let Some(proc_syntax) = entries.next() else {
        return Err(build_script_error(
            script_path,
            Span::new(0, 0),
            "declare `build :: comptime proc(config: std.build.Config) std.build.Graph`"
                .to_string(),
        ));
    };
    if let Some(duplicate) = entries.next() {
        return Err(build_script_error(
            script_path,
            duplicate.name_span,
            "duplicate `build` procedure; declare exactly one build entry".to_string(),
        ));
    }
    let Some(DeclHead::Proc(proc_head)) = root_declared.source_heads.iter().find(|head| {
        matches!(
            head,
            DeclHead::Proc(head)
                if head.name == proc_syntax.name && head.source_name.span == proc_syntax.name_span
        )
    }) else {
        return Err(ProjectError::Config(format!(
            "compiler could not associate `build` in {} with its declaration",
            script_path.display()
        )));
    };
    if !proc_head.comptime {
        return Err(build_script_error(
            script_path,
            proc_syntax.name_span,
            "`build` must be a `comptime proc`".to_string(),
        ));
    }
    if proc_head.params.len() != 1 {
        return Err(build_script_error(
            script_path,
            proc_syntax.name_span,
            "`build` must take exactly one `Config` parameter".to_string(),
        ));
    }

    Ok((proc_syntax, proc_head))
}

fn build_proc(item: &ItemSyntax) -> Option<&ysa_syntax::ProcSyntax> {
    match item {
        ItemSyntax::Public { item, .. } => build_proc(item),
        ItemSyntax::Proc(proc) if proc.name == "build" => Some(proc),
        _ => None,
    }
}
