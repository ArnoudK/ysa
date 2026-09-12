//! Source loading and compiler query pipeline.

use std::{collections::HashSet, path::Path, time::Instant};

use ysa_db::Database;
use ysa_sema::BuiltinRuntime;
use ysa_sema::package_source_path;
use ysa_target::Target;

use crate::{
    alloc_metrics::allocation_metrics,
    config::resolve_project_if_present,
    source::{
        load_package_source_graph, load_source_graph, load_test_source_graph, normalize_path,
    },
    types::{CompileMetrics, CompileOutput, NativeBuildError, ProjectManifest},
};

/// Performs the driver `compile_text` operation.
///
/// # Errors
///
/// Returns an I/O error when the standard library source graph cannot be loaded.
pub fn compile_text(
    path: impl Into<String>,
    text: impl Into<String>,
) -> Result<CompileOutput, std::io::Error> {
    let allocation_started = allocation_metrics();
    let (db, source_id) = Database::from_source(path, text)?;
    let source_ids = db.all_source_ids();
    let source = db.source(source_id).clone();
    let syntax = db.parse(source_id).value;
    let typed = db.typed_module(source_id).value;
    let mut diagnostics = db.diagnostics(source_id);
    let mut metrics = CompileMetrics::default();
    let mir = if diagnostics.is_empty() {
        let mir_pipeline_started = Instant::now();
        let result = db.mir(source_id);
        metrics.mir_pipeline_duration = Some(mir_pipeline_started.elapsed());
        diagnostics = result.diagnostics;
        if diagnostics.is_empty() {
            result.value.inspect(|mir| {
                metrics.mir_stats = Some(mir.stats());
            })
        } else {
            None
        }
    } else {
        None
    };

    metrics.allocations = allocation_metrics().delta_since(allocation_started);

    Ok(CompileOutput {
        db,
        source_id,
        source_ids,
        source,
        syntax,
        typed,
        mir,
        metrics,
        diagnostics,
    })
}

/// Performs the driver `compile_path` operation.
///
/// # Errors
///
/// Returns an I/O error when the root source or one of its imports cannot be read.
pub fn compile_path(path: impl Into<String>) -> Result<CompileOutput, std::io::Error> {
    compile_path_with_target(path, None)
}

/// Performs the driver `compile_path_for_target` operation.
///
/// # Errors
///
/// Returns an I/O error when the root source or one of its imports cannot be read.
pub fn compile_path_for_target(
    path: impl Into<String>,
    target: Target,
) -> Result<CompileOutput, std::io::Error> {
    compile_path_with_target(path, Some(target))
}

fn compile_path_with_target(
    path: impl Into<String>,
    target: Option<Target>,
) -> Result<CompileOutput, std::io::Error> {
    let path = path.into();
    let target = target.or_else(Target::host).ok_or_else(|| {
        std::io::Error::other(format!(
            "YSA does not support host `{}-{}`",
            std::env::consts::ARCH,
            std::env::consts::OS
        ))
    })?;
    let project = resolve_project_if_present(Path::new(&path))
        .map_err(|error| native_build_error_as_io(&error))?;
    compile_path_source_with_target(
        &path,
        None,
        Some(target),
        BuiltinRuntime::Hosted,
        project.as_ref(),
    )
}

pub(crate) fn compile_path_source_with_target(
    path: &str,
    root_source: Option<(&str, &str)>,
    target: Option<Target>,
    runtime: BuiltinRuntime,
    project: Option<&ProjectManifest>,
) -> Result<CompileOutput, std::io::Error> {
    let allocation_started = allocation_metrics();
    let root_path = normalize_path(Path::new(&path));
    let mut db = Database::new();
    if let Some(target) = target {
        db.set_target(target);
    }
    db.set_runtime(runtime);
    let mut visited = HashSet::new();
    if let Some(project) = project {
        if let Some(library) = &project.library
            && normalize_path(&library.path) != root_path
        {
            load_package_source_graph(
                &mut db,
                &library.path,
                &package_source_path(&project.package_name),
                &mut visited,
                target,
            )?;
        }
        for (alias, dependency) in &project.dependencies {
            load_package_source_graph(
                &mut db,
                &dependency.library_path,
                &package_source_path(alias),
                &mut visited,
                target,
            )?;
        }
    }
    let source_id = match root_source {
        Some((source, name)) => {
            load_test_source_graph(&mut db, &root_path, source, name, &mut visited, target)?
        }
        None => load_source_graph(&mut db, &root_path, &mut visited, target)?,
    };
    if let Some(project) = project {
        db.set_project_checks(source_id, project);
    }
    let source_ids = db.all_source_ids();
    let source = db.source(source_id).clone();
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
        let mir_diagnostics = db.mir_diagnostics(source_id);
        diagnostics.extend(mir_diagnostics);
        if diagnostics.is_empty() {
            let mir = db.mir(source_id).value;
            metrics.mir_pipeline_duration = Some(mir_pipeline_started.elapsed());
            mir.inspect(|mir| {
                metrics.mir_stats = Some(mir.stats());
            })
        } else {
            metrics.mir_pipeline_duration = Some(mir_pipeline_started.elapsed());
            None
        }
    } else {
        None
    };

    metrics.allocations = allocation_metrics().delta_since(allocation_started);

    Ok(CompileOutput {
        db,
        source_id,
        source_ids,
        source,
        syntax,
        typed,
        mir,
        metrics,
        diagnostics,
    })
}

fn native_build_error_as_io(error: &NativeBuildError) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string())
}
