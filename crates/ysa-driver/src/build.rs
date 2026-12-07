use std::{
    fs,
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use ysa_backend_llvm::{
    CodegenOptions, EntryOptions, KernelRuntime, LlvmRelocationModel, emit_object,
};
use ysa_sema::BuiltinRuntime;
use ysa_target::Target;

use crate::{
    compile::{RootSource, compile_root, new_database},
    config::{
        merge_link_options, merge_llvm_options, merge_toolchain_options,
        resolve_llvm_target_options, target_config_key,
    },
    entry::build_entry_shim,
    input::{BuildInput, IntoBuildInput},
    native_link::{
        NativeExecutableLink, NativeLinkInputs, archive_static_library,
        build_alloc_runtime_for_output, collect_link_directives, collect_native_link_inputs,
        default_library_output_path, ensure_no_library_file_inputs, link_native_executable,
        link_relocatable_object, link_shared_library,
    },
    native_validation::{
        backend_failure_source, persist_backend_failure, validate_native_c_extern_signatures,
        validated_mir,
    },
    object_cache::{
        native_build_cache_key, native_object_cache_dir, publish_cached_object, stable_hash_bytes,
    },
    toolchain::{
        build_execution_plan, host_target, parse_backend_name, parse_profile_name,
        parse_target_name, resolve_toolchain,
    },
    types::{
        BackendKind, BuildProfile, CompileOutput, LinkMode, NativeBuildArtifact,
        NativeBuildDefaults, NativeBuildError, NativeBuildMetrics, NativeBuildOptions,
        NativeLibraryArtifact, NativeLibraryKind, NativeLinkOptions, NativeLlvmOptions,
        NativeToolchain,
    },
};
mod link_policy;
use link_policy::{
    resolve_executable_startup, resolve_library_soname, validate_native_library_options,
};
/// Performs the driver `build_defaults_for_input` operation.
///
/// # Errors
///
/// Returns an error when project configuration is invalid or the host target is unsupported.
pub fn build_defaults_for_input(
    input: &BuildInput,
) -> Result<NativeBuildDefaults, NativeBuildError> {
    let build = input
        .project()
        .map(|project| &project.build)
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
    input: impl IntoBuildInput,
    options: &NativeBuildOptions,
) -> Result<NativeBuildArtifact, NativeBuildError> {
    build_native_executable_impl(&input.into_build_input()?, RootSource::File, options)
}

/// Builds one declaration test from the original root source file.
/// Relative imports, project configuration, and dependency identities still use `input_path`.
///
/// # Errors
///
/// Returns the same structured failures as [`build_native_executable`].
pub fn build_native_test_executable(
    input: impl IntoBuildInput,
    source: &str,
    test_name: &str,
    options: &NativeBuildOptions,
) -> Result<NativeBuildArtifact, NativeBuildError> {
    build_native_executable_impl(
        &input.into_build_input()?,
        RootSource::Test {
            text: source,
            name: test_name,
        },
        options,
    )
}

fn build_native_executable_impl(
    input: &BuildInput,
    root_source: RootSource<'_>,
    options: &NativeBuildOptions,
) -> Result<NativeBuildArtifact, NativeBuildError> {
    let PreparedNativeModules {
        output,
        llvm: merged_llvm,
        toolchain,
        link_inputs,
        link,
    } = prepare_native_modules(input, root_source, options)?;
    let main_mir = output.mir.as_ref().ok_or_else(|| {
        NativeBuildError::Unsupported(
            "compilation completed without diagnostics but produced no MIR".to_string(),
        )
    })?;
    let startup = resolve_executable_startup(main_mir, options, &link)?;
    let freestanding = startup.mode == StartupMode::Freestanding;
    let kernel_direct = startup.mode == StartupMode::Kernel;

    let mut executable_path = match &options.output_path {
        Some(path) => path.clone(),
        None => default_output_path(input.path(), options.target)?,
    };
    // MinGW appends `.exe` to extensionless output names. Keep the artifact and
    // runner paths consistent with the file produced by the toolchain.
    if executable_path.extension().is_none()
        && let Some(extension) = options
            .target
            .executable_extension()
            .filter(|extension| !extension.is_empty())
    {
        executable_path.set_extension(extension);
    }
    let object_path = executable_path.with_extension(native_object_extension(options.target)?);
    if let Some(parent) = object_path.parent() {
        fs::create_dir_all(parent)?;
    }

    with_unique_temp_dir("ysa-native", |temp_dir| {
        let shim_path = temp_dir.join("entry.c");
        if !freestanding && !kernel_direct {
            let main = main_mir
                .functions
                .iter()
                .find(|function| function.name == "main")
                .ok_or_else(|| {
                    NativeBuildError::Unsupported("no `main` procedure found".to_string())
                })?;
            let shim_source = build_entry_shim(main)?;
            fs::write(&shim_path, shim_source)?;
        }
        let alloc_runtime_archive = if freestanding {
            None
        } else {
            build_alloc_runtime_for_output(&output, options, kernel_direct)?
        };
        let object_emission_started = Instant::now();
        let cache_dir = native_object_cache_dir(input);
        let (object_paths, object_cache_hits) = emit_native_objects(
            &output,
            options,
            &merged_llvm,
            &object_path,
            temp_dir,
            cache_dir.as_deref(),
            startup.mode,
        )?;
        let object_emission_duration = object_emission_started.elapsed();

        let link_started = Instant::now();
        let executable_link = if freestanding {
            NativeExecutableLink::StaticOwnedStartup
        } else if kernel_direct {
            match startup.dynamic_linker {
                Some(dynamic_linker) => {
                    NativeExecutableLink::DynamicOwnedStartup { dynamic_linker }
                }
                None => NativeExecutableLink::StaticOwnedStartup,
            }
        } else {
            NativeExecutableLink::Hosted {
                shim_path: &shim_path,
            }
        };
        link_native_executable(
            &toolchain,
            &object_paths,
            &link_inputs,
            alloc_runtime_archive.as_deref(),
            executable_link,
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
    })
}

struct PreparedNativeModules {
    output: CompileOutput,
    llvm: NativeLlvmOptions,
    toolchain: NativeToolchain,
    link_inputs: NativeLinkInputs,
    link: NativeLinkOptions,
}

fn prepare_native_modules(
    input: &BuildInput,
    root_source: RootSource<'_>,
    options: &NativeBuildOptions,
) -> Result<PreparedNativeModules, NativeBuildError> {
    let project = input.project();
    let target_config_key = target_config_key(options.target)?;
    let project_target = project.and_then(|project| project.build.targets.get(target_config_key));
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
    let merged_link = merge_link_options(project_target, &options.link);
    let mut merged_llvm = merge_llvm_options(project_target, &options.llvm)?;
    if options.link_mode == LinkMode::Kernel
        && merged_link.dynamic_linker.is_some()
        && merged_llvm.reloc_model.is_none()
    {
        merged_llvm.reloc_model = Some(LlvmRelocationModel::Pic);
    }
    let toolchain = resolve_toolchain(options.target, &merged_toolchain)?;
    let runtime = match options.link_mode {
        LinkMode::Libc => BuiltinRuntime::Hosted,
        LinkMode::Kernel => BuiltinRuntime::Kernel,
    };
    let output = compile_root(
        new_database(options.target, runtime),
        options.target,
        input,
        root_source,
    )?;
    if !output.diagnostics.is_empty() {
        return Err(NativeBuildError::Diagnostics(
            output.locate(&output.diagnostics),
        ));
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
            output.locate(&native_c_extern_signature_diagnostics),
        ));
    }

    let link_directives = collect_link_directives(&output.db, &output.source_ids)
        .map_err(|diagnostics| NativeBuildError::Diagnostics(output.locate(&diagnostics)))?;
    let link_inputs = collect_native_link_inputs(&link_directives, output.db.module_roots())
        .map_err(|diagnostics| NativeBuildError::Diagnostics(output.locate(&diagnostics)))?;

    Ok(PreparedNativeModules {
        output,
        llvm: merged_llvm,
        toolchain,
        link_inputs,
        link: merged_link,
    })
}

