use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use ysa_backend_llvm::{
    CodegenOptions, ExecutionPlan, LlvmCodeModel, LlvmRelocationModel, emit_object,
};
use ysa_db::Database;
use ysa_diagnostics::Diagnostic;
use ysa_mir::{MirModule, Rvalue, Statement};
use ysa_sema::{
    AbiKind, AllocatorKind, ComptimeModuleInput, LinkDirective, LinkDirectiveKind, ModuleKey,
    Value, collect_link_directives_with_modules, package_source_path,
    validate_native_c_extern_proc_signature,
};
use ysa_target::{Target, TargetOs};

use crate::{
    alloc_metrics::allocation_metrics,
    config::{
        load_project_config_for_input, merge_llvm_options, merge_toolchain_options,
        resolve_llvm_target_options, resolve_project_manifest_if_present, target_config_key,
    },
    entry::{build_entry_shim, validate_native_entry},
    source::{
        load_package_source_graph, load_source_graph, load_source_graph_with_source, normalize_path,
    },
    types::{
        BackendKind, BuildProfile, CompileMetrics, CompileOutput, NativeBuildArtifact,
        NativeBuildDefaults, NativeBuildError, NativeBuildMetrics, NativeBuildOptions,
        NativeLibraryArtifact, NativeLibraryKind, NativeLlvmOptions, NativeRunner, NativeToolchain,
        NativeToolchainOptions,
    },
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
    compile_path_source_with_target(&path, None, target)
}

