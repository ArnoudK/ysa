//! Source loading and compiler query pipeline.

use std::{collections::HashSet, path::Path, time::Instant};

use ysa_db::{Database, SourceId};
use ysa_sema::{BuiltinRuntime, builtin_module_path, package_source_path};
use ysa_target::Target;

use crate::{
    alloc_metrics::allocation_metrics,
    input::{BuildInput, IntoBuildInput},
    source::{
        load_package_source_graph, load_source_graph, load_test_source_graph, normalize_path,
    },
    types::{CompileMetrics, CompileOutput, NativeBuildError, ProjectManifest},
};

/// Compiles in-memory text as the root module of a program without a project.
///
/// The text goes through the same pipeline as [`compile_path`]: its imports load from disk
/// relative to `path`, and source checks run on every loaded module.
///
/// # Errors
///
/// Returns an error when the host is unsupported or an imported source cannot be read.
pub fn compile_text(
    path: impl Into<String>,
    text: impl AsRef<str>,
) -> Result<CompileOutput, NativeBuildError> {
    let target = analysis_host_target()?;
    compile_root(
        new_database(target, BuiltinRuntime::Hosted),
        target,
        &BuildInput::detached(path),
        RootSource::Text(text.as_ref()),
    )
}

/// Compiles a source file, with its project, for the host target.
///
/// # Errors
///
/// Returns [`NativeBuildError::Diagnostics`] with located diagnostics when the
/// enclosing project's `build.ysa` is invalid, and an I/O error
/// when the root source or one of its imports cannot be read.
pub fn compile_path(input: impl IntoBuildInput) -> Result<CompileOutput, NativeBuildError> {
    compile_path_for_target(input, analysis_host_target()?)
}

/// The host target for front-end analysis, which also covers hosts that cannot link natively.
fn analysis_host_target() -> Result<Target, NativeBuildError> {
    Target::host().ok_or_else(|| {
        NativeBuildError::Unsupported(format!(
            "YSA does not support host `{}-{}`",
            std::env::consts::ARCH,
            std::env::consts::OS
        ))
    })
}

/// Compiles a source file, with its project, for `target`.
///
/// # Errors
///
/// Returns [`NativeBuildError::Diagnostics`] with located diagnostics when the
/// enclosing project's `build.ysa` is invalid, and an I/O error
/// when the root source or one of its imports cannot be read.
pub fn compile_path_for_target(
    input: impl IntoBuildInput,
    target: Target,
) -> Result<CompileOutput, NativeBuildError> {
    let input = input.into_build_input()?;
    compile_root(
        new_database(target, BuiltinRuntime::Hosted),
        target,
        &input,
        RootSource::File,
    )
}

/// Where the root module's text comes from.
#[derive(Clone, Copy)]
pub(crate) enum RootSource<'a> {
    /// Read the root module from its path.
    File,
    /// Compile in-memory text under the root path.
    Text(&'a str),
    /// Compile the given root text with one declaration test selected as the entry.
    Test {
        /// Root module text.
        text: &'a str,
        /// Display name of the selected test.
        name: &'a str,
    },
}

/// Creates a database for one target and runtime. Both stay fixed for the database's lifetime
/// so that a reused database keeps every unaffected query result.
pub(crate) fn new_database(target: Target, runtime: BuiltinRuntime) -> Database {
    let mut db = Database::new();
    db.set_target(target);
    db.set_runtime(runtime);
    db
}

/// The single compile pipeline: loads the project packages and the root graph into `db`, then
/// runs every source, project, and MIR check. `db` may hold sources from an earlier compile
/// of the same root; only the modules reachable from this root are compiled.
pub(crate) fn compile_root(
    mut db: Database,
    target: Target,
    input: &BuildInput,
    root: RootSource<'_>,
) -> Result<CompileOutput, NativeBuildError> {
    let allocation_started = allocation_metrics();
    let root_path = normalize_path(Path::new(input.path()));
    let mut visited = HashSet::new();
    if let Some(project) = input.project() {
        load_project_packages(&mut db, project, input, target, &mut visited)?;
    }
    let source_id = match root {
        RootSource::File => load_source_graph(&mut db, &root_path, &mut visited, Some(target))?,
        RootSource::Text(text) => {
            match db.source_id_for_path(&root_path) {
                Some(id) if db.source(id).text != text => db.update_source(id, text),
                Some(_) => {}
                None => {
                    db.insert_source(root_path.clone(), text);
                }
            }
            load_source_graph(&mut db, &root_path, &mut visited, Some(target))?
        }
        RootSource::Test { text, name } => {
            load_test_source_graph(&mut db, &root_path, text, name, &mut visited, Some(target))?
        }
    };
    if let Some(project) = input.project() {
        db.set_project_checks(source_id, project);
    }
    let source_ids = compiled_source_ids(&db, &visited);
    let mut output = analyze(db, source_id, source_ids);
    output.metrics.allocations = allocation_metrics().delta_since(allocation_started);
    Ok(output)
}

fn load_project_packages(
    db: &mut Database,
    project: &ProjectManifest,
    input: &BuildInput,
    target: Target,
    visited: &mut HashSet<String>,
) -> Result<(), NativeBuildError> {
    if let Some(library) = &project.library
        && !input.names(&library.path)
    {
        load_package_source_graph(
            db,
            &library.path,
            &package_source_path(&project.package_name),
            visited,
            Some(target),
        )?;
    }
    for (alias, dependency) in &project.dependencies {
        load_package_source_graph(
            db,
            &dependency.library_path,
            &package_source_path(alias),
            visited,
            Some(target),
        )?;
    }
    Ok(())
}

/// The modules of this compile in database order: everything loaded for this root, plus the
/// compiler-generated builtin module.
fn compiled_source_ids(db: &Database, visited: &HashSet<String>) -> Vec<SourceId> {
    let compiled = visited
        .iter()
        .map(String::as_str)
        .chain([builtin_module_path()])
        .filter_map(|path| db.source_id_for_path(path))
        .collect::<HashSet<_>>();
    db.all_source_ids()
        .into_iter()
        .filter(|source_id| compiled.contains(source_id))
        .collect()
}

fn analyze(db: Database, source_id: SourceId, source_ids: Vec<SourceId>) -> CompileOutput {
    let source = db.source(source_id);
    let syntax = db.parse(source_id).value;
    let typed = db.typed_module(source_id).value;
    let mut diagnostics = source_ids
        .iter()
        .flat_map(|source_id| db.diagnostics(*source_id))
        .collect::<Vec<_>>();
    if !diagnostics.is_empty() {
        diagnostics.extend(db.source_check_diagnostics(source_id));
    }
    let mut metrics = CompileMetrics::default();
    let mir = if diagnostics.is_empty() {
        let mir_pipeline_started = Instant::now();
        diagnostics.extend(db.mir_diagnostics(source_id));
        let mir = if diagnostics.is_empty() {
            db.mir(source_id).value.inspect(|mir| {
                metrics.mir_stats = Some(mir.stats());
            })
        } else {
            None
        };
        metrics.mir_pipeline_duration = Some(mir_pipeline_started.elapsed());
        mir
    } else {
        None
    };
    CompileOutput {
        db,
        source_id,
        source_ids,
        source,
        syntax,
        typed,
        mir,
        metrics,
        diagnostics,
    }
}