/// Builds a relocatable object, static archive, or shared object without requiring `main`.
///
/// # Errors
///
/// Returns an error for invalid configuration, source diagnostics, backend failures, I/O
/// failures, or a failed archiver/linker invocation.
pub fn build_native_library(
    input: impl IntoBuildInput,
    kind: NativeLibraryKind,
    options: &NativeBuildOptions,
) -> Result<NativeLibraryArtifact, NativeBuildError> {
    validate_native_library_options(kind, options)?;
    let input = input.into_build_input()?;
    let input = &input;
    let PreparedNativeModules {
        output,
        mut llvm,
        toolchain,
        link_inputs,
        link,
    } = prepare_native_modules(input, RootSource::File, options)?;
    if matches!(kind, NativeLibraryKind::Shared) && llvm.reloc_model.is_none() {
        llvm.reloc_model = Some(LlvmRelocationModel::Pic);
    }
    let output_path = match options.output_path.clone() {
        Some(path) => path,
        None => default_library_output_path(input.path(), kind, options.target)?,
    };
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let soname = resolve_library_soname(input, kind, &link, &output_path, options.target)?;
    with_unique_temp_dir("ysa-native-library", |temp_dir| {
        let root_object_path =
            temp_dir.join(format!("root.{}", native_object_extension(options.target)?));
        let object_emission_started = Instant::now();
        let cache_dir = native_object_cache_dir(input);
        let (object_paths, object_cache_hits) = emit_native_objects(
            &output,
            options,
            &llvm,
            &root_object_path,
            temp_dir,
            cache_dir.as_deref(),
            StartupMode::Host,
        )?;
        let object_emission_duration = object_emission_started.elapsed();
        let runtime_archive = if matches!(kind, NativeLibraryKind::Shared) {
            build_alloc_runtime_for_output(&output, options, false)?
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
                &link_inputs,
                runtime_archive.as_deref(),
                soname.as_deref(),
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
    })
}

/// Which host-startup strategy object emission should target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StartupMode {
    /// The libc entry shim and runtime archive are linked in.
    Host,
    /// The program exports `_start` and owns every runtime symbol.
    Freestanding,
    /// A generated kernel-direct `_start` replaces the C runtime.
    Kernel,
}