fn compile_path_source_with_target(
    path: &str,
    root_source: Option<&str>,
    target: Option<Target>,
) -> Result<CompileOutput, std::io::Error> {
    let allocation_started = allocation_metrics();
    let root_path = normalize_path(Path::new(&path));
    let mut db = Database::new();
    if let Some(target) = target {
        db.set_target(target);
    }
    let mut visited = HashSet::new();
    if let Some(project) = resolve_project_manifest_if_present(Path::new(&root_path))
        .map_err(|error| native_build_error_as_io(&error))?
    {
        if let Some(library) = project.library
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
        for (alias, dependency) in project.dependencies {
            load_package_source_graph(
                &mut db,
                &dependency.library_path,
                &package_source_path(&alias),
                &mut visited,
                target,
            )?;
        }
    }
    let source_id = match root_source {
        Some(source) => {
            load_source_graph_with_source(&mut db, &root_path, source, &mut visited, target)?
        }
        None => load_source_graph(&mut db, &root_path, &mut visited, target)?,
    };
    let source_ids = db.all_source_ids();
    let source = db.source(source_id).clone();
    let syntax = db.parse(source_id).value;
    let typed = db.typed_module(source_id).value;
    let mut diagnostics = source_ids
        .iter()
        .flat_map(|source_id| db.diagnostics(*source_id))
        .collect::<Vec<_>>();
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

/// Performs the driver `build_defaults_for_input` operation.
///
/// # Errors
///
/// Returns an error when project configuration is invalid or the host target is unsupported.
pub fn build_defaults_for_input(input_path: &str) -> Result<NativeBuildDefaults, NativeBuildError> {
    let project_config = load_project_config_for_input(input_path)?;
    let build = project_config
        .as_ref()
        .map(|config| &config.build)
        .cloned()
        .unwrap_or_default();
    let target = match build.default_target.as_deref() {
        Some(value) => parse_target_name(value).ok_or_else(|| {
            NativeBuildError::Config(format!("unknown build.default_target `{value}`"))
        })?,
        None => host_target()?,
    };
    let backend = match build.backend.as_deref() {
        Some(value) => parse_backend_name(value)
            .ok_or_else(|| NativeBuildError::Config(format!("unknown build.backend `{value}`")))?,
        None => BackendKind::Llvm,
    };
    let profile = match build.profile.as_deref() {
        Some(value) => parse_profile_name(value)
            .ok_or_else(|| NativeBuildError::Config(format!("unknown build.profile `{value}`")))?,
        None => BuildProfile::Dev,
    };

    Ok(NativeBuildDefaults {
        target,
        backend,
        profile,
    })
}

/// Performs the driver `build_native_executable` operation.
///
/// # Errors
///
/// Returns an error for invalid configuration, source diagnostics, unsupported native ABI
/// constructs, backend failures, I/O failures, or linker failures.
pub fn build_native_executable(
    input_path: &str,
    options: &NativeBuildOptions,
) -> Result<NativeBuildArtifact, NativeBuildError> {
    build_native_executable_impl(input_path, None, options)
}

/// Builds an executable using an in-memory replacement for the root source file.
/// Relative imports, project configuration, and dependency identities still use `input_path`.
///
/// # Errors
///
/// Returns the same structured failures as [`build_native_executable`].
pub fn build_native_executable_from_source(
    input_path: &str,
    source: &str,
    options: &NativeBuildOptions,
) -> Result<NativeBuildArtifact, NativeBuildError> {
    build_native_executable_impl(input_path, Some(source), options)
}

fn build_native_executable_impl(
    input_path: &str,
    root_source: Option<&str>,
    options: &NativeBuildOptions,
) -> Result<NativeBuildArtifact, NativeBuildError> {
    let PreparedNativeModules {
        output,
        llvm: merged_llvm,
        toolchain,
        link_inputs,
    } = prepare_native_modules(input_path, root_source, options)?;
    let main_mir = output.mir.as_ref().ok_or_else(|| {
        NativeBuildError::Unsupported(
            "compilation completed without diagnostics but produced no MIR".to_string(),
        )
    })?;
    validate_native_entry(main_mir)?;

    let executable_path = match &options.output_path {
        Some(path) => path.clone(),
        None => default_output_path(input_path, options.target)?,
    };
    let object_path = executable_path.with_extension(native_object_extension(options.target)?);
    if let Some(parent) = object_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let main = main_mir
        .functions
        .iter()
        .find(|function| function.name == "main")
        .ok_or_else(|| NativeBuildError::Unsupported("no `main` procedure found".to_string()))?;
    let shim_source = build_entry_shim(main)?;
    let temp_dir = unique_temp_dir("ysa-native")?;
    fs::create_dir_all(&temp_dir)?;
    let shim_path = temp_dir.join("entry.c");
    fs::write(&shim_path, shim_source)?;
    let alloc_runtime_archive = build_alloc_runtime_for_output(&output, options)?;
    let object_emission_started = Instant::now();
    let cache_dir = native_object_cache_dir(input_path)?;
    let (object_paths, object_cache_hits) = emit_native_objects(
        &output,
        options,
        &merged_llvm,
        &object_path,
        &temp_dir,
        cache_dir.as_deref(),
    )?;
    let object_emission_duration = object_emission_started.elapsed();

    let link_started = Instant::now();
    link_native_executable(
        &toolchain,
        &object_paths,
        &link_inputs,
        alloc_runtime_archive.as_deref(),
        &shim_path,
        &executable_path,
    )?;
    let link_duration = link_started.elapsed();

    Ok(NativeBuildArtifact {
        execution_plan: build_execution_plan(&toolchain, &executable_path),
        executable_path,
        object_path,
        metrics: NativeBuildMetrics {
            compile: output.metrics,
            object_emission_duration,
            link_duration,
            object_count: object_paths.len(),
            object_cache_hits,
        },
    })
}

struct PreparedNativeModules {
    output: CompileOutput,
    llvm: NativeLlvmOptions,
    toolchain: NativeToolchain,
    link_inputs: NativeLinkInputs,
}

fn prepare_native_modules(
    input_path: &str,
    root_source: Option<&str>,
    options: &NativeBuildOptions,
) -> Result<PreparedNativeModules, NativeBuildError> {
    let project_config = load_project_config_for_input(input_path)?;
    let target_config_key = target_config_key(options.target)?;
    let project_target = project_config
        .as_ref()
        .and_then(|config| config.targets.get(target_config_key));
    if let Some(project_backend) = project_target.and_then(|config| config.backend.as_deref()) {
        let configured = parse_backend_name(project_backend).ok_or_else(|| {
            NativeBuildError::Config(format!(
                "unknown backend `{project_backend}` for target `{target_config_key}`"
            ))
        })?;
        if configured != options.backend {
            return Err(NativeBuildError::Unsupported(format!(
                "target `{target_config_key}` is configured for backend `{project_backend}`, but build requested `{:?}`",
                options.backend
            )));
        }
    }
    let merged_toolchain = merge_toolchain_options(project_target, &options.toolchain);
    let merged_llvm = merge_llvm_options(project_target, &options.llvm)?;
    let toolchain = resolve_toolchain(options.target, &merged_toolchain)?;
    let output = compile_path_source_with_target(input_path, root_source, Some(options.target))?;
    if !output.diagnostics.is_empty() {
        return Err(NativeBuildError::Diagnostics(output.diagnostics));
    }
    output.mir.as_ref().ok_or_else(|| {
        NativeBuildError::Unsupported(
            "compilation completed without diagnostics but produced no MIR".to_string(),
        )
    })?;
    let native_c_extern_signature_diagnostics =
        validate_native_c_extern_signatures(&output.db, &output.source_ids, options.target);
    if !native_c_extern_signature_diagnostics.is_empty() {
        return Err(NativeBuildError::Diagnostics(
            native_c_extern_signature_diagnostics,
        ));
    }

    let link_directives = collect_link_directives(&output.db, &output.source_ids, options.target)
        .map_err(NativeBuildError::Diagnostics)?;
    let link_inputs = collect_native_link_inputs(input_path, &link_directives)?;

    Ok(PreparedNativeModules {
        output,
        llvm: merged_llvm,
        toolchain,
        link_inputs,
    })
}

fn native_object_cache_dir(input_path: &str) -> Result<Option<PathBuf>, NativeBuildError> {
    Ok(resolve_project_manifest_if_present(Path::new(input_path))?
        .and_then(|project| project.manifest_path.parent().map(Path::to_path_buf))
        .map(|project_dir| project_dir.join(".ysa/cache/objects")))
}

/// Builds a relocatable object, static archive, or shared object without requiring `main`.
///
/// # Errors
///
/// Returns an error for invalid configuration, source diagnostics, backend failures, I/O
/// failures, or a failed archiver/linker invocation.
pub fn build_native_library(
    input_path: &str,
    kind: NativeLibraryKind,
    options: &NativeBuildOptions,
) -> Result<NativeLibraryArtifact, NativeBuildError> {
    let PreparedNativeModules {
        output,
        mut llvm,
        toolchain,
        link_inputs,
    } = prepare_native_modules(input_path, None, options)?;
    if matches!(kind, NativeLibraryKind::Shared) && llvm.reloc_model.is_none() {
        llvm.reloc_model = Some(LlvmRelocationModel::Pic);
    }
    let output_path = options
        .output_path
        .clone()
        .unwrap_or_else(|| default_library_output_path(input_path, kind));
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp_dir = unique_temp_dir("ysa-native-library")?;
    fs::create_dir_all(&temp_dir)?;
    let root_object_path =
        temp_dir.join(format!("root.{}", native_object_extension(options.target)?));
    let object_emission_started = Instant::now();
    let cache_dir = native_object_cache_dir(input_path)?;
    let (object_paths, object_cache_hits) = emit_native_objects(
        &output,
        options,
        &llvm,
        &root_object_path,
        &temp_dir,
        cache_dir.as_deref(),
    )?;
    let object_emission_duration = object_emission_started.elapsed();
    let runtime_archive = if matches!(kind, NativeLibraryKind::Shared) {
        build_alloc_runtime_for_output(&output, options)?
    } else {
        None
    };
    let link_started = Instant::now();
    match kind {
        NativeLibraryKind::Object => {
            ensure_no_library_file_inputs(kind, &link_inputs.library_files)?;
            let mut inputs = object_paths.clone();
            inputs.extend(link_inputs.object_files.iter().cloned());
            link_relocatable_object(&toolchain, &inputs, &output_path)?;
        }
        NativeLibraryKind::Static => {
            ensure_no_library_file_inputs(kind, &link_inputs.library_files)?;
            let mut inputs = object_paths.clone();
            inputs.extend(link_inputs.object_files.iter().cloned());
            archive_static_library(&inputs, &output_path)?;
        }
        NativeLibraryKind::Shared => link_shared_library(
            &toolchain,
            &object_paths,
            &link_inputs.object_files,
            &link_inputs.library_files,
            runtime_archive.as_deref(),
            &link_inputs.system_libraries,
            &output_path,
        )?,
    }
    let link_duration = link_started.elapsed();
    Ok(NativeLibraryArtifact {
        output_path,
        metrics: NativeBuildMetrics {
            compile: output.metrics,
            object_emission_duration,
            link_duration,
            object_count: object_paths.len(),
            object_cache_hits,
        },
    })
}

fn ensure_no_library_file_inputs(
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

fn default_library_output_path(input_path: &str, kind: NativeLibraryKind) -> PathBuf {
    let stem = Path::new(input_path)
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("library");
    match kind {
        NativeLibraryKind::Object => PathBuf::from("out").join(stem).with_extension("o"),
        NativeLibraryKind::Static => PathBuf::from("out").join(format!("lib{stem}.a")),
        NativeLibraryKind::Shared => PathBuf::from("out").join(format!("lib{stem}.so")),
    }
}

fn link_relocatable_object(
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

fn archive_static_library(
    object_paths: &[PathBuf],
    output_path: &Path,
) -> Result<(), NativeBuildError> {
    let mut command = Command::new("llvm-ar");
    command.arg("rcs").arg(output_path).args(object_paths);
    run_native_output_command(&mut command)
}

fn link_shared_library(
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

fn build_alloc_runtime_for_output(
    output: &CompileOutput,
    options: &NativeBuildOptions,
) -> Result<Option<PathBuf>, NativeBuildError> {
    let mut uses_alloc_runtime = false;
    for source_id in &output.source_ids {
        let mir = validated_mir(&output.db, *source_id)?;
        uses_alloc_runtime |= module_uses_alloc_runtime(&mir);
    }
    if uses_alloc_runtime {
        build_alloc_runtime_staticlib(options.target, options.profile).map(Some)
    } else {
        Ok(None)
    }
}

fn emit_native_objects(
    output: &CompileOutput,
    options: &NativeBuildOptions,
    llvm: &NativeLlvmOptions,
    root_object_path: &Path,
    temp_dir: &Path,
    cache_dir: Option<&Path>,
) -> Result<(Vec<PathBuf>, usize), NativeBuildError> {
    let object_extension = native_object_extension(options.target)?;
    let mut object_paths = Vec::with_capacity(output.source_ids.len());
    let mut cache_hits = 0;
    let build_key = native_build_cache_key(output, options, llvm);
    if let Some(cache_dir) = cache_dir {
        fs::create_dir_all(cache_dir)?;
    }
    for source_id in &output.source_ids {
        let mir = validated_mir(&output.db, *source_id)?;
        let source_path = &output.db.source(*source_id).path;
        let object_output_path = if *source_id == output.source_id {
            root_object_path.to_path_buf()
        } else {
            let stem = Path::new(source_path)
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("module");
            temp_dir.join(stem).with_extension(object_extension)
        };
        let cache_path = cache_dir.map(|cache_dir| {
            let source_key = stable_hash_bytes(source_path.as_bytes());
            cache_dir.join(format!(
                "{build_key:016x}-{source_key:016x}.{object_extension}"
            ))
        });
        if let Some(cache_path) = cache_path.as_ref()
            && cache_path.is_file()
        {
            cache_hits += 1;
            if *source_id == output.source_id {
                fs::copy(cache_path, &object_output_path)?;
                object_paths.push(object_output_path);
            } else {
                object_paths.push(cache_path.clone());
            }
            continue;
        }
        let object = match options.backend {
            BackendKind::Llvm => emit_object(
                &mir,
                &CodegenOptions {
                    target: options.target,
                    emit_ir: false,
                    optimize: matches!(options.profile, BuildProfile::Release),
                    llvm: resolve_llvm_target_options(llvm),
                },
            )
            .map_err(|failure| persist_backend_failure(failure, &object_output_path))?,
        };
        if let Some(cache_path) = cache_path {
            let temporary = cache_path.with_extension(format!(
                "{}.{}.tmp",
                object_extension,
                std::process::id()
            ));
            fs::write(&temporary, &object)?;
            fs::rename(&temporary, &cache_path)?;
            if *source_id == output.source_id {
                fs::copy(&cache_path, &object_output_path)?;
                object_paths.push(object_output_path);
            } else {
                object_paths.push(cache_path);
            }
        } else {
            fs::write(&object_output_path, object)?;
            object_paths.push(object_output_path);
        }
    }
    Ok((object_paths, cache_hits))
}

fn native_build_cache_key(
    output: &CompileOutput,
    options: &NativeBuildOptions,
    llvm: &NativeLlvmOptions,
) -> u64 {
    let mut bytes = format!(
        "ysa={} target={:?} backend={:?} profile={:?} llvm={llvm:?}",
        env!("CARGO_PKG_VERSION"),
        options.target,
        options.backend,
        options.profile
    )
    .into_bytes();
    let mut sources = output
        .source_ids
        .iter()
        .map(|source_id| output.db.source(*source_id))
        .collect::<Vec<_>>();
    sources.sort_by(|left, right| left.path.cmp(&right.path));
    for source in sources {
        bytes.extend_from_slice(source.path.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(source.text.as_bytes());
        bytes.push(0xff);
    }
    stable_hash_bytes(&bytes)
}

fn stable_hash_bytes(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn validate_native_c_extern_signatures(
    db: &Database,
    source_ids: &[ysa_db::SourceId],
    target: Target,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();

    for source_id in source_ids {
        let typed = db.typed_module(*source_id).value;
        let mir_result = db.mir(*source_id);
        let Some(mir) = mir_result.value else {
            diagnostics.extend(mir_result.diagnostics);
            continue;
        };
        for decl in &typed.module.decls {
            let ysa_sema::Decl::Const(item) = decl else {
                continue;
            };
            let Some(Value::ExternProc {
                abi, gc_mode, ty, ..
            }) = item.value.const_value.as_ref()
            else {
                continue;
            };
            if !matches!(abi, AbiKind::C) {
                continue;
            }

            if *gc_mode == ysa_sema::ExternGcMode::Safe
                && ysa_sema::native_c_extern_proc_uses_gc(ty, |aggregate| {
                    mir.structs
                        .get_aggregate(aggregate)
                        .map(|shape| shape.field_types.as_slice())
                })
            {
                diagnostics.push(Diagnostic::unsupported_native_c_extern_signature(
                    "contains GC-managed storage; add `.gc_unsafe` to borrow it only for the duration of the native call"
                        .to_string(),
                    Some(item.value.span),
                ));
                continue;
            }

            let result = validate_native_c_extern_proc_signature(ty, target, |aggregate| {
                mir.structs
                    .get_aggregate(aggregate)
                    .map(|shape| shape.field_types.as_slice())
            });
            if let Err(message) = result {
                diagnostics.push(Diagnostic::unsupported_native_c_extern_signature(
                    message,
                    Some(item.value.span),
                ));
            }
        }
    }

    diagnostics
}

fn validated_mir(
    db: &Database,
    source_id: ysa_db::SourceId,
) -> Result<std::sync::Arc<MirModule>, NativeBuildError> {
    let result = db.mir(source_id);
    result
        .value
        .ok_or(NativeBuildError::Diagnostics(result.diagnostics))
}

pub(crate) fn persist_backend_failure(
    failure: ysa_backend_llvm::BackendFailure,
    executable_path: &Path,
) -> NativeBuildError {
    let (llvm_ir_path, llvm_ir_write_error) = match failure.llvm_ir {
        Some(llvm_ir) => {
            let path = executable_path.with_extension("ll");
            match fs::write(&path, llvm_ir) {
                Ok(()) => (Some(path), None),
                Err(error) => (None, Some(error)),
            }
        }
        None => (None, None),
    };
    NativeBuildError::Backend {
        error: failure.error,
        source_path: failure.source_path,
        span: failure.span,
        llvm_ir_path,
        llvm_ir_write_error,
    }
}

/// Performs the driver `host_target` operation.
///
/// # Errors
///
/// Returns an error when the compiler is running on an unsupported host.
pub fn host_target() -> Result<Target, NativeBuildError> {
    host_target_for(std::env::consts::ARCH, std::env::consts::OS)
}

/// Performs the driver `parse_target_name` operation.
#[must_use]
pub fn parse_target_name(value: &str) -> Option<Target> {
    match value {
        "x86_64-linux" => Some(Target::LINUX_X86_64),
        "aarch64-linux" => Some(Target::LINUX_AARCH64),
        _ => None,
    }
}

/// Performs the driver `parse_backend_name` operation.
#[must_use]
pub fn parse_backend_name(value: &str) -> Option<BackendKind> {
    match value {
        "llvm" => Some(BackendKind::Llvm),
        _ => None,
    }
}

/// Performs the driver `parse_profile_name` operation.
#[must_use]
pub fn parse_profile_name(value: &str) -> Option<BuildProfile> {
    match value {
        "dev" => Some(BuildProfile::Dev),
        "release" => Some(BuildProfile::Release),
        _ => None,
    }
}

pub(crate) fn parse_llvm_relocation_model_name(value: &str) -> Option<LlvmRelocationModel> {
    match value {
        "default" => Some(LlvmRelocationModel::Default),
        "static" => Some(LlvmRelocationModel::Static),
        "pic" => Some(LlvmRelocationModel::Pic),
        "dynamic-no-pic" => Some(LlvmRelocationModel::DynamicNoPic),
        _ => None,
    }
}

pub(crate) fn parse_llvm_code_model_name(value: &str) -> Option<LlvmCodeModel> {
    match value {
        "default" => Some(LlvmCodeModel::Default),
        "small" => Some(LlvmCodeModel::Small),
        "kernel" => Some(LlvmCodeModel::Kernel),
        "medium" => Some(LlvmCodeModel::Medium),
        "large" => Some(LlvmCodeModel::Large),
        _ => None,
    }
}

pub(crate) fn host_target_for(arch: &str, os: &str) -> Result<Target, NativeBuildError> {
    if os != "linux" {
        return Err(NativeBuildError::Unsupported(format!(
            "host OS `{os}` is not supported yet; only Linux hosts can infer a native target"
        )));
    }
    match arch {
        "x86_64" => Ok(Target::LINUX_X86_64),
        "aarch64" => Ok(Target::LINUX_AARCH64),
        other => Err(NativeBuildError::Unsupported(format!(
            "host architecture `{other}` is not supported yet"
        ))),
    }
}

pub(crate) fn resolve_toolchain(
    target: Target,
    options: &NativeToolchainOptions,
) -> Result<NativeToolchain, NativeBuildError> {
    let linker = default_linker_for_target(target);
    let sysroot = match discover_default_sysroot(target) {
        Some(sysroot) => {
            if !sysroot.is_dir() {
                return Err(NativeBuildError::Unsupported(format!(
                    "toolchain sysroot must point at an existing directory, got `{}`",
                    sysroot.display()
                )));
            }
            Some(sysroot)
        }
        None => None,
    };
    let runner = resolve_runner(target, sysroot.as_deref(), options.runner.clone())?;

    Ok(NativeToolchain {
        target,
        linker,
        sysroot,
        runner,
    })
}

fn default_linker_for_target(target: Target) -> PathBuf {
    match target {
        Target::LINUX_AARCH64 => PathBuf::from("aarch64-linux-gnu-gcc"),
        _ => PathBuf::from("clang"),
    }
}

fn discover_default_sysroot(target: Target) -> Option<PathBuf> {
    match target {
        Target::LINUX_AARCH64 => discover_aarch64_linux_sysroot(),
        _ => None,
    }
}

fn discover_aarch64_linux_sysroot() -> Option<PathBuf> {
    let gcc_sysroot = Command::new("aarch64-linux-gnu-gcc")
        .arg("-print-sysroot")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_dir());
    if gcc_sysroot.is_some() {
        return gcc_sysroot;
    }

    ["/usr/aarch64-linux-gnu", "/usr/aarch64-linux-gnu/libc"]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_dir())
}

fn resolve_runner(
    target: Target,
    sysroot: Option<&Path>,
    override_runner: Option<Vec<String>>,
) -> Result<NativeRunner, NativeBuildError> {
    if let Some(runner) = override_runner {
        let mut parts = runner.into_iter();
        let Some(program) = parts.next() else {
            return Err(NativeBuildError::Unsupported(
                "toolchain runner cannot be empty".to_string(),
            ));
        };
        return Ok(NativeRunner::Command {
            program,
            args: parts.collect(),
        });
    }

    if target == host_target()? {
        return Ok(NativeRunner::Direct);
    }

    match target {
        Target::LINUX_AARCH64 => {
            let Some(sysroot) = sysroot else {
                return Err(NativeBuildError::Unsupported(format!(
                    "toolchain for `{}` requires a discoverable aarch64 Linux runtime; install the target toolchain or use a compiler bundle that contains it",
                    target.name()
                )));
            };
            Ok(NativeRunner::Command {
                program: "qemu-aarch64".to_string(),
                args: vec!["-L".to_string(), sysroot.to_string_lossy().into_owned()],
            })
        }
        _ => Err(NativeBuildError::Unsupported(format!(
            "native toolchain for `{}` is not supported yet",
            target.name()
        ))),
    }
}

fn build_execution_plan(toolchain: &NativeToolchain, executable_path: &Path) -> ExecutionPlan {
    match &toolchain.runner {
        NativeRunner::Direct => {
            ExecutionPlan::for_binary(toolchain.target, executable_path.to_string_lossy())
        }
        NativeRunner::Command { program, args } => {
            let mut full_args = args.clone();
            full_args.push(executable_path.to_string_lossy().into_owned());
            ExecutionPlan {
                program: program.clone(),
                args: full_args,
            }
        }
    }
}

fn link_native_executable(
    toolchain: &NativeToolchain,
    object_paths: &[PathBuf],
    link_inputs: &NativeLinkInputs,
    gc_runtime_archive: Option<&Path>,
    shim_path: &Path,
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
    command.arg(shim_path);
    command.args(object_paths);
    command.args(&link_inputs.object_files);
    command.args(&link_inputs.library_files);
    if let Some(gc_runtime_archive) = gc_runtime_archive {
        command.arg(gc_runtime_archive);
    }
    for library in &link_inputs.system_libraries {
        command.arg(format!("-l{library}"));
    }
    command.arg("-o");
    command.arg(executable_path);

    let output = command.output()?;
    if output.status.success() {
        return Ok(());
    }

    Err(NativeBuildError::LinkFailed {
        command: format!(
            "{}{}{} -no-pie {} {}{}{}{} -o {}",
            toolchain.linker.display(),
            if linker_accepts_clang_target_flag(&toolchain.linker) {
                format!(" --target={target_triple}")
            } else {
                String::new()
            },
            toolchain
                .sysroot
                .as_deref()
                .map(|path| format!(" --sysroot={}", path.display()))
                .unwrap_or_default(),
            shim_path.display(),
            object_paths
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(" "),
            if link_inputs.object_files.is_empty() && link_inputs.library_files.is_empty() {
                String::new()
            } else {
                format!(
                    " {}",
                    link_inputs
                        .object_files
                        .iter()
                        .chain(&link_inputs.library_files)
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(" ")
                )
            },
            gc_runtime_archive
                .map(|path| format!(" {}", path.display()))
                .unwrap_or_default(),
            if link_inputs.system_libraries.is_empty() {
                String::new()
            } else {
                format!(
                    " {}",
                    link_inputs
                        .system_libraries
                        .iter()
                        .map(|library| format!("-l{library}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                )
            },
            executable_path.display()
        ),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn collect_link_directives(
    db: &Database,
    source_ids: &[ysa_db::SourceId],
    target: Target,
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
    let result = collect_link_directives_with_modules(current, &imported, target);
    if result.diagnostics.is_empty() {
        Ok(result.directives)
    } else {
        Err(result.diagnostics)
    }
}

#[derive(Default)]
struct NativeLinkInputs {
    system_libraries: Vec<String>,
    object_files: Vec<PathBuf>,
    library_files: Vec<PathBuf>,
}

fn collect_native_link_inputs(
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
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf()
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

pub(crate) fn module_uses_alloc_runtime(module: &MirModule) -> bool {
    module.functions.iter().any(|function| {
        function.gc_enabled
            || function.return_type.uses_gc_managed_refs()
            || function
                .locals
                .iter()
                .any(|local| local.ty.uses_gc_managed_refs())
            || function
                .blocks
                .iter()
                .any(|block| terminator_uses_alloc_runtime(&block.terminator))
            || function.blocks.iter().any(|block| {
                block.statements.iter().any(|statement| match statement {
                    Statement::Assign { value, .. } | Statement::Eval { value, .. } => {
                        rvalue_uses_alloc_runtime(value)
                    }
                })
            })
    })
}

fn terminator_uses_alloc_runtime(terminator: &ysa_mir::Terminator) -> bool {
    match terminator {
        ysa_mir::Terminator::Return { value, .. } => {
            value.as_ref().is_some_and(operand_uses_alloc_runtime)
        }
        ysa_mir::Terminator::Unreachable { .. } | ysa_mir::Terminator::Goto { .. } => false,
        ysa_mir::Terminator::Switch { discr, .. } => operand_uses_alloc_runtime(discr),
    }
}

fn rvalue_uses_alloc_runtime(value: &Rvalue) -> bool {
    match value {
        Rvalue::Use { ty, operand, .. } => {
            ty.uses_gc_managed_refs() || operand_uses_alloc_runtime(operand)
        }
        Rvalue::AtomicInit { .. }
        | Rvalue::AtomicLoad { .. }
        | Rvalue::AtomicStore { .. }
        | Rvalue::AtomicRmw { .. }
        | Rvalue::AtomicCompareExchange { .. } => atomic_rvalue_uses_alloc_runtime(value),
        Rvalue::Binary { ty, lhs, rhs, .. } | Rvalue::Compare { ty, lhs, rhs, .. } => {
            ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(lhs)
                || operand_uses_alloc_runtime(rhs)
        }
        Rvalue::AggregateStruct { ty, fields, .. } => {
            ty.uses_gc_managed_refs() || fields.iter().any(operand_uses_alloc_runtime)
        }
        Rvalue::Variant { ty, payload, .. } => {
            ty.uses_gc_managed_refs() || payload.as_ref().is_some_and(operand_uses_alloc_runtime)
        }
        Rvalue::AddressOf { ty, .. } => ty.uses_gc_managed_refs(),
        Rvalue::Cast { ty, value, .. } => {
            ty.uses_gc_managed_refs() || operand_uses_alloc_runtime(value)
        }
        Rvalue::Not { operand, .. } => operand_uses_alloc_runtime(operand),
        Rvalue::GcEnable { .. } | Rvalue::InitGc { .. } | Rvalue::Realloc { .. } => true,
        Rvalue::GcAllocator { gc, .. } | Rvalue::Collect { gc, .. } => {
            operand_uses_alloc_runtime(gc)
        }
        Rvalue::Free {
            allocator_value,
            value,
            ..
        } => operand_uses_alloc_runtime(allocator_value) || operand_uses_alloc_runtime(value),
        Rvalue::MemCopy {
            dst, src, count, ..
        } => {
            operand_uses_alloc_runtime(dst)
                || operand_uses_alloc_runtime(src)
                || count.as_ref().is_some_and(operand_uses_alloc_runtime)
        }
        Rvalue::MemSet { dst, value, .. } => {
            operand_uses_alloc_runtime(dst) || operand_uses_alloc_runtime(value)
        }
        Rvalue::SliceRange {
            ty,
            slice,
            start,
            end,
            ..
        } => {
            ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(slice)
                || operand_uses_alloc_runtime(start)
                || end.as_ref().is_some_and(operand_uses_alloc_runtime)
        }
        Rvalue::Alloc {
            allocator_value,
            ty,
            element_ty,
            count,
            ..
        } => {
            ty.uses_gc_managed_refs()
                || alloc_value_uses_alloc_runtime(allocator_value)
                || element_ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(count)
        }
        Rvalue::Call { ty, args, .. } => {
            ty.uses_gc_managed_refs() || args.iter().any(operand_uses_alloc_runtime)
        }
        Rvalue::CallPtr {
            ty, callee, args, ..
        } => {
            ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(callee)
                || args.iter().any(operand_uses_alloc_runtime)
        }
        Rvalue::SliceIndex {
            element_ty,
            slice,
            index,
            ..
        } => {
            element_ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(slice)
                || operand_uses_alloc_runtime(index)
        }
    }
}

fn atomic_rvalue_uses_alloc_runtime(value: &Rvalue) -> bool {
    match value {
        Rvalue::AtomicInit { ty, value, .. } => {
            ty.uses_gc_managed_refs() || operand_uses_alloc_runtime(value)
        }
        Rvalue::AtomicLoad { ty, pointer, .. } => {
            ty.uses_gc_managed_refs() || operand_uses_alloc_runtime(pointer)
        }
        Rvalue::AtomicStore {
            ty, pointer, value, ..
        }
        | Rvalue::AtomicRmw {
            ty, pointer, value, ..
        } => {
            ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(pointer)
                || operand_uses_alloc_runtime(value)
        }
        Rvalue::AtomicCompareExchange {
            ty,
            pointer,
            expected,
            desired,
            ..
        } => {
            ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(pointer)
                || operand_uses_alloc_runtime(expected)
                || operand_uses_alloc_runtime(desired)
        }
        _ => false,
    }
}

fn operand_uses_alloc_runtime(_operand: &ysa_mir::Operand) -> bool {
    false
}

fn alloc_value_uses_alloc_runtime(operand: &ysa_mir::Operand) -> bool {
    match operand {
        ysa_mir::Operand::Const(ysa_mir::Constant::Allocator(kind)) => {
            matches!(kind, AllocatorKind::Arena | AllocatorKind::Gc)
        }
        ysa_mir::Operand::Const(_) => false,
        ysa_mir::Operand::Copy(_) => true,
    }
}

fn build_alloc_runtime_staticlib(
    target: Target,
    profile: BuildProfile,
) -> Result<PathBuf, NativeBuildError> {
    let target_triple = native_target_triple(target)?;
    let workspace_root = workspace_root();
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

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
}

pub(crate) fn default_output_path(
    input_path: &str,
    target: Target,
) -> Result<PathBuf, NativeBuildError> {
    let path = Path::new(input_path);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("a.out");
    let mut output = PathBuf::from("out").join(stem);
    let extension = target.executable_extension().ok_or_else(|| {
        NativeBuildError::Unsupported(format!(
            "target `{}` does not emit native executables",
            target.name()
        ))
    })?;
    if !extension.is_empty() {
        output.set_extension(extension);
    }
    Ok(output)
}

fn native_target_triple(target: Target) -> Result<&'static str, NativeBuildError> {
    target.llvm_triple().ok_or_else(|| {
        NativeBuildError::Unsupported(format!(
            "target `{}` does not support native code generation",
            target.name()
        ))
    })
}

fn native_object_extension(target: Target) -> Result<&'static str, NativeBuildError> {
    target.object_extension().ok_or_else(|| {
        NativeBuildError::Unsupported(format!(
            "target `{}` does not emit native object files",
            target.name()
        ))
    })
}

pub(crate) fn unique_temp_dir(prefix: &str) -> Result<PathBuf, NativeBuildError> {
    let mut path = std::env::temp_dir();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| {
            NativeBuildError::Config(format!("system clock is before the Unix epoch: {error}"))
        })?
        .as_nanos();
    path.push(format!("{prefix}-{}-{nanos}", std::process::id()));
    Ok(path)
}
