use std::{fs, path::PathBuf, process::Command, sync::Arc};

use ysa_backend_llvm::{BackendError, BackendFailure, LlvmCodeModel, LlvmRelocationModel};
use ysa_target::Target;

use crate::{
    build::{
        build_defaults_for_input, build_native_executable, default_output_path, host_target,
        host_target_for, module_uses_alloc_runtime, parse_profile_name, parse_target_name,
        persist_backend_failure, resolve_toolchain, unique_temp_dir,
    },
    config::{load_project_config_for_input, merge_llvm_options, merge_toolchain_options},
    types::{
        BackendKind, BuildProfile, NativeBuildError, NativeBuildOptions, NativeLlvmOptions,
        NativeRunner, NativeToolchainOptions, ProjectLinkConfig, ProjectLlvmConfig,
        ProjectRuntimeConfig, ProjectTargetConfig,
    },
};
use ysa_diagnostics::Span;
use ysa_mir::{
    BasicBlock, BasicBlockId, Constant, MirFunction, MirModule, Operand, Rvalue, SourceInfo,
    Statement, Terminator,
};
use ysa_sema::{AllocatorKind, Type};

const NATIVE_E2E_TARGET_ENV: &str = "YSA_NATIVE_E2E_TARGET";

fn native_e2e_target() -> Target {
    match std::env::var(NATIVE_E2E_TARGET_ENV) {
        Ok(value) => parse_target_name(&value)
            .unwrap_or_else(|| panic!("unknown {NATIVE_E2E_TARGET_ENV} value `{value}`")),
        Err(std::env::VarError::NotPresent) => host_target().unwrap(),
        Err(std::env::VarError::NotUnicode(_)) => {
            panic!("{NATIVE_E2E_TARGET_ENV} must be valid unicode")
        }
    }
}

fn has_pkg_config_library(name: &str) -> bool {
    Command::new("pkg-config")
        .args(["--exists", name])
        .status()
        .is_ok_and(|status| status.success())
}

fn compile_c_object(source_path: &std::path::Path, object_path: &std::path::Path) {
    let status = Command::new("clang")
        .args([
            "-c",
            source_path.to_str().unwrap(),
            "-o",
            object_path.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success(), "failed to compile {:?}", source_path);
}

#[test]
fn host_toolchain_defaults_to_direct_runner() {
    let toolchain =
        resolve_toolchain(host_target().unwrap(), &NativeToolchainOptions::default()).unwrap();
    assert_eq!(toolchain.linker, std::path::PathBuf::from("clang"));
    assert_eq!(toolchain.sysroot, None);
    assert_eq!(toolchain.runner, NativeRunner::Direct);
}

#[test]
fn host_target_rejects_non_linux_hosts() {
    match host_target_for("x86_64", "macos") {
        Err(NativeBuildError::Unsupported(message)) => {
            assert!(message.contains("host OS `macos` is not supported yet"));
        }
        other => panic!("expected unsupported host OS error, got {other:?}"),
    }
}

#[test]
fn default_native_output_path_uses_workspace_out_dir() {
    assert_eq!(
        default_output_path("examples/demo.ysa", Target::LINUX_X86_64),
        PathBuf::from("out").join("demo")
    );
}

#[test]
fn aarch64_toolchain_uses_qemu_with_explicit_sysroot() {
    let temp_dir = unique_temp_dir("ysa-driver-sysroot-test");
    fs::create_dir_all(&temp_dir).unwrap();

    let toolchain = resolve_toolchain(
        Target::LINUX_AARCH64,
        &NativeToolchainOptions {
            linker: None,
            sysroot: Some(temp_dir.clone()),
            runner: None,
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(toolchain.sysroot, Some(temp_dir.clone()));
    assert_eq!(
        toolchain.linker,
        std::path::PathBuf::from("aarch64-linux-gnu-gcc")
    );
    assert_eq!(
        toolchain.runner,
        NativeRunner::Command {
            program: "qemu-aarch64".to_string(),
            args: vec!["-L".to_string(), temp_dir.to_string_lossy().into_owned()].into(),
        }
    );
}

#[test]
fn links_gc_runtime_for_gc_enabled_procs_without_allocations() {
    let module = MirModule {
        source_path: Some("demo.ysa".to_string()),
        line_starts: vec![0],
        structs: std::collections::HashMap::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_name: "demo.ysa::main".to_string(),
            gc_enabled: true,
            param_count: 0,
            locals: vec![],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![Statement::Eval {
                    source: SourceInfo {
                        span: Span::new(0, 0),
                    },
                    value: Rvalue::GcEnable {
                        source: SourceInfo {
                            span: Span::new(0, 0),
                        },
                    },
                }],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(ysa_mir::Operand::Const(ysa_mir::Constant::Int(0))),
                },
            }],
            return_type: Type::I32,
        }],
    };

    assert!(module_uses_alloc_runtime(&module));
}

#[test]
fn links_alloc_runtime_for_realloc() {
    let source = SourceInfo {
        span: Span::new(0, 0),
    };
    let module = MirModule {
        source_path: Some("demo.ysa".to_string()),
        line_starts: vec![0],
        structs: std::collections::HashMap::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_name: "demo.ysa::main".to_string(),
            gc_enabled: false,
            param_count: 0,
            locals: vec![],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![Statement::Eval {
                    source,
                    value: Rvalue::Realloc {
                        source,
                        allocator_value: Operand::Const(Constant::Allocator(AllocatorKind::C)),
                        ty: Type::Slice {
                            element: Arc::new(Type::U8),
                            zero_terminated: false,
                            mutable: true,
                            gc_managed: false,
                            allocator: Some(AllocatorKind::C),
                        },
                        value: Operand::Const(Constant::Int(0)),
                        count: Operand::Const(Constant::Int(2)),
                    },
                }],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Const(Constant::Int(0))),
                },
            }],
            return_type: Type::I32,
        }],
    };

    assert!(module_uses_alloc_runtime(&module));
}

#[test]
fn links_alloc_runtime_for_runtime_allocator_values() {
    let source = SourceInfo {
        span: Span::new(0, 0),
    };
    let module = MirModule {
        source_path: Some("demo.ysa".to_string()),
        line_starts: vec![0],
        structs: std::collections::HashMap::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_name: "demo.ysa::main".to_string(),
            gc_enabled: false,
            param_count: 0,
            locals: vec![ysa_mir::Local {
                name: "alloc".to_string(),
                definition_span: Some(Span::new(0, 0)),
                ty: Type::Allocator,
                mutable: false,
            }],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![Statement::Eval {
                    source,
                    value: Rvalue::Alloc {
                        source,
                        allocator_value: Operand::Copy(ysa_mir::Place {
                            local: ysa_mir::LocalId(0),
                            projections: ysa_mir::PlaceProjections::new(),
                        }),
                        ty: Type::Pointer {
                            pointee: Arc::new(Type::U8),
                            mutable: true,
                            gc_managed: false,
                            allocator: None,
                        },
                        element_ty: Type::U8,
                        count: Operand::Const(Constant::Int(1)),
                    },
                }],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Const(Constant::Int(0))),
                },
            }],
            return_type: Type::I32,
        }],
    };

    assert!(module_uses_alloc_runtime(&module));
}

#[test]
fn loads_nearest_project_config_and_resolves_relative_paths() {
    let temp_dir = unique_temp_dir("ysa-driver-config-test");
    let project_dir = temp_dir.join("project");
    let src_dir = project_dir.join("src");
    let sysroot_dir = project_dir.join("toolchains/sysroot");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&sysroot_dir).unwrap();
    let source_path = src_dir.join("main.ysa");
    fs::write(&source_path, "main :: proc() i32 { return 1 }").unwrap();
    fs::write(
        project_dir.join("ysa.toml"),
        r#"
                [targets."aarch64-linux"]
                [targets."aarch64-linux".link]
                linker = "./toolchains/linker"
                sysroot = "./toolchains/sysroot"

                [targets."aarch64-linux".runtime]
                runner = ["qemu-aarch64", "-L", "./toolchains/sysroot"]
            "#,
    )
    .unwrap();

    let config = load_project_config_for_input(source_path.to_str().unwrap())
        .unwrap()
        .unwrap();
    let target = config.targets.get("aarch64-linux").unwrap();

    assert_eq!(
        target.link.linker.as_ref().unwrap(),
        &project_dir.join("toolchains/linker")
    );
    assert_eq!(
        target.link.sysroot.as_ref().unwrap(),
        &project_dir.join("toolchains/sysroot")
    );
    assert_eq!(
        target.runtime.runner.as_ref().unwrap(),
        &vec![
            "qemu-aarch64".to_string(),
            "-L".to_string(),
            "./toolchains/sysroot".to_string()
        ]
    );
}

#[test]
fn cli_toolchain_options_override_project_config() {
    let project = ProjectTargetConfig {
        link: ProjectLinkConfig {
            linker: Some(PathBuf::from("/project/linker")),
            sysroot: Some(PathBuf::from("/project/sysroot")),
            args: Vec::new(),
        },
        runtime: ProjectRuntimeConfig {
            runner: Some(vec!["project-runner".to_string()]),
        },
        ..Default::default()
    };
    let merged = merge_toolchain_options(
        Some(&project),
        &NativeToolchainOptions {
            linker: Some(PathBuf::from("/cli/linker")),
            sysroot: None,
            runner: Some(vec!["cli-runner".to_string(), "--flag".to_string()]),
            ..Default::default()
        },
    );

    assert_eq!(merged.linker, Some(PathBuf::from("/cli/linker")));
    assert_eq!(merged.sysroot, Some(PathBuf::from("/project/sysroot")));
    assert_eq!(
        merged.runner,
        Some(vec!["cli-runner".to_string(), "--flag".to_string()])
    );
}

