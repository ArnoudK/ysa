//! Source-declared native link inputs and artifact linker invocations.

use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

use ysa_db::Database;
use ysa_diagnostics::Diagnostic;
use ysa_sema::{
    ComptimeModuleInput, LinkDirective, LinkDirectiveKind, ModuleKey,
    collect_link_directives_with_modules,
};
use ysa_target::{Target, TargetOs};

use crate::{
    alloc_runtime_usage::{module_uses_alloc_runtime, module_uses_gc_runtime},
    config::resolve_project_manifest_if_present,
    native_validation::validated_mir,
    source::normalize_path,
    toolchain::native_target_triple,
    types::{
        BuildProfile, CompileOutput, NativeBuildError, NativeBuildOptions, NativeLibraryKind,
        NativeToolchain,
    },
};

pub(crate) fn ensure_no_library_file_inputs(
    kind: NativeLibraryKind,
    library_files: &[PathBuf],
) -> Result<(), NativeBuildError> {
    if library_files.is_empty() {
        Ok(())
    } else {
        Err(NativeBuildError::Unsupported(format!(
            "{kind:?} output cannot incorporate @libraryFile inputs; build a shared output or link the final executable"
        )))
    }
}

pub(crate) fn default_library_output_path(
    input_path: &str,
    kind: NativeLibraryKind,
) -> Result<PathBuf, NativeBuildError> {
    let stem = Path::new(input_path)
        .file_stem()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            NativeBuildError::Config(format!(
                "native library input `{input_path}` has no UTF-8 file stem"
            ))
        })?;
    Ok(match kind {
        NativeLibraryKind::Object => PathBuf::from("out").join(stem).with_extension("o"),
        NativeLibraryKind::Static => PathBuf::from("out").join(format!("lib{stem}.a")),
        NativeLibraryKind::Shared => PathBuf::from("out").join(format!("lib{stem}.so")),
    })
}

pub(crate) fn link_relocatable_object(
    toolchain: &NativeToolchain,
    object_paths: &[PathBuf],
    output_path: &Path,
) -> Result<(), NativeBuildError> {
    if let [object] = object_paths {
        fs::copy(object, output_path)?;
        return Ok(());
    }
    let mut command = native_linker_command(toolchain)?;
    command
        .arg("-r")
        .args(object_paths)
        .arg("-o")
        .arg(output_path);
    run_native_output_command(&mut command)
}

pub(crate) fn archive_static_library(
    object_paths: &[PathBuf],
    output_path: &Path,
) -> Result<(), NativeBuildError> {
    let mut command = Command::new("llvm-ar");
    command.arg("rcs").arg(output_path).args(object_paths);
    run_native_output_command(&mut command)
}

pub(crate) fn link_shared_library(
    toolchain: &NativeToolchain,
    object_paths: &[PathBuf],
    declared_objects: &[PathBuf],
    declared_libraries: &[PathBuf],
    runtime_archive: Option<&Path>,
    system_libraries: &[String],
    output_path: &Path,
) -> Result<(), NativeBuildError> {
    let mut command = native_linker_command(toolchain)?;
    command
        .arg("-shared")
        .args(object_paths)
        .args(declared_objects)
        .args(declared_libraries);
    if let Some(runtime_archive) = runtime_archive {
        command.arg(runtime_archive);
    }
    for library in system_libraries {
        command.arg(format!("-l{library}"));
    }
    command.arg("-o").arg(output_path);
    run_native_output_command(&mut command)
}

fn native_linker_command(toolchain: &NativeToolchain) -> Result<Command, NativeBuildError> {
    let mut command = Command::new(&toolchain.linker);
    if linker_accepts_clang_target_flag(&toolchain.linker) {
        command.arg(format!(
            "--target={}",
            native_target_triple(toolchain.target)?
        ));
    }
    if let Some(sysroot) = toolchain.sysroot.as_deref() {
        command.arg(format!("--sysroot={}", sysroot.display()));
    }
    Ok(command)
}