fn emit_native_objects(
    output: &CompileOutput,
    options: &NativeBuildOptions,
    llvm: &NativeLlvmOptions,
    root_object_path: &Path,
    temp_dir: &Path,
    cache_dir: Option<&Path>,
    startup_mode: StartupMode,
) -> Result<(Vec<PathBuf>, usize), NativeBuildError> {
    let kernel_direct = startup_mode == StartupMode::Kernel;
    let object_extension = native_object_extension(options.target)?;
    let mut object_paths = Vec::with_capacity(output.source_ids.len());
    let mut cache_hits = 0;
    let build_key = native_build_cache_key(output, options, llvm, startup_mode);
    if let Some(cache_dir) = cache_dir {
        fs::create_dir_all(cache_dir)?;
    }
    for (source_index, source_id) in output.source_ids.iter().enumerate() {
        let is_root = *source_id == output.source_id;
        let mir = validated_mir(&output.db, *source_id)?;
        let source_path = &output.db.source(*source_id).path;
        let source_key = stable_hash_bytes(source_path.as_bytes());
        let object_output_path = if *source_id == output.source_id {
            root_object_path.to_path_buf()
        } else {
            temp_dir
                .join(format!("module-{source_index}"))
                .with_extension(object_extension)
        };
        let cache_path = cache_dir.map(|cache_dir| {
            cache_dir.join(format!(
                "{build_key:032x}-{source_key:032x}.{object_extension}"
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
                    entry: EntryOptions {
                        wrapper: startup_mode != StartupMode::Freestanding && is_root,
                        kernel_start: kernel_direct && is_root,
                        kernel_runtime: match (kernel_direct, is_root) {
                            (false, _) => KernelRuntime::Disabled,
                            (true, false) => KernelRuntime::Referenced,
                            (true, true) => KernelRuntime::Defined,
                        },
                    },
                    llvm: resolve_llvm_target_options(llvm),
                },
            )
            .map_err(|failure| {
                let source = backend_failure_source(&output.db, *source_id, &failure);
                persist_backend_failure(failure, &object_output_path, source)
            })?,
        };
        if let Some(cache_path) = cache_path {
            publish_cached_object(&cache_path, &object)?;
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

pub(crate) fn default_output_path(
    input_path: &str,
    target: Target,
) -> Result<PathBuf, NativeBuildError> {
    let path = Path::new(input_path);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| {
            NativeBuildError::Config(format!(
                "native executable input `{input_path}` has no UTF-8 file stem"
            ))
        })?;
    let mut output = PathBuf::from("out").join(target.config_name()).join(stem);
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

fn native_object_extension(target: Target) -> Result<&'static str, NativeBuildError> {
    target.object_extension().ok_or_else(|| {
        NativeBuildError::Unsupported(format!(
            "target `{}` does not emit native object files",
            target.name()
        ))
    })
}

pub(crate) fn unique_temp_dir(prefix: &str) -> Result<PathBuf, NativeBuildError> {
    let parent = std::env::temp_dir();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| {
            NativeBuildError::Config(format!("system clock is before the Unix epoch: {error}"))
        })?
        .as_nanos();
    for attempt in 0..100 {
        let path = parent.join(format!("{prefix}-{}-{nanos}-{attempt}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(NativeBuildError::Config(
        "cannot reserve a temporary build directory".to_string(),
    ))
}

fn with_unique_temp_dir<T>(
    prefix: &str,
    action: impl FnOnce(&Path) -> Result<T, NativeBuildError>,
) -> Result<T, NativeBuildError> {
    let path = unique_temp_dir(prefix)?;
    let result = action(&path);
    let cleanup = fs::remove_dir_all(path);
    match result {
        Err(error) => Err(error),
        Ok(value) => {
            cleanup?;
            Ok(value)
        }
    }
}