#[test]
fn rejects_flat_target_toolchain_keys() {
    let temp_dir = unique_temp_dir("ysa-driver-config-flat-target-test");
    let project_dir = temp_dir.join("project");
    let src_dir = project_dir.join("src");
    fs::create_dir_all(&src_dir).unwrap();
    let source_path = src_dir.join("main.ysa");
    fs::write(&source_path, "main :: proc() i32 { return 1 }").unwrap();
    fs::write(
        project_dir.join("ysa.toml"),
        r#"
                [targets."aarch64-linux"]
                linker = "./toolchains/linker"
                sysroot = "./toolchains/sysroot"
                runner = ["qemu-aarch64", "-L", "./toolchains/sysroot"]
            "#,
    )
    .unwrap();

    match load_project_config_for_input(source_path.to_str().unwrap()) {
        Err(NativeBuildError::Config(message)) => {
            assert!(message.contains("unknown field"));
            assert!(message.contains("linker"));
        }
        other => panic!("expected config error for flat target keys, got {other:?}"),
    }
}

#[test]
fn namespaced_target_config_merges_with_cli_and_build_defaults() {
    let project = ProjectTargetConfig {
        backend: Some("llvm".to_string()),
        link: ProjectLinkConfig {
            linker: Some(PathBuf::from("/project/linker")),
            sysroot: Some(PathBuf::from("/project/sysroot")),
            args: vec!["-fuse-ld=lld".to_string()].into(),
        },
        runtime: ProjectRuntimeConfig {
            runner: Some(vec!["project-runner".to_string()]),
        },
        ..Default::default()
    };
    let merged = merge_toolchain_options(
        Some(&project),
        &NativeToolchainOptions {
            linker: Some(PathBuf::from("/cli/linker")),
            runner: Some(vec!["cli-runner".to_string(), "--flag".to_string()]),
            ..Default::default()
        },
    );

    assert_eq!(merged.linker, Some(PathBuf::from("/cli/linker")));
    assert_eq!(merged.sysroot, Some(PathBuf::from("/project/sysroot")));
    assert_eq!(
        merged.runner,
        Some(vec!["cli-runner".to_string(), "--flag".to_string()])
    );
    assert_eq!(merged.link_args, vec!["-fuse-ld=lld".to_string()]);
}

#[test]
fn compiles_imported_std_array_list_gc_init_only() {
    let temp_dir = unique_temp_dir("ysa-driver-std-array-list-gc-init-only");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() i32 {
                    gc :: @createGC()
                    return 0
                }
            "#,
    )
    .unwrap();

    let output = crate::build::compile_path(source_path.to_str().unwrap()).unwrap();
    assert!(output.diagnostics.is_empty(), "{:#?}", output.diagnostics);
    assert!(output.metrics.allocations.allocation_count > 0);
    assert!(output.metrics.allocations.allocated_bytes > 0);
}

#[test]
fn compiles_imported_std_array_list_gc_type_only() {
    let temp_dir = unique_temp_dir("ysa-driver-std-array-list-gc-type-only");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc(list: std.alloc.ArrayList(i32)) i32 {
                    return 0
                }
            "#,
    )
    .unwrap();

    let output = crate::build::compile_path(source_path.to_str().unwrap()).unwrap();
    assert!(output.diagnostics.is_empty(), "{:#?}", output.diagnostics);
}

#[test]
fn namespaced_llvm_config_merges_with_cli() {
    let project = ProjectTargetConfig {
        llvm: ProjectLlvmConfig {
            cpu: Some("neoverse-n1".to_string()),
            features: vec!["+aes".to_string(), "+sha2".to_string()],
            relocation_model: Some("pic".to_string()),
            code_model: Some("small".to_string()),
        },
        ..Default::default()
    };
    let merged = merge_llvm_options(
        Some(&project),
        &NativeLlvmOptions {
            cpu: Some("cortex-a72".to_string()),
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(merged.cpu.as_deref(), Some("cortex-a72"));
    assert_eq!(
        merged.features,
        vec!["+aes".to_string(), "+sha2".to_string()]
    );
    assert_eq!(merged.reloc_model, Some(LlvmRelocationModel::Pic));
    assert_eq!(merged.code_model, Some(LlvmCodeModel::Small));
}

#[test]
fn loads_build_defaults_from_project_config() {
    let temp_dir = unique_temp_dir("ysa-driver-build-defaults-test");
    let project_dir = temp_dir.join("project");
    let src_dir = project_dir.join("src");
    fs::create_dir_all(&src_dir).unwrap();
    let source_path = src_dir.join("main.ysa");
    fs::write(&source_path, "main :: proc() i32 { return 1 }").unwrap();
    fs::write(
        project_dir.join("ysa.toml"),
        r#"
                [build]
                default_target = "aarch64-linux"
                backend = "llvm"
                profile = "release"
            "#,
    )
    .unwrap();

    let defaults = build_defaults_for_input(source_path.to_str().unwrap()).unwrap();
    assert_eq!(defaults.target, Target::LINUX_AARCH64);
    assert_eq!(defaults.backend, BackendKind::Llvm);
    assert_eq!(defaults.profile, BuildProfile::Release);
}

#[test]
fn rejects_target_and_profile_aliases() {
    assert_eq!(parse_target_name("x86_64-unknown-linux-gnu"), None);
    assert_eq!(parse_target_name("aarch64-unknown-linux-gnu"), None);
    assert_eq!(parse_profile_name("debug"), None);
}

#[test]
fn rejects_unknown_llvm_target_config_values() {
    let temp_dir = unique_temp_dir("ysa-driver-llvm-config-error-test");
    let project_dir = temp_dir.join("project");
    let src_dir = project_dir.join("src");
    fs::create_dir_all(&src_dir).unwrap();
    let sysroot_dir = project_dir.join("toolchains/sysroot");
    fs::create_dir_all(&sysroot_dir).unwrap();
    let source_path = src_dir.join("main.ysa");
    fs::write(&source_path, "main :: proc() i32 { return 1 }").unwrap();
    fs::write(
        project_dir.join("ysa.toml"),
        format!(
            r#"
                [targets."aarch64-linux".link]
                sysroot = "{}"

                [targets."aarch64-linux".llvm]
                relocation_model = "weird"
            "#,
            sysroot_dir.display()
        ),
    )
    .unwrap();

    match build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: Target::LINUX_AARCH64,
            ..NativeBuildOptions::default()
        },
    ) {
        Err(NativeBuildError::Config(message)) => {
            assert!(message.contains("unknown llvm.relocation_model `weird`"));
        }
        other => panic!("expected config error for invalid llvm target config, got {other:?}"),
    }
}

#[test]
fn rejects_single_argument_link_system_library_directive() {
    let temp_dir = unique_temp_dir("ysa-driver-link-directive-arity-test");
    let source_path = temp_dir.join("main.ysa");
    fs::create_dir_all(&temp_dir).unwrap();
    fs::write(
        &source_path,
        r#"
            @link("m")

            main :: proc() i32 {
                return 0
            }
        "#,
    )
    .unwrap();

    match build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions::default(),
    ) {
        Err(NativeBuildError::Diagnostics(diagnostics)) => {
            let rendered = format!("{diagnostics:?}");
            assert!(rendered.contains("@link expects a comptime `Link` or `LinkSet` result"));
        }
        other => panic!("expected config error, got {other:?}"),
    }
}

#[test]
fn rejects_invalid_link_system_library_directive() {
    let temp_dir = unique_temp_dir("ysa-driver-link-directive-invalid-test");
    let source_path = temp_dir.join("main.ysa");
    fs::create_dir_all(&temp_dir).unwrap();
    fs::write(
        &source_path,
        r#"
            @linkSystemLibrary(.linux, "m")

            main :: proc() i32 {
                return 0
            }
        "#,
    )
    .unwrap();

    match build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions::default(),
    ) {
        Err(NativeBuildError::Diagnostics(diagnostics)) => {
            let rendered = format!("{diagnostics:?}");
            assert!(rendered.contains("`@linkSystemLibrary` is not valid YSA"));
        }
        other => panic!("expected directive removal diagnostic, got {other:?}"),
    }
}