fn run_native_output_command(command: &mut Command) -> Result<(), NativeBuildError> {
    let rendered = std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|argument| argument.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ");
    let output = command.output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(NativeBuildError::LinkFailed {
            command: rendered,
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

pub(crate) fn build_alloc_runtime_for_output(
    output: &CompileOutput,
    options: &NativeBuildOptions,
    kernel_direct: bool,
) -> Result<Option<PathBuf>, NativeBuildError> {
    let mut uses_alloc_runtime = false;
    for source_id in &output.source_ids {
        let mir = validated_mir(&output.db, *source_id)?;
        uses_alloc_runtime |= if kernel_direct {
            module_uses_gc_runtime(&mir)
        } else {
            module_uses_alloc_runtime(&mir)
        };
    }
    if uses_alloc_runtime {
        if kernel_direct {
            build_kernel_gc_runtime_staticlib(options.target, options.profile).map(Some)
        } else {
            build_alloc_runtime_staticlib(options.target, options.profile).map(Some)
        }
    } else {
        Ok(None)
    }
}

pub(crate) fn link_native_executable(
    toolchain: &NativeToolchain,
    object_paths: &[PathBuf],
    link_inputs: &NativeLinkInputs,
    gc_runtime_archive: Option<&Path>,
    shim_path: &Path,
    freestanding: bool,
    executable_path: &Path,
) -> Result<(), NativeBuildError> {
    let target_triple = native_target_triple(toolchain.target)?;
    let mut command = Command::new(&toolchain.linker);
    if linker_accepts_clang_target_flag(&toolchain.linker) {
        command.arg(format!("--target={target_triple}"));
    }
    if let Some(sysroot) = toolchain.sysroot.as_deref() {
        command.arg(format!("--sysroot={}", sysroot.display()));
    }
    if matches!(toolchain.target.os(), TargetOs::Linux) {
        command.arg("-no-pie");
    }
    if freestanding {
        // The program owns startup and every runtime symbol; nothing from the
        // host libc or its start files may leak in.
        command.arg("-nostdlib");
        command.arg("-static");
    } else {
        command.arg(shim_path);
    }
    command.args(object_paths);
    command.args(&link_inputs.object_files);
    command.args(&link_inputs.library_files);
    if let Some(gc_runtime_archive) = gc_runtime_archive {
        command.arg(gc_runtime_archive);
    }
    if freestanding && gc_runtime_archive.is_some() {
        command.arg("-Wl,-T");
        command.arg(kernel_gc_linker_script()?);
    }
    for library in &link_inputs.system_libraries {
        command.arg(format!("-l{library}"));
    }
    command.arg("-o");
    command.arg(executable_path);
    run_native_output_command(&mut command)
}

pub(crate) fn collect_link_directives(
    db: &Database,
    source_ids: &[ysa_db::SourceId],
) -> Result<Vec<LinkDirective>, Vec<Diagnostic>> {
    let mut modules = source_ids
        .iter()
        .map(|source_id| {
            (
                db.parse(*source_id).value,
                db.declared_module(*source_id).value,
            )
        })
        .collect::<Vec<_>>();
    let Some((current, imported_storage)) = modules.split_first_mut() else {
        return Ok(Vec::new());
    };
    let current = ComptimeModuleInput {
        module: &current.0,
        declared: &current.1,
    };
    let imported = imported_storage
        .iter()
        .map(|entry| ComptimeModuleInput {
            module: &entry.0,
            declared: &entry.1,
        })
        .collect::<Vec<_>>();
    let result = collect_link_directives_with_modules(current, &imported);
    if result.diagnostics.is_empty() {
        Ok(result.directives)
    } else {
        Err(result.diagnostics)
    }
}

#[derive(Default)]
pub(crate) struct NativeLinkInputs {
    pub(crate) system_libraries: Vec<String>,
    pub(crate) object_files: Vec<PathBuf>,
    pub(crate) library_files: Vec<PathBuf>,
}

pub(crate) fn collect_native_link_inputs(
    input_path: &str,
    directives: &[LinkDirective],
) -> Result<NativeLinkInputs, NativeBuildError> {
    let project = resolve_project_manifest_if_present(Path::new(input_path))?;
    let mut inputs = NativeLinkInputs::default();
    let mut seen = HashSet::new();
    let mut diagnostics = Vec::new();

    for directive in directives {
        match directive.kind {
            LinkDirectiveKind::SystemLibrary => {
                if seen.insert(directive.name.clone()) {
                    inputs.system_libraries.push(directive.name.clone());
                }
            }
            LinkDirectiveKind::JsModule => {
                diagnostics.push(
                    Diagnostic::native_build_js_module_unsupported(
                        &directive.name,
                        Some(directive.span),
                    )
                    .with_source_path(directive.module_key.display()),
                );
            }
            LinkDirectiveKind::ObjectFile | LinkDirectiveKind::LibraryFile => {
                match resolve_native_link_file(directive, project.as_ref()) {
                    Ok(path) => {
                        if seen.insert(path.to_string_lossy().into_owned()) {
                            if matches!(directive.kind, LinkDirectiveKind::ObjectFile) {
                                inputs.object_files.push(path);
                            } else {
                                inputs.library_files.push(path);
                            }
                        }
                    }
                    Err(reason) => diagnostics.push(
                        Diagnostic::native_link_file_invalid(
                            &directive.name,
                            reason,
                            Some(directive.span),
                        )
                        .with_source_path(directive.module_key.display()),
                    ),
                }
            }
        }
    }

    if diagnostics.is_empty() {
        Ok(inputs)
    } else {
        Err(NativeBuildError::Diagnostics(diagnostics))
    }
}

fn resolve_native_link_file(
    directive: &LinkDirective,
    project: Option<&crate::types::ProjectManifest>,
) -> Result<PathBuf, String> {
    let declared = Path::new(&directive.name);
    if declared.is_absolute() {
        return Err("paths must be relative to the declaring YSA module".to_string());
    }
    let base_dir = match &directive.module_key {
        ModuleKey::SourcePath(source_path) => {
            let source_path = source_path.as_ref();
            if let Some(package_path) = source_path.strip_prefix("package:") {
                let alias = package_path.split('/').next().ok_or_else(|| {
                    "package module identity does not contain an alias".to_string()
                })?;
                let project = project.ok_or_else(|| {
                    format!("package `{alias}` has no containing project manifest")
                })?;
                if alias == project.package_name {
                    project
                        .library
                        .as_ref()
                        .and_then(|library| library.path.parent())
                        .map(Path::to_path_buf)
                        .ok_or_else(|| format!("package `{alias}` has no library target"))?
                } else {
                    project
                        .dependencies
                        .get(alias)
                        .and_then(|dependency| dependency.library_path.parent())
                        .map(Path::to_path_buf)
                        .ok_or_else(|| format!("package dependency `{alias}` is not resolved"))?
                }
            } else {
                Path::new(source_path)
                    .parent()
                    .map(Path::to_path_buf)
                    .ok_or_else(|| {
                        format!("source module `{source_path}` has no containing directory")
                    })?
            }
        }
        ModuleKey::Builtin(name) | ModuleKey::Synthetic(name) => {
            return Err(format!("module `{name}` cannot declare native files"));
        }
    };
    let resolved = PathBuf::from(normalize_path(&base_dir.join(declared)));
    if !resolved.is_file() {
        return Err(format!(
            "resolved path `{}` is not a file",
            resolved.display()
        ));
    }
    Ok(resolved)
}

fn linker_accepts_clang_target_flag(linker: &Path) -> bool {
    linker
        .file_name()
        .and_then(|value| value.to_str())
        .is_some_and(|name| name.contains("clang"))
}

fn build_alloc_runtime_staticlib(
    target: Target,
    profile: BuildProfile,
) -> Result<PathBuf, NativeBuildError> {
    let target_triple = native_target_triple(target)?;
    let workspace_root = workspace_root()?;
    let mut command = Command::new("cargo");
    command.current_dir(&workspace_root);
    command.arg("build");
    command.arg("-p");
    command.arg("ysa-alloc-runtime");
    command.arg("--target");
    command.arg(target_triple);
    if matches!(profile, BuildProfile::Release) {
        command.arg("--release");
    }
    let output = command.output()?;
    if !output.status.success() {
        return Err(NativeBuildError::LinkFailed {
            command: format!(
                "cargo build -p ysa-alloc-runtime --target {}{}",
                target_triple,
                if matches!(profile, BuildProfile::Release) {
                    " --release"
                } else {
                    ""
                }
            ),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    let profile_dir = match profile {
        BuildProfile::Dev => "debug",
        BuildProfile::Release => "release",
    };
    let archive = workspace_root
        .join("target")
        .join(target_triple)
        .join(profile_dir)
        .join("libysa_alloc_runtime.a");
    if !archive.is_file() {
        return Err(NativeBuildError::LinkFailed {
            command: format!(
                "cargo build -p ysa-alloc-runtime --target {}{}",
                target_triple,
                if matches!(profile, BuildProfile::Release) {
                    " --release"
                } else {
                    ""
                }
            ),
            stderr: format!(
                "expected allocator runtime archive `{}` was not produced",
                archive.display()
            ),
        });
    }
    Ok(archive)
}

fn build_kernel_gc_runtime_staticlib(
    target: Target,
    profile: BuildProfile,
) -> Result<PathBuf, NativeBuildError> {
    let target_triple = native_target_triple(target)?;
    let workspace_root = workspace_root()?;
    let runtime_root = workspace_root.join("crates/ysa-kernel-gc-runtime");
    let output_dir = workspace_root
        .join("target/kernel-gc-runtime")
        .join(target_triple)
        .join(match profile {
            BuildProfile::Dev => "debug",
            BuildProfile::Release => "release",
        });
    fs::create_dir_all(&output_dir)?;
    let archive = output_dir.join("libysa_kernel_gc_runtime.a");
    let temporary_dir = output_dir.join(format!(
        ".build-{}-{}",
        std::process::id(),
        KERNEL_GC_BUILD_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    fs::create_dir_all(&temporary_dir)?;
    let temporary_archive = temporary_dir.join("libysa_kernel_gc_runtime.a");
    let source = runtime_root.join("src/lib.rs");
    let mut command = Command::new("rustc");
    command
        .arg(&source)
        .arg("--crate-name")
        .arg("ysa_kernel_gc_runtime")
        .arg("--crate-type")
        .arg("staticlib")
        .arg("--edition")
        .arg("2024")
        .arg("--target")
        .arg(target_triple)
        .arg("-C")
        .arg("panic=abort")
        .arg("-C")
        .arg(if matches!(profile, BuildProfile::Release) {
            "opt-level=3"
        } else {
            "opt-level=1"
        })
        .arg("-D")
        .arg("warnings")
        .arg("-o")
        .arg(&temporary_archive);
    let result = run_native_output_command(&mut command)
        .and_then(|()| fs::rename(&temporary_archive, &archive).map_err(NativeBuildError::from));
    let cleanup = fs::remove_dir_all(&temporary_dir);
    if let Err(error) = result {
        Err(error)
    } else {
        cleanup?;
        Ok(archive)
    }
}

static KERNEL_GC_BUILD_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn kernel_gc_linker_script() -> Result<PathBuf, NativeBuildError> {
    let script = workspace_root()?.join("crates/ysa-kernel-gc-runtime/stackmaps.ld");
    if script.is_file() {
        Ok(script)
    } else {
        Err(NativeBuildError::Config(format!(
            "kernel GC linker script `{}` is missing",
            script.display()
        )))
    }
}

fn workspace_root() -> Result<PathBuf, NativeBuildError> {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            NativeBuildError::Config(
                "ysa-driver manifest directory has no workspace parent".to_string(),
            )
        })
}
