use std::{fs, path::PathBuf, process::Command};

use ysa_backend_llvm::{BackendError, BackendFailure, LlvmCodeModel, LlvmRelocationModel};
use ysa_target::Target;

use crate::{
    build::{
        build_defaults_for_input, build_native_executable, host_target, host_target_for,
        module_uses_alloc_runtime, parse_profile_name, parse_target_name, persist_backend_failure,
        resolve_toolchain, unique_temp_dir,
    },
    config::{load_project_config_for_input, merge_llvm_options, merge_toolchain_options},
    types::{
        AARCH64_SYSROOT_ENV, BackendKind, BuildProfile, NativeBuildError, NativeBuildOptions,
        NativeLlvmOptions, NativeRunner, NativeToolchainOptions, ProjectLinkConfig,
        ProjectLlvmConfig, ProjectRuntimeConfig, ProjectTargetConfig,
    },
};
use ysa_mir::{BasicBlock, BasicBlockId, MirFunction, MirModule, Rvalue, SourceInfo, Statement, Terminator};
use ysa_diagnostics::Span;
use ysa_sema::Type;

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
            args: vec!["-L".to_string(), temp_dir.to_string_lossy().into_owned()],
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
fn rejects_legacy_flat_target_toolchain_keys() {
    let temp_dir = unique_temp_dir("ysa-driver-config-legacy-test");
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
        other => panic!("expected config error for legacy target keys, got {other:?}"),
    }
}

#[test]
fn namespaced_target_config_merges_with_cli_and_build_defaults() {
    let project = ProjectTargetConfig {
        backend: Some("llvm".to_string()),
        link: ProjectLinkConfig {
            linker: Some(PathBuf::from("/project/linker")),
            sysroot: Some(PathBuf::from("/project/sysroot")),
            args: vec!["-fuse-ld=lld".to_string()],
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
fn rejects_removed_link_system_library_directive() {
    let temp_dir = unique_temp_dir("ysa-driver-link-directive-removed-test");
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
            assert!(rendered.contains("`@linkSystemLibrary` was removed"));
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
        &NativeBuildOptions::default(),
    )
    .unwrap();
    assert!(artifact.executable_path.is_file());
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
            assert!(rendered.contains("native builds do not support JavaScript module link requirements"));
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
            target: host_target().unwrap(),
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
            target: host_target().unwrap(),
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
            target: host_target().unwrap(),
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
            target: host_target().unwrap(),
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
                    pair : Pair = Pair.{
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
            target: host_target().unwrap(),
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
            target: host_target().unwrap(),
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
                    pair : Pair = Pair.{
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
            target: host_target().unwrap(),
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
            target: host_target().unwrap(),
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
            target: host_target().unwrap(),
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
            target: host_target().unwrap(),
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
            target: host_target().unwrap(),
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
            target: host_target().unwrap(),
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
                    sum : f32 = a + b
                    less : bool = sum < 4.0
                    equal : bool = sum == 3.5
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
            target: host_target().unwrap(),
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
                    return value * factor
                }

                bias :: proc(value: f32) f32 {
                    return value + 1.5
                }

                main :: proc() i32 {
                    scaled : f32 = scale(2.0, 3.0)
                    shifted : f32 = bias(scaled)

                    match shifted == 7.5 {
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
            target: host_target().unwrap(),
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
                            x: state.position.x + state.velocity.x * dt,
                            y: state.position.y + state.velocity.y * dt,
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

                    match next.position.x == 3.0 {
                        true => {
                            match next.position.y == 5.0 {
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
            target: host_target().unwrap(),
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
            target: host_target().unwrap(),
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
            target: host_target().unwrap(),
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
                            match overlap.x == 2.0 {
                                true => {
                                    match overlap.y == 1.0 {
                                        true => {
                                            match overlap.width == 2.0 {
                                                true => {
                                                    match overlap.height == 3.0 {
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
            target: host_target().unwrap(),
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
    if host_target().unwrap() != Target::LINUX_X86_64 {
        eprintln!("skipping pointer-length struct ABI test because it currently targets Linux x86_64 only");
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
                    ptr : ^u8,
                    len : usize,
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
            target: host_target().unwrap(),
            output_path: Some(temp_dir.join("demo")),
            toolchain: NativeToolchainOptions {
                link_args: vec![object_path.to_string_lossy().into_owned()],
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
    if host_target().unwrap() != Target::LINUX_X86_64 {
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
            target: host_target().unwrap(),
            output_path: Some(temp_dir.join("demo")),
            toolchain: NativeToolchainOptions {
                link_args: vec![object_path.to_string_lossy().into_owned()],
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
    if host_target().unwrap() != Target::LINUX_X86_64 {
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
            target: host_target().unwrap(),
            output_path: Some(temp_dir.join("demo")),
            toolchain: NativeToolchainOptions {
                link_args: vec![object_path.to_string_lossy().into_owned()],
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
    if host_target().unwrap() != Target::LINUX_X86_64 {
        eprintln!("skipping mixed float/plain struct ABI test because it currently targets Linux x86_64 only");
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
                    match result.scale == 1.0 {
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
            target: host_target().unwrap(),
            output_path: Some(temp_dir.join("demo")),
            toolchain: NativeToolchainOptions {
                link_args: vec![object_path.to_string_lossy().into_owned()],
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
            target: host_target().unwrap(),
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
fn aarch64_build_requires_explicit_sysroot() {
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

    let previous = std::env::var_os(AARCH64_SYSROOT_ENV);
    unsafe {
        std::env::remove_var(AARCH64_SYSROOT_ENV);
    }

    let result = build_native_executable(
        source_path.to_str().unwrap(),
        &NativeBuildOptions {
            target: Target::LINUX_AARCH64,
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    );

    if let Some(value) = previous {
        unsafe {
            std::env::set_var(AARCH64_SYSROOT_ENV, value);
        }
    }

    match result {
        Err(NativeBuildError::Unsupported(message)) => {
            assert!(message.contains(AARCH64_SYSROOT_ENV));
        }
        other => panic!("expected unsupported sysroot error, got {other:?}"),
    }
}