#[test]
fn skips_inactive_target_conditioned_link_requirements() {
    let temp_dir = unique_temp_dir("ysa-driver-link-directive-condition-test");
    let source_path = temp_dir.join("main.ysa");
    fs::create_dir_all(&temp_dir).unwrap();
    fs::write(
        &source_path,
        r#"
            link_for_target :: comptime proc() LinkSet {
                match @target().os {
                    .none => {
                        return @linkSet(@systemLibrary("definitely_missing_library_name"))
                    }
                    _ => {
                        return @linkSet()
                    }
                }
            }

            @link(link_for_target())

            main :: proc() i32 {
                return 0
            }
        "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();
    assert!(artifact.executable_path.is_file());
}

#[test]
fn reports_comptime_compile_error_in_target_selected_link_directive() {
    let temp_dir = unique_temp_dir("ysa-driver-comptime-compile-error-test");
    let source_path = temp_dir.join("main.ysa");
    fs::create_dir_all(&temp_dir).unwrap();
    fs::write(
        &source_path,
        r#"
            link_for_target :: comptime proc() LinkSet {
                match @target().os {
                    .linux => {
                        @compileError("linux intentionally rejected")
                    }
                    _ => {
                        return @linkSet()
                    }
                }
            }

            @link(link_for_target())

            main :: proc() i32 {
                return 0
            }
        "#,
    )
    .unwrap();

    match build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: host_target_for("x86_64", "linux").unwrap(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    ) {
        Err(NativeBuildError::Diagnostics(diagnostics)) => {
            let rendered = format!("{diagnostics:?}");
            assert!(rendered.contains("@compileError: linux intentionally rejected"));
        }
        other => panic!("expected compile error diagnostic, got {other:?}"),
    }
}

#[test]
fn rejects_non_native_module_link_requirement_for_native_builds() {
    let temp_dir = unique_temp_dir("ysa-driver-link-directive-module-test");
    let source_path = temp_dir.join("main.ysa");
    fs::create_dir_all(&temp_dir).unwrap();
    fs::write(
        &source_path,
        r#"
            link_for_target :: comptime proc() Link {
                match @target().kind {
                    .native => {
                        return @jsModule("fs")
                    }
                    _ => {
                        return @systemLibrary("m")
                    }
                }
            }

            @link(link_for_target())

            main :: proc() i32 {
                return 0
            }
        "#,
    )
    .unwrap();

    match build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions::default(),
    ) {
        Err(NativeBuildError::Diagnostics(diagnostics)) => {
            let rendered = format!("{diagnostics:?}");
            assert!(
                rendered
                    .contains("native builds do not support JavaScript module link requirements")
            );
        }
        other => panic!("expected native build diagnostic, got {other:?}"),
    }
}

#[test]
fn persists_llvm_ir_when_backend_failure_contains_it() {
    let temp_dir = unique_temp_dir("ysa-driver-llvm-ir-failure-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let executable_path = temp_dir.join("demo");

    let error = persist_backend_failure(
        BackendFailure {
            error: BackendError::Llvm("verify failed".to_string()),
            llvm_ir: Some("define i32 @main() { ret i32 0 }\n".to_string()),
        },
        &executable_path,
    );

    match error {
        NativeBuildError::Backend {
            error: BackendError::Llvm(message),
            llvm_ir_path: Some(path),
        } => {
            assert_eq!(message, "verify failed");
            assert_eq!(path, executable_path.with_extension("ll"));
            assert_eq!(
                fs::read_to_string(path).unwrap(),
                "define i32 @main() { ret i32 0 }\n"
            );
        }
        other => panic!("expected backend failure with llvm ir path, got {other:?}"),
    }
}

#[test]
fn builds_and_runs_a_native_host_executable() {
    let temp_dir = unique_temp_dir("ysa-driver-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                main :: proc() i32 {
                    return 41 + 1
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(42));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_fixed_array_index_assignment() {
    let temp_dir = unique_temp_dir("ysa-driver-fixed-array");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                main :: proc() i32 {
                    items : mut [3]i32 = [1, 2, 3]
                    items[1] = 7
                    return items[1]
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_ptr_cast_slice_to_unknown_array() {
    let temp_dir = unique_temp_dir("ysa-driver-ptr-cast-slice-unknown-array");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                write_first :: proc(items: [*]mut i32) void {
                    items[0] = 9
                }

                main :: proc() i32 {
                    alloc :: @createAlloc(.c_alloc)
                    items :: alloc.alloc(i32, 2)
                    write_first(@ptrCast([*]mut i32, items))
                    return items[0]
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_explicit_integer_conversions() {
    let temp_dir = unique_temp_dir("ysa-driver-explicit-integer-conversions");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                main :: proc() u8 {
                    value : u64 = 258
                    low : u8 = @truncate(u8, value)
                    widened : u64 = @intCast(u64, low)
                    return @intCast(u8, widened)
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_mem_set() {
    let temp_dir = unique_temp_dir("ysa-driver-mem-set-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                main :: proc() i32 {
                    alloc :: @createAlloc(.c_alloc)
                    values :: alloc.alloc(i32, 3)
                    @memSet(values, 4)
                    return values[0] + values[1] + values[2]
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(12));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_specialized_generic_proc() {
    let temp_dir = unique_temp_dir("ysa-driver-specialized-generic-proc-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                first :: proc(T: type, items: []T) T {
                    return items[0]
                }

                passthrough :: proc(T: type, items: []T) []T {
                    return items
                }

                main :: proc() i32 {
                    alloc :: @createAlloc(.c_alloc)
                    values :: alloc.alloc(i32, 2)
                    values[0] = 7
                    values[1] = 3
                    same :: passthrough(i32, values)
                    return first(i32, same)
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_defer() {
    let temp_dir = unique_temp_dir("ysa-driver-defer-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                cleanup :: proc(values: []mut i32) void {
                    defer {
                        values[0] = 11
                    }
                    defer {
                        values[0] = 10
                    }
                }

                main :: proc() i32 {
                    alloc :: @createAlloc(.c_alloc)
                    values :: alloc.alloc(i32, 1)
                    values[0] = 1
                    cleanup(values)
                    return values[0]
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(11));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_break_and_continue() {
    let temp_dir = unique_temp_dir("ysa-driver-break-continue-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                main :: proc() i32 {
                    result : mut i64 = 0
                    for 0..<5 |index| {
                        match index == 1 {
                            true => {
                                continue
                            }
                            false => {}
                        }
                        match index == 3 {
                            true => {
                                break
                            }
                            false => {}
                        }
                        result = index
                    }
                    return @intCast(i32, result)
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_reassignable_nonmut_binding() {
    let temp_dir = unique_temp_dir("ysa-driver-reassignable-binding-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                main :: proc() i32 {
                    value : i32 = 1
                    value = 9
                    return value
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_imported_proc_body() {
    let temp_dir = unique_temp_dir("ysa-driver-imported-proc-body-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    let helper_path = temp_dir.join("helper.ysa");
    fs::write(
        &helper_path,
        r#"
                add_one :: proc(value: i32) i32 {
                    return value + 1
                }
            "#,
    )
    .unwrap();
    fs::write(
        &source_path,
        r#"
                helper :: @import("./helper.ysa")

                main :: proc() i32 {
                    return helper.add_one(41)
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(42));
    assert!(output.stdout.is_empty());
}

#[test]
fn reports_diagnostic_for_field_assignment_through_reassignable_nonmut_binding() {
    let temp_dir = unique_temp_dir("ysa-driver-reassignable-nonmut-field-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                Pair :: struct {
                    left : i32,
                    right : i32,
                }

                main :: proc() i32 {
                    pair : Pair = Pair.{
                        left: 1,
                        right: 2,
                    }
                    pair.left = 7
                    return pair.left
                }
            "#,
    )
    .unwrap();

    let output = crate::build::compile_path(source_path.to_str().unwrap()).unwrap();
    assert!(output.mir.is_none());
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diag| diag.message.contains("use `pair : mut Type = value`")),
        "{:#?}",
        output.diagnostics
    );
}

#[test]
fn builds_and_runs_a_native_host_executable_with_string_args() {
    let temp_dir = unique_temp_dir("ysa-driver-args-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                main :: proc(args: []string) u64 {
                    return args.len
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .args(["alpha", "beta", "gamma"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_buffer_reader() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-buffer-reader-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    src :: alloc.alloc(u8, 3)
                    dst :: alloc.alloc(u8, 2)
                    src[0] = 4
                    src[1] = 5
                    src[2] = 9
                    io_value :: std.io.sync()
                    reader : mut std.io.BufferReader = std.io.buffer_reader(src)
                    copied := reader.read(io_value, dst) catch |err| {
                        return 1
                    }
                    match copied == 2 {
                        true => {
                            return dst[0] + dst[1]
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_buffer_writer() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-buffer-writer-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    src :: alloc.alloc(u8, 3)
                    dst :: alloc.alloc(u8, 2)
                    src[0] = 6
                    src[1] = 7
                    src[2] = 9
                    io_value :: std.io.sync()
                    writer : mut std.io.BufferWriter = std.io.buffer_writer(dst)
                    copied := writer.write(io_value, src) catch |err| {
                        return 1
                    }
                    match copied == 2 {
                        true => {
                            return dst[0] + dst[1]
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(13));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_buffered_reader_adapter() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-buffered-reader-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    src :: alloc.alloc(u8, 4)
                    scratch :: alloc.alloc(u8, 2)
                    dst :: alloc.alloc(u8, 4)
                    src[0] = 2
                    src[1] = 3
                    src[2] = 5
                    src[3] = 7
                    io_value :: std.io.sync()
                    base : mut std.io.BufferReader = std.io.buffer_reader(src)
                    buffered : mut std.io.BufferedReader(std.io.BufferReader) = std.io.BufferedReader(std.io.BufferReader).{
                        reader: ^base,
                        buffer: scratch,
                        cursor: 0,
                        end: 0,
                    }
                    copied : u64 = buffered.read(io_value, dst) catch |err| {
                        return 1
                    }
                    more : u64 = buffered.read(io_value, dst[copied..]) catch |err| {
                        return 3
                    }
                    match copied + more == 4 {
                        true => {}
                        false => {
                            return 2
                        }
                    }
                    return dst[0] + dst[1] + dst[2] + dst[3]
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(17));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_buffered_writer_adapter() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-buffered-writer-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    src :: alloc.alloc(u8, 5)
                    scratch :: alloc.alloc(u8, 2)
                    dst :: alloc.alloc(u8, 5)
                    src[0] = 1
                    src[1] = 2
                    src[2] = 3
                    src[3] = 4
                    src[4] = 5
                    io_value :: std.io.sync()
                    base : mut std.io.BufferWriter = std.io.buffer_writer(dst)
                    buffered : mut std.io.BufferedWriter(std.io.BufferWriter) = std.io.BufferedWriter(std.io.BufferWriter).{
                        writer: ^base,
                        buffer: scratch,
                        cursor: 0,
                    }
                    copied : u64 = buffered.write(io_value, src) catch |err| {
                        return 1
                    }
                    match copied == 5 {
                        true => {}
                        false => {
                            return 3
                        }
                    }
                    buffered.flush(io_value) catch |err| {
                        return 2
                    }
                    return dst[0] + dst[1] + dst[2] + dst[3] + dst[4]
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(15));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_read_exact() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-read-exact-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    src :: alloc.alloc(u8, 3)
                    dst :: alloc.alloc(u8, 3)
                    src[0] = 2
                    src[1] = 3
                    src[2] = 4
                    io_value :: std.io.sync()
                    reader : mut std.io.BufferReader = std.io.buffer_reader(src)
                    out :: dst
                    std.io.read_exact(std.io.BufferReader, io_value, ^reader, out) catch |err| {
                        return 1
                    }
                    return dst[0] + dst[1] + dst[2]
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_write_exact() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-write-exact-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    src :: alloc.alloc(u8, 3)
                    dst :: alloc.alloc(u8, 3)
                    src[0] = 5
                    src[1] = 6
                    src[2] = 7
                    io_value :: std.io.sync()
                    writer : mut std.io.BufferWriter = std.io.buffer_writer(dst)
                    bytes :: src
                    std.io.write_exact(std.io.BufferWriter, io_value, ^writer, bytes) catch |err| {
                        return 1
                    }
                    return dst[0] + dst[1] + dst[2]
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(18));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_flush_protocol() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-flush-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    dst :: alloc.alloc(u8, 1)
                    io_value :: std.io.sync()
                    writer : mut std.io.BufferWriter = std.io.buffer_writer(dst)
                    std.io.flush(std.io.BufferWriter, io_value, ^writer) catch |err| {
                        return 1
                    }
                    return 7
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_copy() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-copy-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    src :: alloc.alloc(u8, 5)
                    dst :: alloc.alloc(u8, 5)
                    scratch :: alloc.alloc(u8, 2)
                    src[0] = 1
                    src[1] = 2
                    src[2] = 3
                    src[3] = 4
                    src[4] = 5
                    io_value :: std.io.sync()
                    reader : mut std.io.BufferReader = std.io.buffer_reader(src)
                    writer : mut std.io.BufferWriter = std.io.buffer_writer(dst)
                    copied := std.io.copy(std.io.BufferReader, std.io.BufferWriter, io_value, ^reader, ^writer, scratch) catch |err| {
                        return 1
                    }
                    match copied == 5 {
                        true => {
                            return dst[0] + dst[1] + dst[2] + dst[3] + dst[4]
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(15));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_discard() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-discard-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    src :: alloc.alloc(u8, 4)
                    scratch :: alloc.alloc(u8, 3)
                    src[0] = 9
                    src[1] = 8
                    src[2] = 7
                    src[3] = 6
                    io_value :: std.io.sync()
                    reader : mut std.io.BufferReader = std.io.buffer_reader(src)
                    discarded := std.io.discard(std.io.BufferReader, io_value, ^reader, scratch) catch |err| {
                        return 1
                    }
                    match discarded == 4 {
                        true => {
                            return 4
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(4));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_read_all_alloc() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-read-all-alloc-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    src :: alloc.alloc(u8, 5)
                    src[0] = 2
                    src[1] = 4
                    src[2] = 6
                    src[3] = 8
                    src[4] = 10
                    io_value :: std.io.sync()
                    reader : mut std.io.BufferReader = std.io.buffer_reader(src)
                    out := std.io.read_all_alloc(std.io.BufferReader, io_value, ^reader, alloc, std.io.Limit.limited{3}) catch |err| {
                        return 1
                    }
                    match out.len == 3 {
                        true => {
                            return out[0] + out[1] + out[2]
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(12));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_limit_helpers() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-limit-helpers-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    bytes :: alloc.alloc(u8, 5)
                    bytes[0] = 1
                    bytes[1] = 2
                    bytes[2] = 3
                    bytes[3] = 4
                    bytes[4] = 5

                    limited :: std.io.limit_limited(3)
                    view :: std.io.limit_slice_mut(limited, bytes)
                    match view.len == 3 {
                        true => {}
                        false => {
                            return 1
                        }
                    }

                    remaining_option :: std.io.limit_subtract(limited, 1)
                    match remaining_option {
                        Some(remaining) => {
                            match std.io.limit_to_int(remaining) {
                                Some(value) => {
                                    first : u64 = @intCast(u64, view[0])
                                    second : u64 = @intCast(u64, view[1])
                                    third : u64 = @intCast(u64, view[2])
                                    return @intCast(u8, value + first + second + third)
                                }
                                None => {
                                    return 1
                                }
                            }
                        }
                        None => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(8));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_time_now_and_sleep() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-time-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    io_value :: std.io.sync()
                    before :: io_value.now(std.io.Clock.real{}) catch |err| {
                        return 1
                    }
                    io_value.sleep(std.io.Timeout.duration{std.io.Duration.{
                        nanoseconds: 1000,
                    }}) catch |err| {
                        return 2
                    }
                    after :: io_value.now(std.io.Clock.real{}) catch |err| {
                        return 3
                    }
                    match after.nanoseconds >= before.nanoseconds {
                        true => {
                            return 7
                        }
                        false => {
                            return 4
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_helper_cancellation() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-helper-cancel-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                check_read_exact :: proc(io_value: std.io.Io, reader: ^mut std.io.BufferReader, out: []mut u8) u8 {
                    std.io.read_exact(std.io.BufferReader, io_value, reader, out) catch |err| {
                        match err {
                            .canceled => {
                                return 0
                            }
                            _ => {
                                return 1
                            }
                        }
                    }
                    return 9
                }

                check_write_all :: proc(io_value: std.io.Io, writer: ^mut std.io.BufferWriter, data: []u8) u8 {
                    std.io.write_all(std.io.BufferWriter, io_value, writer, data) catch |err| {
                        match err {
                            .canceled => {
                                return 0
                            }
                            _ => {
                                return 2
                            }
                        }
                    }
                    return 9
                }

                check_read_all_alloc :: proc(io_value: std.io.Io, reader: ^mut std.io.BufferReader, alloc: Allocator) u8 {
                    std.io.read_all_alloc(std.io.BufferReader, io_value, reader, alloc, std.io.Limit.limited{3}) catch |err| {
                        match err {
                            .canceled => {
                                return 0
                            }
                            _ => {
                                return 3
                            }
                        }
                    }
                    return 9
                }

                check_copy :: proc(io_value: std.io.Io, reader: ^mut std.io.BufferReader, writer: ^mut std.io.BufferWriter, scratch: []mut u8) u8 {
                    std.io.copy(std.io.BufferReader, std.io.BufferWriter, io_value, reader, writer, scratch) catch |err| {
                        match err {
                            .canceled => {
                                return 0
                            }
                            _ => {
                                return 4
                            }
                        }
                    }
                    return 9
                }

                check_discard :: proc(io_value: std.io.Io, reader: ^mut std.io.BufferReader, scratch: []mut u8) u8 {
                    std.io.discard(std.io.BufferReader, io_value, reader, scratch) catch |err| {
                        match err {
                            .canceled => {
                                return 0
                            }
                            _ => {
                                return 5
                            }
                        }
                    }
                    return 9
                }

                check_flush :: proc(io_value: std.io.Io, writer: ^mut std.io.BufferWriter) u8 {
                    std.io.flush(std.io.BufferWriter, io_value, writer) catch |err| {
                        match err {
                            .canceled => {
                                return 0
                            }
                            _ => {
                                return 6
                            }
                        }
                    }
                    return 9
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    data :: alloc.alloc(u8, 3)
                    out :: alloc.alloc(u8, 3)
                    scratch :: alloc.alloc(u8, 3)
                    io_value : std.io.Io = std.io.Io.{
                        mode: std.io.Mode.sync{},
                        canceled: true,
                        alloc: alloc,
                        event_loop: None,
                    }
                    reader : mut std.io.BufferReader = std.io.buffer_reader(data)
                    writer : mut std.io.BufferWriter = std.io.buffer_writer(out)
                    read_result :: check_read_exact(io_value, ^reader, out)
                    match read_result == 0 {
                        true => {}
                        false => {
                            return read_result
                        }
                    }
                    write_result :: check_write_all(io_value, ^writer, data)
                    match write_result == 0 {
                        true => {}
                        false => {
                            return write_result
                        }
                    }
                    read_all_result :: check_read_all_alloc(io_value, ^reader, alloc)
                    match read_all_result == 0 {
                        true => {}
                        false => {
                            return read_all_result
                        }
                    }
                    copy_result :: check_copy(io_value, ^reader, ^writer, scratch)
                    match copy_result == 0 {
                        true => {}
                        false => {
                            return copy_result
                        }
                    }
                    discard_result :: check_discard(io_value, ^reader, scratch)
                    match discard_result == 0 {
                        true => {}
                        false => {
                            return discard_result
                        }
                    }
                    flush_result :: check_flush(io_value, ^writer)
                    match flush_result == 0 {
                        true => {
                            return 7
                        }
                        false => {
                            return flush_result
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_sync_future_and_group_tasks() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-sync-future-group-tasks-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                noop :: proc() std.io.Error!void {
                    return
                }

                main :: proc() u8 {
                    io_value :: std.io.sync()
                    future : mut std.io.Future = io_value.async(noop) catch |err| {
                        return 1
                    }
                    io_value.await(^future) catch |err| {
                        return 2
                    }
                    group : mut std.io.Group = std.io.group()
                    io_value.group_async(^group, noop) catch |err| {
                        return 3
                    }
                    io_value.group_wait(^group) catch |err| {
                        return 4
                    }
                    match group.completed == 1 {
                        true => {
                            return 7
                        }
                        false => {
                            return 5
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_typed_future_value_storage() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-typed-future-value-storage-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    value : mut ^mut u8 = alloc.create(u8)
                    value^ = 7
                    future : std.io.FutureValue(u8) = std.io.FutureValue(u8).{
                        done: true,
                        canceled: false,
                        failed: false,
                        failure: None,
                        value: Some(value),
                    }
                    match future.done {
                        true => {}
                        false => {
                            return 1
                        }
                    }
                    match future.value {
                        Some(value) => {
                            return value^
                        }
                        None => {
                            return 2
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_sync_typed_future_task() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-sync-typed-future-task-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                produce :: proc() std.io.Error!u8 {
                    return 7
                }

                main :: proc() u8 {
                    io_value :: std.io.sync()
                    value : mut std.io.FutureValue(u8) = std.io.FutureValue(u8).{
                        done: false,
                        canceled: false,
                        failed: false,
                        failure: None,
                        value: None,
                    }
                    future : mut std.io.Future = io_value.async_value(u8, produce, ^value) catch |err| {
                        return 1
                    }
                    io_value.await_value(u8, ^future, ^value) catch |err| {
                        return 2
                    }
                    match value.value {
                        Some(result) => {
                            return result^
                        }
                        None => {
                            return 3
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_sync_typed_future_task_errors() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-sync-typed-future-task-errors-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                fail_task :: proc() std.io.Error!u8 {
                    return std.io.Error.timeout
                }

                main :: proc() u8 {
                    io_value :: std.io.sync()
                    value : mut std.io.FutureValue(u8) = std.io.FutureValue(u8).{
                        done: false,
                        canceled: false,
                        failed: false,
                        failure: None,
                        value: None,
                    }
                    future : mut std.io.Future = io_value.async_value(u8, fail_task, ^value) catch |err| {
                        return 1
                    }
                    io_value.await_value(u8, ^future, ^value) catch |err| {
                        match err {
                            .timeout => {
                                match value.failed {
                                    true => {
                                        return 7
                                    }
                                    false => {
                                        return 3
                                    }
                                }
                            }
                            _ => {
                                return 2
                            }
                        }
                    }
                    return 4
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_sync_future_task_errors() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-sync-future-task-errors-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                fail_task :: proc() std.io.Error!void {
                    return std.io.Error.timeout
                }

                main :: proc() u8 {
                    io_value :: std.io.sync()
                    future : mut std.io.Future = io_value.async(fail_task) catch |err| {
                        return 1
                    }
                    io_value.await(^future) catch |err| {
                        match err {
                            .timeout => {
                                return 7
                            }
                            _ => {
                                return 2
                            }
                        }
                    }
                    return 3
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_sync_group_task_errors() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-sync-group-task-errors-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                fail_task :: proc() std.io.Error!void {
                    return std.io.Error.timeout
                }

                main :: proc() u8 {
                    io_value :: std.io.sync()
                    group : mut std.io.Group = std.io.group()
                    io_value.group_async(^group, fail_task) catch |err| {
                        return 3
                    }
                    io_value.group_wait(^group) catch |err| {
                        match err {
                            .timeout => {
                                return 7
                            }
                            _ => {
                                return 4
                            }
                        }
                    }
                    return 5
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_sync_cancellation_controls() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-sync-cancel-controls-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    io_value :: std.io.sync()
                    group : mut std.io.Group = std.io.group()
                    io_value.group_cancel(^group)
                    io_value.group_wait(^group) catch |err| {
                        match err {
                            .canceled => {
                                return 7
                            }
                            _ => {
                                return 2
                            }
                        }
                    }
                    return 3
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_platform_thread_identity() {
    let temp_dir = unique_temp_dir("ysa-driver-std-platform-thread-identity-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    current :: std.platform.thread.self()
                    same :: std.platform.thread.equal(current, current)
                    match same {
                        true => {
                            return 7
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_threaded_future_task() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-threaded-future-task-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                noop :: proc() std.io.Error!void {
                    return
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.threaded(alloc)
                    future : mut std.io.Future = io_value.async(noop) catch |err| {
                        return 1
                    }
                    io_value.await(^future) catch |err| {
                        return 2
                    }
                    return 7
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_threaded_future_task_errors() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-threaded-future-task-errors-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                fail_task :: proc() std.io.Error!void {
                    return std.io.Error.timeout
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.threaded(alloc)
                    future : mut std.io.Future = io_value.async(fail_task) catch |err| {
                        return 1
                    }
                    io_value.await(^future) catch |err| {
                        match err {
                            .timeout => {
                                return 7
                            }
                            _ => {
                                return 2
                            }
                        }
                    }
                    return 3
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_threaded_typed_future_task() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-threaded-typed-future-task-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                produce :: proc() std.io.Error!u8 {
                    return 7
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.threaded(alloc)
                    value : mut std.io.FutureValue(u8) = std.io.FutureValue(u8).{
                        done: false,
                        canceled: false,
                        failed: false,
                        failure: None,
                        value: None,
                    }
                    future : mut std.io.Future = io_value.async_value(u8, produce, ^value) catch |err| {
                        return 1
                    }
                    io_value.await_value(u8, ^future, ^value) catch |err| {
                        return 2
                    }
                    match value.value {
                        Some(result) => {
                            return result^
                        }
                        None => {
                            return 3
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_threaded_group_tasks() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-threaded-group-tasks-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                noop :: proc() std.io.Error!void {
                    return
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.threaded(alloc)
                    group : mut std.io.Group = std.io.group()
                    io_value.group_async(^group, noop) catch |err| {
                        return 1
                    }
                    io_value.group_async(^group, noop) catch |err| {
                        return 2
                    }
                    io_value.group_wait(^group) catch |err| {
                        return 3
                    }
                    match group.completed == 2 {
                        true => {
                            return 7
                        }
                        false => {
                            return 4
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_threaded_group_task_errors() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-threaded-group-task-errors-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                fail_task :: proc() std.io.Error!void {
                    return std.io.Error.timeout
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.threaded(alloc)
                    group : mut std.io.Group = std.io.group()
                    io_value.group_async(^group, fail_task) catch |err| {
                        return 1
                    }
                    io_value.group_wait(^group) catch |err| {
                        match err {
                            .timeout => {
                                match group.completed == 1 {
                                    true => {
                                        return 7
                                    }
                                    false => {
                                        return 4
                                    }
                                }
                            }
                            _ => {
                                return 2
                            }
                        }
                    }
                    return 3
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_evented_future_task() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-evented-future-task-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                noop :: proc() std.io.Error!void {
                    return
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.evented(alloc)
                    future : mut std.io.Future = io_value.async(noop) catch |err| {
                        return 1
                    }
                    io_value.await(^future) catch |err| {
                        return 2
                    }
                    return 7
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_evented_future_task_errors() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-evented-future-task-errors-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                fail_task :: proc() std.io.Error!void {
                    return std.io.Error.timeout
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.evented(alloc)
                    future : mut std.io.Future = io_value.async(fail_task) catch |err| {
                        return 1
                    }
                    io_value.await(^future) catch |err| {
                        match err {
                            .timeout => {
                                return 7
                            }
                            _ => {
                                return 2
                            }
                        }
                    }
                    return 3
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_evented_typed_future_task() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-evented-typed-future-task-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                produce :: proc() std.io.Error!u8 {
                    return 7
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.evented(alloc)
                    value : mut std.io.FutureValue(u8) = std.io.FutureValue(u8).{
                        done: false,
                        canceled: false,
                        failed: false,
                        failure: None,
                        value: None,
                    }
                    future : mut std.io.Future = io_value.async_value(u8, produce, ^value) catch |err| {
                        return 1
                    }
                    io_value.await_value(u8, ^future, ^value) catch |err| {
                        return 2
                    }
                    match value.value {
                        Some(result) => {
                            return result^
                        }
                        None => {
                            return 3
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_evented_group_tasks() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-evented-group-tasks-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                noop :: proc() std.io.Error!void {
                    return
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.evented(alloc)
                    group : mut std.io.Group = std.io.group()
                    io_value.group_async(^group, noop) catch |err| {
                        return 1
                    }
                    io_value.group_async(^group, noop) catch |err| {
                        return 2
                    }
                    io_value.group_wait(^group) catch |err| {
                        return 3
                    }
                    match group.completed == 2 {
                        true => {
                            return 7
                        }
                        false => {
                            return 4
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_io_evented_group_task_errors() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-evented-group-task-errors-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                fail_task :: proc() std.io.Error!void {
                    return std.io.Error.timeout
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.evented(alloc)
                    group : mut std.io.Group = std.io.group()
                    io_value.group_async(^group, fail_task) catch |err| {
                        return 1
                    }
                    io_value.group_wait(^group) catch |err| {
                        match err {
                            .timeout => {
                                match group.completed == 1 {
                                    true => {
                                        return 7
                                    }
                                    false => {
                                        return 4
                                    }
                                }
                            }
                            _ => {
                                return 2
                            }
                        }
                    }
                    return 3
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_platform_event_poll() {
    let temp_dir = unique_temp_dir("ysa-driver-std-platform-event-poll-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    events :: alloc.alloc(std.platform.event.Event, 1)
                    events[0] = std.platform.event.Event.{
                        fd: -1,
                        events: 0,
                        revents: 3,
                    }
                    count :: std.platform.event.poll(events, 0)
                    match count == 0 {
                        true => {
                            return 7
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_file_round_trip() {
    let temp_dir = unique_temp_dir("ysa-driver-std-file-round-trip-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    let data_path = temp_dir.join("data.txt");
    fs::write(
        &source_path,
        format!(
            r#"
                std :: @import("std")

                main :: proc() u8 {{
                    alloc :: @createAlloc(.c_alloc)
                    out :: alloc.alloc(u8, 3)
                    out[0] = 10
                    out[1] = 20
                    out[2] = 30
                    input :: alloc.alloc(u8, 3)
                    io_value :: std.io.sync()
                    dir : mut std.file.Dir = std.file.cwd()
                    created : mut std.file.File = dir.create(io_value, "{}", std.file.create_write_truncate()) catch |err| {{
                        return 1
                    }}
                    std.io.write_all(std.file.File, io_value, ^created, out) catch |err| {{
                        return 2
                    }}
                    std.io.flush(std.file.File, io_value, ^created) catch |err| {{
                        return 2
                    }}
                    created.close(io_value) catch |err| {{
                        return 2
                    }}
                    opened : mut std.file.File = dir.open(io_value, "{}", std.file.open_read_only()) catch |err| {{
                        return 3
                    }}
                    std.io.read_exact(std.file.File, io_value, ^opened, input) catch |err| {{
                        return 4
                    }}
                    opened.close(io_value) catch |err| {{
                        return 4
                    }}
                    return input[0] + input[1] + input[2]
                }}
            "#,
            data_path.display(),
            data_path.display()
        ),
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(60));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_file_process_streams() {
    let temp_dir = unique_temp_dir("ysa-driver-std-file-process-streams-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    proc_state :: std.file.process()
                    total :: proc_state.stdin.handle.fd + proc_state.stdout.handle.fd + proc_state.stderr.handle.fd
                    return @intCast(u8, total)
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_path_helpers() {
    let temp_dir = unique_temp_dir("ysa-driver-std-path-helpers-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    pbase :: std.path.basename("/tmp/archive.tar")
                    dir :: std.path.dirname("/tmp/archive.tar")
                    ext_option :: std.path.extension("/tmp/archive.tar")
                    match ext_option {
                        Some(ext) => {
                            match pbase.len == 11 {
                                true => {}
                                false => {
                                    return 2
                                }
                            }
                            match dir.len == 4 {
                                true => {}
                                false => {
                                    return 3
                                }
                            }
                            match ext.len == 3 {
                                true => {}
                                false => {
                                    return 4
                                }
                            }
                            match std.path.join_needs_separator("/tmp", "file") {
                                true => {}
                                false => {
                                    return 5
                                }
                            }
                            return @intCast(u8, pbase.len + dir.len + ext.len + 28)
                        }
                        None => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(46));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_file_stat_flags_and_errors() {
    let temp_dir = unique_temp_dir("ysa-driver-std-file-stat-flags-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    let data_path = temp_dir.join("data.txt");
    let child_dir = temp_dir.join("child");
    fs::write(
        &source_path,
        format!(
            r#"
                std :: @import("std")

                main :: proc() u8 {{
                    alloc :: @createAlloc(.c_alloc)
                    data :: alloc.alloc(u8, 4)
                    data[0] = 1
                    data[1] = 2
                    data[2] = 3
                    data[3] = 4
                    io_value :: std.io.sync()
                    canceled_io : std.io.Io = std.io.Io.{{
                        mode: std.io.Mode.sync{{}},
                        canceled: true,
                        alloc: alloc,
                        event_loop: None,
                    }}
                    dir : mut std.file.Dir = std.file.cwd()
                    created : mut std.file.File = dir.create(io_value, "{}", std.file.create_read_write_truncate()) catch |err| {{
                        return 1
                    }}
                    std.io.write_all(std.file.File, io_value, ^created, data) catch |err| {{
                        return 2
                    }}
                    stat :: created.stat(io_value) catch |err| {{
                        return 3
                    }}
                    match stat.size == 4 {{
                        true => {{}}
                        false => {{
                            return 4
                        }}
                    }}
                    match stat.kind {{
                        .file => {{}}
                        _ => {{
                            return 5
                        }}
                    }}
                    created.close(io_value) catch |err| {{
                        return 6
                    }}
                    closed_read := created.read(io_value, data) catch |err| {{
                        match err {{
                            .closed => {{
                                give 8
                            }}
                            _ => {{
                                give 6
                            }}
                        }}
                    }}
                    match closed_read == 8 {{
                        true => {{}}
                        false => {{
                            return 7
                        }}
                    }}
                    dir.make_dir(io_value, "{}") catch |err| {{
                        return 8
                    }}
                    child_stat :: dir.stat_path(io_value, "{}") catch |err| {{
                        return 9
                    }}
                    match child_stat.kind {{
                        .directory => {{}}
                        _ => {{
                            return 10
                        }}
                    }}
                    dir.stat_path(canceled_io, "{}") catch |err| {{
                        match err {{
                            .canceled => {{
                                return 11
                            }}
                            _ => {{
                                return 12
                            }}
                        }}
                    }}
                    return 13
                }}
            "#,
            data_path.display(),
            child_dir.display(),
            child_dir.display(),
            data_path.display()
        ),
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(11));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_imported_std_file_directory_iteration() {
    let temp_dir = unique_temp_dir("ysa-driver-std-file-dir-iteration-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    let dir_path = temp_dir.join("entries");
    fs::create_dir_all(&dir_path).unwrap();
    fs::write(dir_path.join("target.txt"), "hello").unwrap();
    fs::write(dir_path.join("other.txt"), "ignored").unwrap();
    fs::write(
        &source_path,
        format!(
            r#"
                std :: @import("std")

                is_target :: proc(name: []u8) bool {{
                    match name.len == 10 {{
                        true => {{}}
                        false => {{
                            return false
                        }}
                    }}
                    match name.ptr[0] == 116 {{
                        true => {{}}
                        false => {{
                            return false
                        }}
                    }}
                    match name.ptr[1] == 97 {{
                        true => {{}}
                        false => {{
                            return false
                        }}
                    }}
                    match name.ptr[2] == 114 {{
                        true => {{}}
                        false => {{
                            return false
                        }}
                    }}
                    match name.ptr[3] == 103 {{
                        true => {{}}
                        false => {{
                            return false
                        }}
                    }}
                    match name.ptr[4] == 101 {{
                        true => {{}}
                        false => {{
                            return false
                        }}
                    }}
                    match name.ptr[5] == 116 {{
                        true => {{}}
                        false => {{
                            return false
                        }}
                    }}
                    return true
                }}

                main :: proc() u8 {{
                    alloc :: @createAlloc(.c_alloc)
                    buffer :: alloc.alloc(u8, 512)
                    scratch :: alloc.alloc(u8, 64)
                    io_value :: std.io.sync()
                    cwd : mut std.file.Dir = std.file.cwd()
                    dir : mut std.file.Dir = cwd.open_dir(io_value, "{}") catch |err| {{
                        return 1
                    }}
                    iter : mut std.file.DirIterator = dir.iterate(buffer)
                    found : bool = false
                    keep_going : bool = true
                    while keep_going {{
                        entry :: iter.next(io_value, scratch) catch |err| {{
                            return 2
                        }}
                        match entry.eof {{
                            true => {{
                                keep_going = false
                            }}
                            false => {{
                                match is_target(entry.name) {{
                                    true => {{
                                        match entry.kind {{
                                            .file => {{
                                                found = true
                                                keep_going = false
                                            }}
                                            _ => {{
                                                return 3
                                            }}
                                        }}
                                    }}
                                    false => {{}}
                                }}
                            }}
                        }}
                    }}
                    dir.close(io_value) catch |err| {{
                        return 5
                    }}
                    match found {{
                        true => {{
                            return 7
                        }}
                        false => {{
                            return 4
                        }}
                    }}
                }}
            "#,
            dir_path.display()
        ),
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_string_match() {
    let temp_dir = unique_temp_dir("ysa-driver-string-match-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                main :: proc() i32 {
                    value :: "yes"
                    match value {
                        "yes" => {
                            return 7
                        }
                        _ => {
                            return 0
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_structs() {
    let temp_dir = unique_temp_dir("ysa-driver-struct-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                Vec2 :: struct {
                    x : i32,
                    y : i32,
                }

                main :: proc() i32 {
                    point : Vec2 : Vec2.{
                        x: 40,
                        y: 2,
                    }
                    return point.x + point.y
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(42));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_mut_struct_param_calls() {
    let temp_dir = unique_temp_dir("ysa-driver-struct-mut-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                Pair :: struct {
                    left : i32,
                    right : i32,
                }

                swap_field :: proc(pair: ^mut Pair) {
                    temp :: pair^.left
                    pair^.left = pair^.right
                    pair^.right = temp
                }

                main :: proc() i32 {
                    pair : mut Pair = Pair.{
                        left: 10,
                        right: 32,
                    }
                    swap_field(^pair)
                    return pair.left
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(32));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_inclusive_max_bound_range() {
    let temp_dir = unique_temp_dir("ysa-driver-inclusive-range-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                main :: proc() i32 {
                    start : i32 = 2147483647
                    count : i32 = 0
                    for start..=start |value| {
                        count = count + 1
                    }
                    match count {
                        1 => {
                            return 0
                        }
                        _ => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_nested_pointer_field_write() {
    let temp_dir = unique_temp_dir("ysa-driver-nested-pointer-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                Pair :: struct {
                    left : i32,
                    right : i32,
                }

                main :: proc() i32 {
                    pair : mut Pair = Pair.{
                        left: 10,
                        right: 32,
                    }
                    ptr :: ^pair
                    ptr_ptr :: ^ptr
                    ptr_ptr^^.left = 77
                    return pair.left
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(77));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_nested_struct_pointer_chain() {
    let temp_dir = unique_temp_dir("ysa-driver-nested-struct-chain-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                Tail :: struct {
                    value : i32,
                }

                Node :: struct {
                    value : i32,
                    next : ^Tail,
                }

                List :: struct {
                    head : ^Node,
                }

                main :: proc() i32 {
                    tail : Tail = Tail.{
                        value: 32,
                    }
                    head : Node = Node.{
                        value: 10,
                        next: ^tail,
                    }
                    list : List = List.{
                        head: ^head,
                    }
                    return list.head^.value + list.head^.next^.value
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(42));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_option_pointer_match_chain() {
    let temp_dir = unique_temp_dir("ysa-driver-option-pointer-chain-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                Node :: struct {
                    value : i32,
                    next : ?^Node,
                }

                main :: proc() i32 {
                    tail : Node = Node.{
                        value: 32,
                        next: None,
                    }
                    head : Node = Node.{
                        value: 10,
                        next: Some(^tail),
                    }
                    match head.next {
                        Some(node) => {
                            return head.value + node^.value
                        }
                        None => {
                            return 0
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(42));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_tag_match() {
    let temp_dir = unique_temp_dir("ysa-driver-tag-match-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                MyTag :: tag {
                    num : i32,
                    flag : bool,
                }

                main :: proc() i32 {
                    value : MyTag = MyTag.num{7}
                    match value {
                        .num |item| => {
                            return item
                        }
                        .flag |_| => {
                            return 0
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_tag_struct_payload() {
    let temp_dir = unique_temp_dir("ysa-driver-tag-struct-payload-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                Pair :: struct {
                    left : i32,
                    right : i32,
                }

                MyTag :: tag {
                    pair : Pair,
                    flag : bool,
                }

                main :: proc() i32 {
                    value : MyTag = MyTag.pair{Pair.{
                        left: 10,
                        right: 32,
                    }}
                    match value {
                        .pair |item| => {
                            return item.right
                        }
                        .flag |_| => {
                            return 0
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(32));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_empty_tag_variant() {
    let temp_dir = unique_temp_dir("ysa-driver-tag-empty-variant-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                MyTag :: tag {
                    empty : void,
                    int : i32,
                }

                main :: proc() i32 {
                    value : MyTag = MyTag.empty{}
                    match value {
                        .empty => {
                            return 0
                        }
                        .int |item| => {
                            return item
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_float_literals_and_ordered_comparisons() {
    let temp_dir = unique_temp_dir("ysa-driver-float-ops-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                main :: proc() i32 {
                    a : f32 = 1.5
                    b : f32 = 2.0
                    sum : f32 = a +. b
                    less : bool = sum <. 4.0
                    equal : bool = sum ==. 3.5
                    ok : bool = not false

                    match less {
                        true => {
                            match equal {
                                true => {
                                    match ok {
                                        true => {
                                            return 0
                                        }
                                        false => {
                                            return 3
                                        }
                                    }
                                }
                                false => {
                                    return 2
                                }
                            }
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_float_proc_params_and_returns() {
    let temp_dir = unique_temp_dir("ysa-driver-float-proc-signature-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                scale :: proc(value: f32, factor: f32) f32 {
                    return value *. factor
                }

                bias :: proc(value: f32) f32 {
                    return value +. 1.5
                }

                main :: proc() i32 {
                    scaled : f32 = scale(2.0, 3.0)
                    shifted : f32 = bias(scaled)

                    match shifted ==. 7.5 {
                        true => {
                            return 0
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_nested_float_struct_updates() {
    let temp_dir = unique_temp_dir("ysa-driver-nested-float-struct-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                Vector2 :: struct {
                    x : f32,
                    y : f32,
                }

                Transform :: struct {
                    position : Vector2,
                    velocity : Vector2,
                }

                step :: proc(state: Transform, dt: f32) Transform {
                    return Transform.{
                        position: Vector2.{
                            x: state.position.x +. state.velocity.x *. dt,
                            y: state.position.y +. state.velocity.y *. dt,
                        },
                        velocity: state.velocity,
                    }
                }

                main :: proc() i32 {
                    state : Transform = Transform.{
                        position: Vector2.{ x: 1.0, y: 2.0 },
                        velocity: Vector2.{ x: 4.0, y: 6.0 },
                    }
                    next : Transform = step(state, 0.5)

                    match next.position.x ==. 3.0 {
                        true => {
                            match next.position.y ==. 5.0 {
                                true => {
                                    return 0
                                }
                                false => {
                                    return 2
                                }
                            }
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_raylib_color_struct_abi() {
    if native_e2e_target() != Target::LINUX_X86_64 {
        eprintln!(
            "skipping raylib ABI integration test because aggregate C ABI tests currently target Linux x86_64 only"
        );
        return;
    }
    if !has_pkg_config_library("raylib") {
        eprintln!("skipping raylib ABI integration test because `raylib` is not installed");
        return;
    }

    let temp_dir = unique_temp_dir("ysa-driver-raylib-color-abi-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                @link(@systemLibrary("raylib"))

                Color :: struct {
                    r : u8,
                    g : u8,
                    b : u8,
                    a : u8,
                }

                GetColor :: @extern(.c, "GetColor", proc(hexValue: u32) Color)
                ColorToInt :: @extern(.c, "ColorToInt", proc(color: Color) i32)

                main :: proc() i32 {
                    color : Color = GetColor(287454020)
                    roundtrip : i32 = ColorToInt(color)
                    match roundtrip {
                        287454020 => {
                            return 0
                        }
                        _ => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_raylib_vector4_struct_abi() {
    if native_e2e_target() != Target::LINUX_X86_64 {
        eprintln!(
            "skipping raylib ABI integration test because aggregate C ABI tests currently target Linux x86_64 only"
        );
        return;
    }
    if !has_pkg_config_library("raylib") {
        eprintln!("skipping raylib ABI integration test because `raylib` is not installed");
        return;
    }

    let temp_dir = unique_temp_dir("ysa-driver-raylib-vector4-abi-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                @link(@systemLibrary("raylib"))

                Vector4 :: struct {
                    x : f32,
                    y : f32,
                    z : f32,
                    w : f32,
                }

                Color :: struct {
                    r : u8,
                    g : u8,
                    b : u8,
                    a : u8,
                }

                Vector4Zero :: @extern(.c, "Vector4Zero", proc() Vector4)
                Vector4One :: @extern(.c, "Vector4One", proc() Vector4)
                Vector4Add :: @extern(.c, "Vector4Add", proc(lhs: Vector4, rhs: Vector4) Vector4)
                ColorFromNormalized :: @extern(.c, "ColorFromNormalized", proc(normalized: Vector4) Color)

                main :: proc() i32 {
                    base : Vector4 = Vector4Zero()
                    ones : Vector4 = Vector4One()
                    normalized : Vector4 = Vector4Add(base, ones)
                    color : Color = ColorFromNormalized(normalized)
                    match color.r {
                        255 => {
                            match color.g {
                                255 => {
                                    match color.b {
                                        255 => {
                                            match color.a {
                                                255 => {
                                                    return 0
                                                }
                                                _ => {
                                                    return 1
                                                }
                                            }
                                        }
                                        _ => {
                                            return 1
                                        }
                                    }
                                }
                                _ => {
                                    return 1
                                }
                            }
                        }
                        _ => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_raylib_rectangle_struct_abi() {
    if native_e2e_target() != Target::LINUX_X86_64 {
        eprintln!(
            "skipping raylib ABI integration test because aggregate C ABI tests currently target Linux x86_64 only"
        );
        return;
    }
    if !has_pkg_config_library("raylib") {
        eprintln!("skipping raylib ABI integration test because `raylib` is not installed");
        return;
    }

    let temp_dir = unique_temp_dir("ysa-driver-raylib-rectangle-abi-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                @link(@systemLibrary("raylib"))

                Rectangle :: struct {
                    x : f32,
                    y : f32,
                    width : f32,
                    height : f32,
                }

                CheckCollisionRecs :: @extern(.c, "CheckCollisionRecs", proc(left: Rectangle, right: Rectangle) bool)
                GetCollisionRec :: @extern(.c, "GetCollisionRec", proc(left: Rectangle, right: Rectangle) Rectangle)

                main :: proc() i32 {
                    left : Rectangle = Rectangle.{
                        x: 0.0,
                        y: 0.0,
                        width: 4.0,
                        height: 4.0,
                    }
                    right : Rectangle = Rectangle.{
                        x: 2.0,
                        y: 1.0,
                        width: 5.0,
                        height: 6.0,
                    }
                    overlap : Rectangle = GetCollisionRec(left, right)
                    match CheckCollisionRecs(left, right) {
                        true => {
                            match overlap.x ==. 2.0 {
                                true => {
                                    match overlap.y ==. 1.0 {
                                        true => {
                                            match overlap.width ==. 2.0 {
                                                true => {
                                                    match overlap.height ==. 3.0 {
                                                        true => {
                                                            return 0
                                                        }
                                                        false => {
                                                            return 1
                                                        }
                                                    }
                                                }
                                                false => {
                                                    return 1
                                                }
                                            }
                                        }
                                        false => {
                                            return 1
                                        }
                                    }
                                }
                                false => {
                                    return 1
                                }
                            }
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_pointer_length_struct_abi() {
    if native_e2e_target() != Target::LINUX_X86_64 {
        eprintln!(
            "skipping pointer-length struct ABI test because it currently targets Linux x86_64 only"
        );
        return;
    }

    let temp_dir = unique_temp_dir("ysa-driver-pointer-length-struct-abi-test");
    fs::create_dir_all(&temp_dir).unwrap();

    let c_path = temp_dir.join("pair.c");
    let object_path = temp_dir.join("pair.o");
    fs::write(
        &c_path,
        r#"
            #include <stdint.h>

            typedef struct {
                const unsigned char *ptr;
                uintptr_t len;
            } Pair;

            Pair pair_identity(Pair value) {
                return value;
            }

            int pair_is_hello(Pair value) {
                return value.len == 5 && value.ptr[0] == 'h';
            }
        "#,
    )
    .unwrap();
    compile_c_object(&c_path, &object_path);

    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                Pair :: struct {
                    ptr : [*]u8,
                    len : u64,
                }

                pair_identity :: @extern(.c, "pair_identity", proc(value: Pair) Pair)
                pair_is_hello :: @extern(.c, "pair_is_hello", proc(value: Pair) bool)

                main :: proc() i32 {
                    text : string = "hello"
                    value : Pair = Pair.{
                        ptr: text.ptr,
                        len: 5,
                    }
                    match pair_is_hello(pair_identity(value)) {
                        true => {
                            return 0
                        }
                        false => {
                            return 1
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            toolchain: NativeToolchainOptions {
                link_args: vec![object_path.to_string_lossy().into_owned()].into(),
                ..NativeToolchainOptions::default()
            },
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_bool_struct_abi() {
    if native_e2e_target() != Target::LINUX_X86_64 {
        eprintln!("skipping bool struct ABI test because it currently targets Linux x86_64 only");
        return;
    }

    let temp_dir = unique_temp_dir("ysa-driver-extern-bool-struct-abi-test");
    fs::create_dir_all(&temp_dir).unwrap();

    let c_path = temp_dir.join("flags.c");
    let object_path = temp_dir.join("flags.o");
    fs::write(
        &c_path,
        r#"
            typedef struct {
                _Bool enabled;
                int code;
            } Flags;

            Flags flags_identity(Flags value) {
                return value;
            }
        "#,
    )
    .unwrap();
    compile_c_object(&c_path, &object_path);

    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                Flags :: struct {
                    enabled : bool,
                    code : i32,
                }

                flags_identity :: @extern(.c, "flags_identity", proc(value: Flags) Flags)

                main :: proc() i32 {
                    value : Flags = Flags.{
                        enabled: true,
                        code: 7,
                    }
                    result : Flags = flags_identity(value)
                    match result.enabled {
                        true => {
                            return result.code
                        }
                        false => {
                            return 0
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            toolchain: NativeToolchainOptions {
                link_args: vec![object_path.to_string_lossy().into_owned()].into(),
                ..NativeToolchainOptions::default()
            },
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_nested_struct_abi() {
    if native_e2e_target() != Target::LINUX_X86_64 {
        eprintln!("skipping nested struct ABI test because it currently targets Linux x86_64 only");
        return;
    }

    let temp_dir = unique_temp_dir("ysa-driver-extern-nested-struct-abi-test");
    fs::create_dir_all(&temp_dir).unwrap();

    let c_path = temp_dir.join("outer.c");
    let object_path = temp_dir.join("outer.o");
    fs::write(
        &c_path,
        r#"
            typedef struct {
                int value;
            } Inner;

            typedef struct {
                Inner inner;
            } Outer;

            Outer outer_identity(Outer value) {
                return value;
            }
        "#,
    )
    .unwrap();
    compile_c_object(&c_path, &object_path);

    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                Inner :: struct {
                    value : i32,
                }

                Outer :: struct {
                    inner : Inner,
                }

                outer_identity :: @extern(.c, "outer_identity", proc(value: Outer) Outer)

                main :: proc() i32 {
                    value : Outer = Outer.{
                        inner: Inner.{
                            value: 7,
                        },
                    }
                    result : Outer = outer_identity(value)
                    return result.inner.value
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            toolchain: NativeToolchainOptions {
                link_args: vec![object_path.to_string_lossy().into_owned()].into(),
                ..NativeToolchainOptions::default()
            },
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_a_native_host_executable_with_mixed_float_plain_struct_abi() {
    if native_e2e_target() != Target::LINUX_X86_64 {
        eprintln!(
            "skipping mixed float/plain struct ABI test because it currently targets Linux x86_64 only"
        );
        return;
    }

    let temp_dir = unique_temp_dir("ysa-driver-extern-mixed-float-plain-abi-test");
    fs::create_dir_all(&temp_dir).unwrap();

    let c_path = temp_dir.join("mixed.c");
    let object_path = temp_dir.join("mixed.o");
    fs::write(
        &c_path,
        r#"
            typedef struct {
                float scale;
                int code;
            } Mixed;

            Mixed mixed_identity(Mixed value) {
                return value;
            }
        "#,
    )
    .unwrap();
    compile_c_object(&c_path, &object_path);

    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                Mixed :: struct {
                    scale : f32,
                    code : i32,
                }

                mixed_identity :: @extern(.c, "mixed_identity", proc(value: Mixed) Mixed)

                main :: proc() i32 {
                    value : Mixed = Mixed.{
                        scale: 1.0,
                        code: 7,
                    }
                    result : Mixed = mixed_identity(value)
                    match result.scale ==. 1.0 {
                        true => {
                            return result.code
                        }
                        false => {
                            return 0
                        }
                    }
                }
            "#,
    )
    .unwrap();

    let artifact = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            toolchain: NativeToolchainOptions {
                link_args: vec![object_path.to_string_lossy().into_owned()].into(),
                ..NativeToolchainOptions::default()
            },
            ..NativeBuildOptions::default()
        },
    )
    .unwrap();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}

#[test]
fn returns_diagnostics_for_invalid_input_before_requesting_mir() {
    let temp_dir = unique_temp_dir("ysa-driver-invalid-before-mir-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                main :: proc() i32 {
                    value := )
                    return 0
                }
            "#,
    )
    .unwrap();

    let output = crate::build::compile_path(source_path.to_str().unwrap()).unwrap();
    assert!(!output.diagnostics.is_empty());
    assert!(output.mir.is_none());
}

#[test]
fn rejects_top_level_non_proc_main_during_native_build() {
    let temp_dir = unique_temp_dir("ysa-driver-main-reserved-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                main :: struct {
                    value : i32,
                }
            "#,
    )
    .unwrap();

    match build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    ) {
        Err(NativeBuildError::Diagnostics(diagnostics)) => {
            assert!(
                diagnostics
                    .iter()
                    .any(|diag| diag.message.contains("reserved for the program entry proc"))
            );
        }
        other => panic!("expected reserved main diagnostics, got {other:?}"),
    }
}

#[test]
fn aarch64_build_rejects_invalid_explicit_sysroot() {
    let temp_dir = unique_temp_dir("ysa-driver-aarch64-test");
    fs::create_dir_all(&temp_dir).unwrap();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                main :: proc() i32 {
                    return 1
                }
            "#,
    )
    .unwrap();

    let result = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: Target::LINUX_AARCH64,
            output_path: Some(temp_dir.join("demo")),
            toolchain: NativeToolchainOptions {
                sysroot: Some(temp_dir.join("missing-sysroot")),
                ..NativeToolchainOptions::default()
            },
            ..NativeBuildOptions::default()
        },
    );

    match result {
        Err(NativeBuildError::Unsupported(message)) => {
            assert!(message.contains("toolchain sysroot must point at an existing directory"));
        }
        other => panic!("expected unsupported sysroot error, got {other:?}"),
    }
}
