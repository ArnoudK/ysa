use super::helpers::*;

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
fn project_target_key_rejects_non_native_targets_without_panicking() {
    let target = Target::JAVASCRIPT;
    match target_config_key(target) {
        Err(NativeBuildError::Unsupported(message)) => {
            assert!(message.contains("does not have a native project configuration"));
        }
        other => panic!("expected unsupported target error, got {other:?}"),
    }
}
#[test]
fn default_native_output_path_uses_workspace_out_dir() {
    assert_eq!(
        default_output_path("examples/demo.ysa", Target::LINUX_X86_64).required(),
        PathBuf::from("out").join("x86_64-linux").join("demo")
    );
}

#[test]
fn default_native_output_paths_reject_inputs_without_file_stems() {
    assert!(default_output_path("/", Target::LINUX_X86_64).is_err());
    assert!(
        crate::native_link::default_library_output_path(
            "/",
            NativeLibraryKind::Static,
            Target::LINUX_X86_64
        )
        .is_err()
    );
}
#[test]
fn links_gc_runtime_for_gc_enabled_procs_without_allocations() {
    let module = MirModule {
        source_path: Some("demo.ysa".to_string()),
        line_starts: vec![0],
        structs: ysa_mir::MirStructTable::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("demo.ysa::main"),
            source: None,
            export: None,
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
        global_asm: Vec::new(),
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
        structs: ysa_mir::MirStructTable::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("demo.ysa::main"),
            source: None,
            export: None,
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
        global_asm: Vec::new(),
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
        structs: ysa_mir::MirStructTable::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("demo.ysa::main"),
            source: None,
            export: None,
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
        global_asm: Vec::new(),
    };

    assert!(module_uses_alloc_runtime(&module));
}
#[test]
fn loads_nearest_project_runtime_config() {
    let temp_dir = unique_temp_dir("ysa-driver-config-test").required();
    let project_dir = temp_dir.join("project");
    fs::create_dir_all(&project_dir).required();
    fs::write(
        project_dir.join("build.ysa"),
        r#"
            std :: @import("std")

            build :: comptime proc(config: std.build.Config) std.build.Graph {
                return std.build.Graph.{
                    name: "config_test",
                    source: "",
                    tests: "",
                    executables: [],
                    library: None,
                    dependencies: [],
                    defaults: std.build.Defaults.{backend: "", profile: "", default_target: config.target},
                    targets: [std.build.TargetOptions.{target: std.build.Target.aarch64_linux, dynamic_linker: "/lib/ld-linux-aarch64.so.1", runner: ["qemu-aarch64"], llvm: std.build.llvmOptions()}],
                    checks: std.build.checks(),
                }
            }
        "#,
    )
    .required();

    let project = resolve_project(&project_dir).required();
    let target = project.build.targets.get("aarch64-linux").required();

    assert_eq!(
        target.runtime.runner.as_ref().required(),
        &vec!["qemu-aarch64".to_string()]
    );
    assert_eq!(
        target.link.dynamic_linker.as_deref(),
        Some(std::path::Path::new("/lib/ld-linux-aarch64.so.1"))
    );
}
#[test]
fn runtime_options_override_project_runtime_config() {
    let project = ProjectTargetConfig {
        runtime: ProjectRuntimeConfig {
            runner: Some(vec!["project-runner".to_string()]),
        },
        ..Default::default()
    };
    let merged = merge_toolchain_options(
        Some(&project),
        &NativeToolchainOptions {
            runner: Some(vec!["cli-runner".to_string(), "--flag".to_string()]),
        },
    );

    assert_eq!(
        merged.runner,
        Some(vec!["cli-runner".to_string(), "--flag".to_string()])
    );
}
#[test]
fn namespaced_target_runtime_config_merges_with_runtime_override() {
    let project = ProjectTargetConfig {
        backend: Some("llvm".to_string()),
        runtime: ProjectRuntimeConfig {
            runner: Some(vec!["project-runner".to_string()]),
        },
        ..Default::default()
    };
    let merged = merge_toolchain_options(
        Some(&project),
        &NativeToolchainOptions {
            runner: Some(vec!["cli-runner".to_string(), "--flag".to_string()]),
        },
    );

    assert_eq!(
        merged.runner,
        Some(vec!["cli-runner".to_string(), "--flag".to_string()])
    );
}
#[test]
fn namespaced_target_link_config_merges_with_cli_override() {
    let project = ProjectTargetConfig {
        link: ProjectLinkConfig {
            dynamic_linker: Some("/project/loader".into()),
        },
        ..Default::default()
    };
    let merged = merge_link_options(
        Some(&project),
        &NativeLinkOptions {
            dynamic_linker: Some("/cli/loader".into()),
            ..Default::default()
        },
    );

    assert_eq!(
        merged.dynamic_linker.as_deref(),
        Some(std::path::Path::new("/cli/loader"))
    );
}
#[test]
fn compiles_imported_std_vec_gc_init_only() {
    let temp_dir = unique_temp_dir("ysa-driver-std-vec-gc-init-only").required();
    fs::create_dir_all(&temp_dir).required();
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
    .required();

    let output = crate::compile::compile_path_for_target(
        source_path.to_str().required(),
        native_e2e_target(),
    )
    .required();
    assert!(output.diagnostics.is_empty(), "{:#?}", output.diagnostics);
    assert!(output.metrics.allocations.allocation_count > 0);
    assert!(output.metrics.allocations.allocated_bytes > 0);
}
#[test]
fn compiles_imported_std_vec_gc_type_only() {
    let temp_dir = unique_temp_dir("ysa-driver-std-vec-gc-type-only").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc(list: std.vec.Vec(i32)) i32 {
                    return 0
                }
            "#,
    )
    .required();

    let output = crate::compile::compile_path_for_target(
        source_path.to_str().required(),
        native_e2e_target(),
    )
    .required();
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
    .required();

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
    let temp_dir = unique_temp_dir("ysa-driver-build-defaults-test").required();
    let project_dir = temp_dir.join("project");
    let src_dir = project_dir.join("src");
    fs::create_dir_all(&src_dir).required();
    let source_path = src_dir.join("main.ysa");
    fs::write(&source_path, "main :: proc() i32 { return 1 }").required();
    fs::write(
        project_dir.join("build.ysa"),
        r#"
                std :: @import("std")

                build :: comptime proc(config: std.build.Config) std.build.Graph {
                    return std.build.Graph.{
                        name: "build_defaults_test",
                        source: "",
                        tests: "",
                        executables: [],
                        library: None,
                        dependencies: [],
                        defaults: std.build.Defaults.{default_target: std.build.Target.aarch64_linux, backend: "llvm", profile: "release"},
                        targets: [],
                        checks: std.build.checks(),
                    }
                }
            "#,
    )
    .required();

    let defaults = build_defaults_for_input(source_path.to_str().required()).required();
    assert_eq!(defaults.target, Target::LINUX_AARCH64);
    assert_eq!(defaults.backend, BackendKind::Llvm);
    assert_eq!(defaults.profile, BuildProfile::Release);
}
#[test]
fn resolves_project_targets_and_path_dependencies() {
    let temp_dir = unique_temp_dir("ysa-driver-project-manifest-test").required();
    let project_dir = temp_dir.join("app");
    let dependency_dir = temp_dir.join("math");
    fs::create_dir_all(project_dir.join("sources/tools")).required();
    fs::create_dir_all(dependency_dir.join("src")).required();
    fs::write(
        project_dir.join("build.ysa"),
        r#"
            std :: @import("std")

            build :: comptime proc(config: std.build.Config) std.build.Graph {
                return std.build.Graph.{
                    name: "app",
                    source: "sources",
                    tests: "",
                    executables: [
                        std.build.executable("app", "main.ysa"),
                        std.build.executable("inspect", "tools/inspect.ysa"),
                    ],
                    library: Some(std.build.library("lib.ysa", "libysa_answer.so.1")),
                    dependencies: [std.build.pathDependency("math", "../math")],
                    defaults: std.build.Defaults.{backend: "", profile: "", default_target: config.target},
                    checks: std.build.checks(),
                    targets: [],
                }
            }
        "#,
    )
    .required();
    fs::write(
        dependency_dir.join("build.ysa"),
        r#"
            std :: @import("std")

            build :: comptime proc(config: std.build.Config) std.build.Graph {
                return std.build.Graph.{
                    name: "math",
                    source: "",
                    tests: "",
                    executables: [],
                    library: Some(std.build.library("lib.ysa", "")),
                    dependencies: [],
                    defaults: std.build.Defaults.{backend: "", profile: "", default_target: config.target},
                    checks: std.build.checks(),
                    targets: [],
                }
            }
        "#,
    )
    .required();

    let project = resolve_project(&project_dir).required();
    assert_eq!(project.package_name, "app");
    assert_eq!(project.source_root, project_dir.join("sources"));
    assert_eq!(
        project.executables[0].path,
        project_dir.join("sources/main.ysa")
    );
    assert_eq!(
        project.executables[1].path,
        project_dir.join("sources/tools/inspect.ysa")
    );
    assert_eq!(
        project.library.as_ref().required().path,
        project_dir.join("sources/lib.ysa")
    );
    assert_eq!(
        project.library.as_ref().required().soname.as_deref(),
        Some("libysa_answer.so.1")
    );
    let dependency = project.dependencies.get("math").required();
    assert_eq!(dependency.package_name, "math");
    assert_eq!(dependency.script_path, dependency_dir.join("build.ysa"));
    assert_eq!(dependency.library_path, dependency_dir.join("src/lib.ysa"));

    let lock_path = write_project_lockfile(&project).required();
    let lock = fs::read_to_string(lock_path).required();
    assert_eq!(
        lock,
        r#"# Generated by YSA. Do not edit.
version = 1

[[package]]
alias = "math"
name = "math"
path = "../math"
library = "src/lib.ysa"
"#
    );
}
#[test]
fn compiles_explicit_named_package_imports() {
    let temp_dir = unique_temp_dir("ysa-driver-package-import-test").required();
    let app_dir = temp_dir.join("app");
    let math_dir = temp_dir.join("math");
    let util_dir = temp_dir.join("util");
    fs::create_dir_all(app_dir.join("src")).required();
    fs::create_dir_all(math_dir.join("src")).required();
    fs::create_dir_all(util_dir.join("src")).required();
    fs::write(
        app_dir.join("build.ysa"),
        r#"
            std :: @import("std")

            build :: comptime proc(config: std.build.Config) std.build.Graph {
                return std.build.Graph.{
                    name: "app",
                    source: "",
                    tests: "",
                    executables: [],
                    library: None,
                    dependencies: [std.build.pathDependency("math", "../math")],
                    defaults: std.build.Defaults.{backend: "", profile: "", default_target: config.target},
                    checks: std.build.checks(),
                    targets: [],
                }
            }
        "#,
    )
    .required();
    fs::write(
        app_dir.join("src/main.ysa"),
        r#"
            math :: @import("math")

            main :: proc() i32 {
                return math.answer
            }
        "#,
    )
    .required();
    fs::write(
        math_dir.join("build.ysa"),
        r#"
            std :: @import("std")

            build :: comptime proc(config: std.build.Config) std.build.Graph {
                return std.build.Graph.{
                    name: "math",
                    source: "",
                    tests: "",
                    executables: [],
                    library: Some(std.build.library("lib.ysa", "")),
                    dependencies: [std.build.pathDependency("util", "../util")],
                    defaults: std.build.Defaults.{backend: "", profile: "", default_target: config.target},
                    checks: std.build.checks(),
                    targets: [],
                }
            }
        "#,
    )
    .required();
    fs::write(
        math_dir.join("src/lib.ysa"),
        "util :: @import(\"util\")\npub answer :: util.answer",
    )
    .required();
    fs::write(
        util_dir.join("build.ysa"),
        r#"
            std :: @import("std")

            build :: comptime proc(config: std.build.Config) std.build.Graph {
                return std.build.Graph.{
                    name: "util",
                    source: "",
                    tests: "",
                    executables: [],
                    library: Some(std.build.library("lib.ysa", "")),
                    dependencies: [],
                    defaults: std.build.Defaults.{backend: "", profile: "", default_target: config.target},
                    checks: std.build.checks(),
                    targets: [],
                }
            }
        "#,
    )
    .required();
    fs::write(util_dir.join("src/lib.ysa"), "pub answer :: 42").required();

    let output =
        compile_path(app_dir.join("src/main.ysa").to_string_lossy().into_owned()).required();
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    assert!(
        output
            .source_ids
            .iter()
            .map(|source_id| output.db.source(*source_id))
            .any(|source| source.path == "package:math/lib.ysa")
    );
    assert!(
        output
            .source_ids
            .iter()
            .map(|source_id| output.db.source(*source_id))
            .any(|source| source.path == "package:util/lib.ysa")
    );
}
#[test]
fn project_defaults_to_package_named_main_target() {
    let temp_dir = unique_temp_dir("ysa-driver-project-default-target-test").required();
    fs::create_dir_all(temp_dir.join("src")).required();
    fs::write(
        temp_dir.join("build.ysa"),
        r#"
            std :: @import("std")

            build :: comptime proc(config: std.build.Config) std.build.Graph {
                return std.build.Graph.{
                    name: "demo",
                    source: "",
                    tests: "",
                    library: None,
                    dependencies: [],
                    defaults: std.build.Defaults.{backend: "", profile: "", default_target: config.target},
                    checks: std.build.checks(),
                    executables: [std.build.executable("demo", "main.ysa")],
                    targets: [],
                }
            }
        "#,
    )
    .required();

    let project = resolve_project(&temp_dir).required();
    assert_eq!(project.source_root, temp_dir.join("src"));
    assert_eq!(
        project.executables,
        vec![crate::ProjectExecutable {
            name: "demo".to_string(),
            path: temp_dir.join("src/main.ysa"),
        }]
    );
}
#[test]
fn project_rejects_duplicate_executable_names() {
    let temp_dir = unique_temp_dir("ysa-driver-project-duplicate-target-test").required();
    fs::create_dir_all(&temp_dir).required();
    fs::write(
        temp_dir.join("build.ysa"),
        r#"
            std :: @import("std")

            build :: comptime proc(config: std.build.Config) std.build.Graph {
                return std.build.Graph.{
                    name: "demo",
                    source: "",
                    tests: "",
                    executables: [
                        std.build.executable("demo", "main.ysa"),
                        std.build.executable("demo", "other.ysa"),
                    ],
                    library: None,
                    dependencies: [],
                    defaults: std.build.Defaults.{backend: "", profile: "", default_target: config.target},
                    checks: std.build.checks(),
                    targets: [],
                }
            }
        "#,
    )
    .required();

    match resolve_project(&temp_dir) {
        Err(NativeBuildError::Diagnostics(diagnostics)) => {
            assert!(diagnostics.iter().any(|diagnostic| {
                diagnostic
                    .message
                    .contains("duplicate executable target `demo`")
                    && diagnostic.span.is_some()
                    && diagnostic.source_path.as_deref() == temp_dir.join("build.ysa").to_str()
            }));
        }
        other => panic!("expected duplicate executable error, got {other:?}"),
    }
}
#[test]
fn project_rejects_unpinned_git_dependencies() {
    let temp_dir = unique_temp_dir("ysa-driver-project-unpinned-git-test").required();
    fs::create_dir_all(&temp_dir).required();
    fs::write(
        temp_dir.join("build.ysa"),
        r#"
            std :: @import("std")

            build :: comptime proc(config: std.build.Config) std.build.Graph {
                return std.build.Graph.{
                    name: "demo",
                    source: "",
                    tests: "",
                    executables: [],
                    library: None,
                    dependencies: [std.build.gitDependency(
                        "math",
                        "https://example.invalid/math.git",
                        "main",
                    )],
                    defaults: std.build.Defaults.{backend: "", profile: "", default_target: config.target},
                    checks: std.build.checks(),
                    targets: [],
                }
            }
        "#,
    )
    .required();

    match resolve_project(&temp_dir) {
        Err(NativeBuildError::Config(message)) => {
            assert!(message.contains("rev must be a full 40- or 64-digit commit id"));
        }
        other => panic!("expected unpinned Git dependency error, got {other:?}"),
    }
}
#[test]
fn project_native_build_reuses_content_addressed_objects() {
    let temp_dir = unique_temp_dir("ysa-driver-project-object-cache-test").required();
    let source_dir = temp_dir.join("src");
    fs::create_dir_all(&source_dir).required();
    fs::write(
        temp_dir.join("build.ysa"),
        r#"
            std :: @import("std")

            build :: comptime proc(config: std.build.Config) std.build.Graph {
                return std.build.Graph.{
                    name: "cache_test",
                    source: "",
                    tests: "",
                    executables: [],
                    library: None,
                    dependencies: [],
                    defaults: std.build.Defaults.{backend: "", profile: "", default_target: config.target},
                    checks: std.build.checks(),
                    targets: [],
                }
            }
        "#,
    )
    .required();
    let source_path = source_dir.join("main.ysa");
    fs::write(&source_path, "main :: proc() i32 { return 0 }").required();
    let options = NativeBuildOptions {
        output_path: Some(temp_dir.join("out/cache_test")),
        ..NativeBuildOptions::default()
    };

    let first = build_native_executable(source_path.to_str().required(), &options).required();
    assert_eq!(first.metrics.object_cache_hits, 0);
    let second = build_native_executable(source_path.to_str().required(), &options).required();
    assert_eq!(
        second.metrics.object_cache_hits,
        second.metrics.object_count
    );
    let kernel = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            link_mode: LinkMode::Kernel,
            ..options.clone()
        },
    )
    .required();
    assert_eq!(kernel.metrics.object_cache_hits, 0);
    assert!(temp_dir.join(".ysa/cache/objects").is_dir());
}

#[test]
fn parallel_project_builds_publish_the_same_cache_entries_safely() {
    let temp_dir = unique_temp_dir("ysa-driver-parallel-object-cache-test").required();
    let source_dir = temp_dir.join("src");
    fs::create_dir_all(&source_dir).required();
    fs::write(
        temp_dir.join("build.ysa"),
        r#"
            std :: @import("std")

            build :: comptime proc(config: std.build.Config) std.build.Graph {
                return std.build.Graph.{
                    name: "parallel_cache_test",
                    source: "",
                    tests: "",
                    executables: [],
                    library: None,
                    dependencies: [],
                    defaults: std.build.Defaults.{backend: "", profile: "", default_target: config.target},
                    checks: std.build.checks(),
                    targets: [],
                }
            }
        "#,
    )
    .required();
    let source_path = source_dir.join("main.ysa");
    fs::write(&source_path, "main :: proc() i32 { return 0 }").required();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let first_source = source_path.clone();
    let first_barrier = Arc::clone(&barrier);
    let first_output = temp_dir.join("out/first");
    let first = std::thread::spawn(move || {
        first_barrier.wait();
        build_native_executable(
            first_source.to_str().required(),
            &NativeBuildOptions {
                output_path: Some(first_output),
                ..NativeBuildOptions::default()
            },
        )
    });
    let second_source = source_path.clone();
    let second_output = temp_dir.join("out/second");
    let second = std::thread::spawn(move || {
        barrier.wait();
        build_native_executable(
            second_source.to_str().required(),
            &NativeBuildOptions {
                output_path: Some(second_output),
                ..NativeBuildOptions::default()
            },
        )
    });
    match first.join() {
        Ok(result) => {
            result.required();
        }
        Err(payload) => std::panic::resume_unwind(payload),
    }
    match second.join() {
        Ok(result) => {
            result.required();
        }
        Err(payload) => std::panic::resume_unwind(payload),
    }

    let cached = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            output_path: Some(temp_dir.join("out/cached")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    assert_eq!(
        cached.metrics.object_cache_hits,
        cached.metrics.object_count
    );
}

#[test]
fn native_build_keeps_imported_objects_with_duplicate_file_names_distinct() {
    let temp_dir = unique_temp_dir("ysa-driver-duplicate-object-stem-test").required();
    fs::create_dir_all(temp_dir.join("left")).required();
    fs::create_dir_all(temp_dir.join("right")).required();
    fs::write(
        temp_dir.join("left/helper.ysa"),
        "pub value :: proc() i32 { return 19 }",
    )
    .required();
    fs::write(
        temp_dir.join("right/helper.ysa"),
        "pub value :: proc() i32 { return 23 }",
    )
    .required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
            left :: @import("./left/helper.ysa")
            right :: @import("./right/helper.ysa")
            main :: proc() i32 { return left.value() + right.value() }
        "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            output_path: Some(temp_dir.join("duplicate_object_stems")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(42), "{:?}", output.stderr);
}

#[test]
fn builds_object_static_and_shared_library_outputs_without_main() {
    let temp_dir = unique_temp_dir("ysa-driver-library-output-test").required();
    fs::create_dir_all(temp_dir.join("src")).required();
    fs::write(
        temp_dir.join("build.ysa"),
        r#"
            std :: @import("std")

            build :: comptime proc(config: std.build.Config) std.build.Graph {
                return std.build.Graph.{
                    name: "library_output",
                    source: "",
                    tests: "",
                    executables: [],
                    library: Some(std.build.library("lib.ysa", "libysa_answer.so.1")),
                    dependencies: [],
                    defaults: std.build.Defaults.{backend: "", profile: "", default_target: config.target},
                    checks: std.build.checks(),
                    targets: [],
                }
            }
        "#,
    )
    .required();
    let source_path = temp_dir.join("src/lib.ysa");
    fs::write(&source_path, "answer :: proc() i32 { return 42 }").required();

    for (kind, name) in [
        (NativeLibraryKind::Object, "library.o"),
        (NativeLibraryKind::Static, "liblibrary.a"),
        (NativeLibraryKind::Shared, "liblibrary.so"),
    ] {
        let output_path = temp_dir.join(name);
        let artifact = build_native_library(
            source_path.to_str().required(),
            kind,
            &NativeBuildOptions {
                output_path: Some(output_path.clone()),
                ..NativeBuildOptions::default()
            },
        )
        .required();
        assert_eq!(artifact.output_path, output_path);
        assert!(artifact.output_path.is_file());
        if matches!(kind, NativeLibraryKind::Shared) {
            let dynamic = Command::new("readelf")
                .args(["-dW", output_path.to_str().required()])
                .output()
                .required();
            assert!(dynamic.status.success(), "{:?}", dynamic.stderr);
            let dynamic = String::from_utf8_lossy(&dynamic.stdout);
            assert!(dynamic.contains("Library soname: [libysa_answer.so.1]"));
        }
    }
}

#[test]
fn builds_and_runs_dynamic_kernel_executable_with_requested_interpreter() {
    let target = native_e2e_target();
    let dynamic_linker = match target {
        Target::LINUX_X86_64 => "/lib64/ld-linux-x86-64.so.2",
        Target::LINUX_AARCH64 => "/lib/ld-linux-aarch64.so.1",
        _ => panic!("dynamic kernel executable test requires a native Linux target"),
    };
    let temp_dir = unique_temp_dir("ysa-driver-dynamic-kernel-link-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(&source_path, "main :: proc() bool { return true }").required();
    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target,
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("dynamic-kernel")),
            link: NativeLinkOptions {
                dynamic_linker: Some(dynamic_linker.into()),
                ..Default::default()
            },
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let headers = Command::new("readelf")
        .args(["-hlW", artifact.executable_path.to_str().required()])
        .output()
        .required();
    assert!(headers.status.success(), "{:?}", headers.stderr);
    let headers = String::from_utf8_lossy(&headers.stdout);
    assert!(headers.contains("Type:                              DYN"));
    assert!(headers.contains(&format!("Requesting program interpreter: {dynamic_linker}")));

    let dynamic = Command::new("readelf")
        .args(["-dW", artifact.executable_path.to_str().required()])
        .output()
        .required();
    assert!(dynamic.status.success(), "{:?}", dynamic.stderr);
    assert!(!String::from_utf8_lossy(&dynamic.stdout).contains("(NEEDED)"));

    let undefined = Command::new("nm")
        .args(["-u", artifact.executable_path.to_str().required()])
        .output()
        .required();
    assert!(undefined.status.success(), "{:?}", undefined.stderr);
    assert!(undefined.stdout.is_empty(), "{:?}", undefined.stdout);

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(0), "{:?}", output.stderr);
}

#[test]
fn kernel_direct_static_executable_has_no_elf_interpreter() {
    let temp_dir = unique_temp_dir("ysa-driver-static-kernel-link-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(&source_path, "main :: proc() i32 { return 0 }").required();
    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("static-kernel")),
            ..Default::default()
        },
    )
    .required();

    let headers = Command::new("readelf")
        .args(["-hlW", artifact.executable_path.to_str().required()])
        .output()
        .required();
    assert!(headers.status.success(), "{:?}", headers.stderr);
    let headers = String::from_utf8_lossy(&headers.stdout);
    assert!(headers.contains("Type:                              EXEC"));
    assert!(!headers.contains("Requesting program interpreter"));
}

#[test]
fn native_link_options_reject_incompatible_artifact_kinds() {
    let temp_dir = unique_temp_dir("ysa-driver-invalid-native-link-options-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(&source_path, "main :: proc() i32 { return 0 }").required();

    let executable_soname = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            link: NativeLinkOptions {
                soname: Some("libinvalid.so".to_string()),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    assert!(matches!(
        executable_soname,
        Err(NativeBuildError::Config(message)) if message.contains("shared-library output")
    ));

    let hosted_dynamic_linker = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            link: NativeLinkOptions {
                dynamic_linker: Some("/target/loader.so".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    assert!(matches!(
        hosted_dynamic_linker,
        Err(NativeBuildError::Config(message)) if message.contains("--nolibc")
    ));

    let static_soname = build_native_library(
        source_path.to_str().required(),
        NativeLibraryKind::Static,
        &NativeBuildOptions {
            link: NativeLinkOptions {
                soname: Some("libinvalid.so".to_string()),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    assert!(matches!(
        static_soname,
        Err(NativeBuildError::Config(message)) if message.contains("shared-library output")
    ));
}

#[test]
fn exported_c_symbol_links_and_runs_from_a_c_caller() {
    let temp_dir = unique_temp_dir("ysa-driver-c-export-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("lib.ysa");
    fs::write(
        &source_path,
        r#"
            @export(.c, "ysa_add", add)
            add :: proc(left: i32, right: i32) i32 { return left + right }
        "#,
    )
    .required();
    let object_path = temp_dir.join("lib.o");
    build_native_library(
        source_path.to_str().required(),
        NativeLibraryKind::Object,
        &NativeBuildOptions {
            output_path: Some(object_path.clone()),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let caller_path = temp_dir.join("caller.c");
    fs::write(
        &caller_path,
        "extern int ysa_add(int, int); int main(void) { return ysa_add(20, 22) == 42 ? 0 : 1; }",
    )
    .required();
    let executable_path = temp_dir.join("caller");
    let link_status = clang_command()
        .args([
            caller_path.to_str().required(),
            object_path.to_str().required(),
            "-o",
            executable_path.to_str().required(),
        ])
        .status()
        .required();
    assert!(link_status.success(), "C caller failed to link");
    let status = Command::new(executable_path).status().required();
    assert!(
        status.success(),
        "exported procedure returned an unexpected value"
    );
}

#[test]
fn exported_c_symbols_reject_unsupported_definition_abis_with_source_paths() {
    for (suffix, source, expected) in [
        (
            "aggregate",
            r#"
                Pair :: struct { left: i32, right: i32 }
                @export(.c, "take_pair", take_pair)
                take_pair :: proc(value: Pair) i32 { return value.left }
            "#,
            "by-value type",
        ),
        (
            "gc",
            r#"
                @export(.c, "managed", managed)
                managed :: proc() i32 { @withGC() return 1 }
            "#,
            "garbage collector",
        ),
    ] {
        let temp_dir = unique_temp_dir(&format!("ysa-driver-c-export-{suffix}-test")).required();
        fs::create_dir_all(&temp_dir).required();
        let source_path = temp_dir.join("lib.ysa");
        fs::write(&source_path, source).required();
        let result = build_native_library(
            source_path.to_str().required(),
            NativeLibraryKind::Object,
            &NativeBuildOptions {
                output_path: Some(temp_dir.join("lib.o")),
                ..NativeBuildOptions::default()
            },
        );
        let Err(NativeBuildError::Diagnostics(diagnostics)) = result else {
            panic!("expected an export ABI diagnostic for {suffix}");
        };
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.message.contains(expected)
                    && diagnostic.span.is_some()
                    && diagnostic.source_path.as_deref() == source_path.to_str()
            }),
            "{diagnostics:?}"
        );
    }
}

#[test]
fn dynamic_protocol_object_dispatches_through_an_immutable_native_table() {
    let temp_dir = unique_temp_dir("ysa-driver-dynamic-protocol-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
            Adder :: protocol {
                add :: proc(self: ^mut Self, amount: i32) i32
            }
            AnyAdder :: @protocol(Adder)
            Counter :: struct {
                value : mut i32,
                add :: proc(self: ^mut Counter, amount: i32) i32 {
                    self^.value = self^.value + amount
                    return self^.value
                }
            }
            main :: proc() i32 {
                alloc :: @createAlloc(.c_alloc)
                counter :: alloc.create(Counter)
                counter^.value = 40
                adder : AnyAdder = @protocol(Adder, counter)
                result :: adder.add(2)
                alloc.free(counter)
                return result
            }
        ",
    )
    .required();
    let executable = temp_dir.join("dynamic_protocol");
    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(executable.clone()),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    assert_eq!(
        Command::new(&artifact.execution_plan.program)
            .args(&artifact.execution_plan.args)
            .status()
            .required()
            .code(),
        Some(42)
    );
}
#[test]
fn missing_source_declared_link_file_is_a_located_diagnostic() {
    let temp_dir = unique_temp_dir("ysa-driver-missing-link-file-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
            @link(@objectFile("./missing.o"))
            main :: proc() i32 { return 0 }
        "#,
    )
    .required();

    match build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            output_path: Some(temp_dir.join("main")),
            ..NativeBuildOptions::default()
        },
    ) {
        Err(NativeBuildError::Diagnostics(diagnostics)) => {
            assert!(diagnostics.iter().any(|diagnostic| matches!(
                &diagnostic.kind,
                ysa_diagnostics::DiagnosticKind::NativeLinkFileInvalid { path, .. }
                    if path == "./missing.o"
                        && diagnostic.span.is_some()
                        && diagnostic.source_path.as_deref()
                            == source_path.to_str()
            )));
        }
        other => panic!("expected located missing link file diagnostic, got {other:?}"),
    }
}
#[test]
fn rejects_target_and_profile_aliases() {
    assert_eq!(parse_target_name("x86_64-unknown-linux-gnu"), None);
    assert_eq!(parse_target_name("aarch64-unknown-linux-gnu"), None);
    assert_eq!(parse_profile_name("debug"), None);
}
#[test]
fn rejects_unknown_llvm_target_config_values() {
    let temp_dir = unique_temp_dir("ysa-driver-llvm-config-error-test").required();
    let project_dir = temp_dir.join("project");
    let src_dir = project_dir.join("src");
    fs::create_dir_all(&src_dir).required();
    let source_path = src_dir.join("main.ysa");
    fs::write(&source_path, "main :: proc() i32 { return 1 }").required();
    fs::write(
        project_dir.join("build.ysa"),
        r#"
                std :: @import("std")

                build :: comptime proc(config: std.build.Config) std.build.Graph {
                    return std.build.Graph.{
                        name: "llvm_config_test",
                        source: "",
                        tests: "",
                        executables: [],
                        library: None,
                        dependencies: [],
                        defaults: std.build.Defaults.{backend: "", profile: "", default_target: config.target},
                        targets: [std.build.TargetOptions.{target: std.build.Target.aarch64_linux, llvm: std.build.LlvmOptions.{relocation_model: "weird", cpu: "", features: [], code_model: ""}, dynamic_linker: "", runner: []}],
                        checks: std.build.checks(),
                    }
                }
            "#,
    )
    .required();

    match build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: Target::LINUX_AARCH64,
            ..NativeBuildOptions::default()
        },
    ) {
        Err(NativeBuildError::Diagnostics(diagnostics)) => {
            assert!(diagnostics.iter().any(|diagnostic| {
                diagnostic
                    .message
                    .contains("unknown llvm.relocation_model `weird`")
                    && diagnostic.span.is_some()
                    && diagnostic.source_path.as_deref() == project_dir.join("build.ysa").to_str()
            }));
        }
        other => panic!("expected config error for invalid llvm target config, got {other:?}"),
    }
}
#[test]
fn rejects_single_argument_link_system_library_directive() {
    let temp_dir = unique_temp_dir("ysa-driver-link-directive-arity-test").required();
    let source_path = temp_dir.join("main.ysa");
    fs::create_dir_all(&temp_dir).required();
    fs::write(
        &source_path,
        r#"
            @link("m")

            main :: proc() i32 {
                return 0
            }
        "#,
    )
    .required();

    match build_native_executable(
        source_path.to_str().required(),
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
    let temp_dir = unique_temp_dir("ysa-driver-link-directive-invalid-test").required();
    let source_path = temp_dir.join("main.ysa");
    fs::create_dir_all(&temp_dir).required();
    fs::write(
        &source_path,
        r#"
            @linkSystemLibrary(.linux, "m")

            main :: proc() i32 {
                return 0
            }
        "#,
    )
    .required();

    match build_native_executable(
        source_path.to_str().required(),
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
    let temp_dir = unique_temp_dir("ysa-driver-link-directive-condition-test").required();
    let source_path = temp_dir.join("main.ysa");
    fs::create_dir_all(&temp_dir).required();
    fs::write(
        &source_path,
        r#"
            builtin :: @import("builtin")

            link_for_target :: comptime proc() LinkSet {
                match builtin.target.os {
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
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    assert!(artifact.executable_path.is_file());
}
#[test]
fn rejects_non_native_module_link_requirement_for_native_builds() {
    let temp_dir = unique_temp_dir("ysa-driver-link-directive-module-test").required();
    let source_path = temp_dir.join("main.ysa");
    fs::create_dir_all(&temp_dir).required();
    fs::write(
        &source_path,
        r#"
            builtin :: @import("builtin")

            link_for_target :: comptime proc() Link {
                match builtin.target.kind {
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
    .required();

    match build_native_executable(
        source_path.to_str().required(),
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
    let temp_dir = unique_temp_dir("ysa-driver-llvm-ir-failure-test").required();
    fs::create_dir_all(&temp_dir).required();
    let executable_path = temp_dir.join("demo");

    let error = persist_backend_failure(
        BackendFailure {
            error: BackendError::Llvm("verify failed".to_string()),
            source_path: None,
            span: None,
            llvm_ir: Some("define i32 @main() { ret i32 0 }\n".to_string()),
        },
        &executable_path,
    );

    match error {
        NativeBuildError::Backend {
            error: BackendError::Llvm(message),
            source_path: None,
            span: None,
            llvm_ir_path: Some(path),
            llvm_ir_write_error: None,
        } => {
            assert_eq!(message, "verify failed");
            assert_eq!(path, executable_path.with_extension("ll"));
            assert_eq!(
                fs::read_to_string(path).required(),
                "define i32 @main() { ret i32 0 }\n"
            );
        }
        other => panic!("expected backend failure with llvm ir path, got {other:?}"),
    }
}
#[test]
fn reports_failure_to_persist_backend_failure_ir() {
    let executable_path = unique_temp_dir("ysa-driver-missing-llvm-ir-dir")
        .required()
        .join("missing")
        .join("demo");

    let error = persist_backend_failure(
        BackendFailure {
            error: BackendError::Llvm("verify failed".to_string()),
            source_path: None,
            span: None,
            llvm_ir: Some("invalid llvm ir".to_string()),
        },
        &executable_path,
    );

    match error {
        NativeBuildError::Backend {
            error: BackendError::Llvm(message),
            source_path: None,
            span: None,
            llvm_ir_path: None,
            llvm_ir_write_error: Some(error),
        } => {
            assert_eq!(message, "verify failed");
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("expected explicit LLVM IR persistence failure, got {other:?}"),
    }
}
#[test]
fn gc_collect_keeps_a_root_live_only_in_its_caller() {
    let temp_dir = unique_temp_dir("ysa-driver-gc-caller-root").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                builtin :: @import("builtin")

                force_collect :: proc(gc: builtin.Gc) void {
                    _ = gc.collect()
                }

                middle :: proc(gc: builtin.Gc) void {
                    force_collect(gc)
                }

                main :: proc() i32 {
                    gc :: @createGC()
                    value :: gc.allocator().alloc(i32, 1) catch |_| { return 1 }
                    value[0] = 42
                    middle(gc)
                    return value[0]
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("gc-caller-root")),
            profile: BuildProfile::Release,
            ..NativeBuildOptions::default()
        },
    )
    .required();
    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(
        output.status.code(),
        Some(42),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
#[test]
fn gc_stress_application_preserves_live_payload_and_collects_churn() {
    let source_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../e2e/cases/gc/concurrent_stress.ysa");
    let temp_dir = unique_temp_dir("ysa-driver-gc-stress").required();
    fs::create_dir_all(&temp_dir).required();
    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("gc-stress")),
            profile: BuildProfile::Release,
            ..NativeBuildOptions::default()
        },
    )
    .required();
    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(
        output.status.code(),
        Some(9),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
#[test]
fn try_error_path_runs_defer_before_propagating() {
    let temp_dir = unique_temp_dir("ysa-driver-try-defer-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                Failure :: error {
                    failed,
                }

                fail :: proc() Failure!void {
                    return Failure.failed
                }

                run :: proc(values: []mut i32) Failure!void {
                    defer {
                        values[0] = 7
                    }
                    try fail()
                    return
                }

                main :: proc() i32 {
                    alloc :: @createAlloc(.c_alloc)
                    values :: alloc.alloc(i32, 1)
                    values[0] = 0
                    run(values) catch |err| {
                        return values[0]
                    }
                    return 1
                }
            ",
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(7), "{:?}", output.stderr);
    assert!(output.stdout.is_empty());
}
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end scenario keeps its source fixture and all observable assertions together"
)]
fn builds_and_runs_imported_std_io_helper_cancellation() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-helper-cancel-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                check_read_exact :: proc(io_value: std.io.Io, reader: ^mut std.io.buffers.BufferReader, out: []mut u8) u8 {
                    std.io.transfers.read_exact(std.io.buffers.BufferReader, io_value, reader, out) catch |err| {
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

                check_write_all :: proc(io_value: std.io.Io, writer: ^mut std.io.buffers.BufferWriter, data: []u8) u8 {
                    std.io.transfers.write_all(std.io.buffers.BufferWriter, io_value, writer, data) catch |err| {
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

                check_read_all_alloc :: proc(io_value: std.io.Io, reader: ^mut std.io.buffers.BufferReader, alloc: std.mem.Allocator) u8 {
                    _ = std.io.transfers.read_all_alloc(std.io.buffers.BufferReader, io_value, reader, alloc, std.io.Limit.limited{3}) catch |err| {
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

                check_copy :: proc(io_value: std.io.Io, reader: ^mut std.io.buffers.BufferReader, writer: ^mut std.io.buffers.BufferWriter, scratch: []mut u8) u8 {
                    _ = std.io.transfers.copy(std.io.buffers.BufferReader, std.io.buffers.BufferWriter, io_value, reader, writer, scratch) catch |err| {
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

                check_discard :: proc(io_value: std.io.Io, reader: ^mut std.io.buffers.BufferReader, scratch: []mut u8) u8 {
                    _ = std.io.transfers.discard(std.io.buffers.BufferReader, io_value, reader, scratch) catch |err| {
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

                check_flush :: proc(io_value: std.io.Io, writer: ^mut std.io.buffers.BufferWriter) u8 {
                    std.io.transfers.flush(std.io.buffers.BufferWriter, io_value, writer) catch |err| {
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
                    backing :: std.mem.CBytesAllocator.{}
                    io_value : std.io.Io = std.io.Io.{
                        mode: std.io.Mode.sync{},
                        canceled: true,
                        alloc: backing.allocator(),
                        cancel_state: None,
                    }
                    reader : mut std.io.buffers.BufferReader = std.io.buffer_reader(data)
                    writer : mut std.io.buffers.BufferWriter = std.io.buffer_writer(out)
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
                    read_all_result :: check_read_all_alloc(io_value, ^reader, backing.allocator())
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
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end scenario keeps its source fixture and all observable assertions together"
)]
fn builds_and_runs_imported_std_file_stat_flags_and_errors() {
    let temp_dir = unique_temp_dir("ysa-driver-std-file-stat-flags-test").required();
    fs::create_dir_all(&temp_dir).required();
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
                        alloc: io_value.alloc,
                        cancel_state: None,
                    }}
                    dir : mut std.file.Dir = std.file.cwd()
                    created : mut std.file.File = dir.create(io_value, "{}", std.file.create_read_write_truncate()) catch |err| {{
                        return 1
                    }}
                    std.io.transfers.write_all(std.file.File, io_value, ^created, data) catch |err| {{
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
                    _ = dir.stat_path(canceled_io, "{}") catch |err| {{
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
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(11));
    assert!(output.stdout.is_empty());
}
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end scenario keeps its source fixture and all observable assertions together"
)]
fn builds_and_runs_imported_std_file_directory_iteration() {
    let temp_dir = unique_temp_dir("ysa-driver-std-file-dir-iteration-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    let dir_path = temp_dir.join("entries");
    fs::create_dir_all(&dir_path).required();
    fs::write(dir_path.join("target.txt"), "hello").required();
    fs::write(dir_path.join("other.txt"), "ignored").required();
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

                rejects_small_scratch :: proc(iter: ^mut std.file.DirIterator, io_value: std.io.Io, scratch: []mut u8) bool {{
                    _ = iter^.next(io_value, scratch) catch |err| {{
                        match err {{
                            .invalid_argument => {{ return true }}
                            _ => {{ return false }}
                        }}
                    }}
                    return false
                }}

                main :: proc() u8 {{
                    alloc :: @createAlloc(.c_alloc)
                    buffer :: alloc.alloc(u8, 512)
                    scratch :: alloc.alloc(u8, 64)
                    tiny_scratch :: alloc.alloc(u8, 1)
                    io_value :: std.io.sync()
                    cwd : mut std.file.Dir = std.file.cwd()
                    dir : mut std.file.Dir = cwd.open_dir(io_value, "{}") catch |err| {{
                        return 1
                    }}
                    iter : mut std.file.DirIterator = dir.iterate(buffer)
                    match rejects_small_scratch(^iter, io_value, tiny_scratch) {{
                        true => {{}}
                        false => {{ return 6 }}
                    }}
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
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_kernel_direct_executable() {
    let temp_dir = unique_temp_dir("ysa-driver-kernel-direct-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    data : string = "kernel direct\n"
                    written : std.io.Error!u64 = std.platform.linux.file.write(1, data)
                    match written {
                        .ok |count| => {
                            match count == 14 {
                                true => { return 7 }
                                false => { return 1 }
                            }
                        }
                        .err |_| => { return 1 }
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("kernel_demo")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(output.stdout, b"kernel direct\n");
}
#[test]
fn builds_and_runs_kernel_direct_allocation() {
    let temp_dir = unique_temp_dir("ysa-driver-kernel-alloc-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")
                format :: std.format

                main :: proc() u8 {
                    mmap_alloc :: std.platform.linux.memory.MmapBytesAllocator.{}
                    mapped : mut []mut u8 = mmap_alloc.alloc(0, 1) catch |_| { return 1 }
                    mapped = mmap_alloc.realloc(mapped, 3, 1) catch |_| { return 1 }
                    @assert(mapped[0] == 0)
                    mapped[1] = 17
                    mapped = mmap_alloc.realloc(mapped, 5, 1) catch |_| { return 1 }
                    @assert(mapped[1] == 17)
                    @assert(mapped[4] == 0)
                    mmap_alloc.free(mapped, 1)
                    alloc :: @createAlloc(.c_alloc)
                    scratch := alloc.alloc(u8, 8192)
                    scratch[0] = 91
                    scratch = alloc.realloc(scratch, 1)
                    match scratch[0] == 91 {
                        true => {}
                        false => { return 4 }
                    }
                    out : mut std.buffer.Buffer = std.buffer.init()
                    values : mut std.vec.Vec(u64) = std.vec.Vec(u64).init()
                    index : u64 = 0
                    while index < 100 {
                        values.append(mmap_alloc.allocator(), index) catch |_| { return 1 }
                        index = index + 1
                    }
                    total : u64 = 0
                    inner : u64 = 0
                    while inner < values.len {
                        match values.get(inner) {
                            Some(item) => { total = total + item }
                            None => { return 3 }
                        }
                        inner = inner + 1
                    }
                    format.append_u64(^out, mmap_alloc.allocator(), total) catch |_| { return 1 }
                    out.append_byte(mmap_alloc.allocator(), 10) catch |_| { return 1 }
                    io_value :: std.io.sync()
                    target : mut std.file.File = std.file.process().stdout
                    written : u64 = target.write(io_value, out.bytes()) catch {
                        return 1
                    }
                    values.deinit(mmap_alloc.allocator())
                    out.deinit(mmap_alloc.allocator())
                    match written == 5 {
                        true => { return 7 }
                        false => { return 2 }
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("kernel_alloc")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(output.stdout, b"4950\n");
}
#[test]
fn builds_and_runs_kernel_direct_threaded_io() {
    let temp_dir = unique_temp_dir("ysa-driver-kernel-thread-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                produce :: proc(io: std.io.Io) std.io.Error!u8 {
                    return 7
                }

                main :: proc() u8 {
                    current :: std.thread.self()
                    match std.thread.equal(current, std.thread.self()) {
                        true => {}
                        false => { return 3 }
                    }
                    match std.platform.thread.join(current) == 22 {
                        true => {}
                        false => { return 4 }
                    }
                    alloc :: @createAlloc(.c_alloc)
                    backing :: std.platform.linux.memory.MmapBytesAllocator.{}
                    io_value :: std.io.threaded(backing.allocator())
                    future : mut std.io.Future(u8) = std.io.concurrent_value(io_value, u8, produce) catch |err| {
                        return 1
                    }
                    return std.io.await_value(io_value, u8, ^future) catch |err| {
                        return 2
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("kernel_thread")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(7), "{:?}", output.stderr);
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}

#[test]
fn builds_and_runs_kernel_direct_exact_gc() {
    let temp_dir = unique_temp_dir("ysa-driver-kernel-gc-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
            collect_inner :: proc() u64 {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                first := alloc.alloc(i32, 1) catch |_| { return 0 }
                second :: alloc.alloc(i32, 1) catch |_| { return 0 }
                first = second
                return gc.collect()
            }

            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                keep :: alloc.alloc(i32, 1) catch |_| { return 1 }
                keep[0] = 39
                values := alloc.alloc(i32, 2) catch |_| { return 1 }
                values[0] = 3
                values = alloc.realloc(i32, values, 4) catch |_| { return 1 }
                collected : u64 = collect_inner()
                match collected {
                    3 => { return keep[0] + values[0] }
                    _ => { return 91 }
                }
            }
        ",
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("kernel_gc")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(42));
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}
#[test]
fn builds_and_runs_kernel_direct_tcp_echo() {
    let temp_dir = unique_temp_dir("ysa-driver-kernel-net-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                net :: std.net

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.sync()
                    listener : mut net.TcpListener = net.listen_tcp(io_value, net.loopback_ipv4, 0, 4) catch {
                        return 1
                    }
                    port : u16 = listener.local_port(io_value) catch {
                        return 2
                    }
                    stream_client : mut net.TcpStream = net.connect_tcp(io_value, net.loopback_ipv4, port) catch {
                        return 3
                    }
                    accepted : mut net.TcpStream = listener.accept(io_value) catch {
                        return 4
                    }
                    backing :: std.platform.linux.memory.MmapBytesAllocator.{}
                    payload : mut std.buffer.Buffer = std.buffer.init()
                    payload.append_byte(backing.allocator(), 104) catch |_| { return 1 }
                    payload.append_byte(backing.allocator(), 105) catch |_| { return 1 }
                    sent : u64 = stream_client.write(io_value, payload.bytes()) catch {
                        return 5
                    }
                    match sent == 2 {
                        true => {}
                        false => { return 6 }
                    }
                    scratch : []mut u8 = alloc.alloc(u8, 64)
                    received : u64 = accepted.read(io_value, scratch) catch {
                        return 7
                    }
                    match received == 2 {
                        true => {}
                        false => { return 8 }
                    }
                    match scratch[0] == 104 {
                        true => {}
                        false => { return 9 }
                    }
                    stream_client.close(io_value) catch { return 10 }
                    accepted.close(io_value) catch { return 11 }
                    listener.close(io_value) catch { return 12 }
                    return 20
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("kernel_net")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(20));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_kernel_direct_process_spawn() {
    let temp_dir = unique_temp_dir("ysa-driver-kernel-process-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    alloc :: std.platform.linux.memory.default_allocator()
                    io_value :: std.io.sync()
                    exited : std.process.Exit = std.process.run_shell(io_value, alloc, "exit 42") catch {
                        return 1
                    }
                    code : ?u32 = exited.code()
                    match code {
                        Some(value) => {
                            match value == 42 {
                                true => { return 7 }
                                false => { return @intCast(u8, value) }
                            }
                        }
                        None => { return 3 }
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("kernel_spawn")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(7));
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the kernel environment case covers mutation and host-only child inheritance"
)]
fn kernel_direct_environment_lookup_and_spawn_inherit_envp() {
    let temp_dir = unique_temp_dir("ysa-driver-kernel-environment-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc(arguments: []string) u8 {
                    alloc :: std.platform.linux.memory.default_allocator()
                    io_value :: std.io.sync()
                    loaded :: std.env.get(io_value, alloc, "YSA_KERNEL_ENV_TEST") catch {
                        return 1
                    }
                    match loaded {
                        .found |bytes| => {
                            match bytes.len == 7 {
                                true => {}
                                false => { alloc.free_bytes(bytes, 1) return 2 }
                            }
                            alloc.free_bytes(bytes, 1)
                        }
                        .missing => { return 3 }
                    }
                    std.env.set(io_value, "YSA_KERNEL_ENV_TEST", "ignored", false) catch {
                        return 4
                    }
                    unchanged :: std.env.get(io_value, alloc, "YSA_KERNEL_ENV_TEST") catch {
                        return 5
                    }
                    match unchanged {
                        .found |bytes| => {
                            match bytes.len == 7 {
                                true => {}
                                false => { alloc.free_bytes(bytes, 1) return 6 }
                            }
                            alloc.free_bytes(bytes, 1)
                        }
                        .missing => { return 8 }
                    }
                    std.env.set(io_value, "YSA_KERNEL_ENV_TEST", "changed", true) catch {
                        return 9
                    }
                    match arguments.len > 0 {
                        true => {
                            exited : std.process.Exit = std.process.run_shell(io_value, alloc, "test \"$YSA_KERNEL_ENV_TEST\" = changed") catch {
                                return 10
                            }
                            match exited.code() {
                                Some(code) => {
                                    match code == 0 {
                                        true => {}
                                        false => { return 11 }
                                    }
                                }
                                None => { return 12 }
                            }
                        }
                        false => {}
                    }
                    std.env.unset(io_value, "YSA_KERNEL_ENV_TEST") catch {
                        return 13
                    }
                    removed :: std.env.get(io_value, alloc, "YSA_KERNEL_ENV_TEST") catch {
                        return 14
                    }
                    match removed {
                        .found |bytes| => {
                            alloc.free_bytes(bytes, 1)
                            return 15
                        }
                        .missing => {}
                    }
                    match arguments.len > 0 {
                        true => {
                            absent : std.process.Exit = std.process.run_shell(io_value, alloc, "test -z \"${YSA_KERNEL_ENV_TEST+x}\"") catch {
                                return 16
                            }
                            match absent.code() {
                                Some(code) => {
                                    match code == 0 {
                                        true => {}
                                        false => { return 17 }
                                    }
                                }
                                None => { return 18 }
                            }
                        }
                        false => {}
                    }
                    return 7
                }
            "#,
    )
    .required();

    let target = native_e2e_target();
    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target,
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("kernel_environment")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let mut command = Command::new(&artifact.execution_plan.program);
    command.args(&artifact.execution_plan.args);
    if target == Target::LINUX_X86_64 {
        command.arg("check-child-inheritance");
    }
    let output = command
        .env("YSA_KERNEL_ENV_TEST", "present")
        .output()
        .required();
    assert_eq!(output.status.code(), Some(7));
}

#[test]
fn builds_and_runs_kernel_direct_dns_hosts_lookup() {
    let temp_dir = unique_temp_dir("ysa-driver-kernel-dns-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    io_value :: std.io.sync()
                    address : u32 = std.dns.resolve_ipv4(io_value, "localhost") catch {
                        return 1
                    }
                    match address == 2130706433 {
                        true => { return 7 }
                        false => { return 2 }
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("kernel_dns")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(7));
}
#[test]
fn builds_and_runs_kernel_direct_main_with_arguments() {
    let temp_dir = unique_temp_dir("ysa-driver-kernel-args-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")
                format :: std.format

                main :: proc(arguments: []string) u8 {
                    alloc :: @createAlloc(.c_alloc)
                    backing :: std.platform.linux.memory.MmapBytesAllocator.{}
                    out : mut std.buffer.Buffer = std.buffer.init()
                    format.append_u64(^out, backing.allocator(), @intCast(u64, arguments.len)) catch |_| { return 1 }
                    out.append_byte(backing.allocator(), 58) catch |_| { return 1 }
                    index : u64 = 0
                    while index < arguments.len {
                        format.append_u64(^out, backing.allocator(), @intCast(u64, arguments[index].len)) catch |_| { return 1 }
                        out.append_byte(backing.allocator(), 32) catch |_| { return 1 }
                        index = index + 1
                    }
                    out.append_byte(backing.allocator(), 10) catch |_| { return 1 }
                    target : mut std.file.File = std.file.process().stdout
                    io_value :: std.io.sync()
                    written : u64 = target.write(io_value, out.bytes()) catch {
                        return 2
                    }
                    match written > 0 {
                        true => { return 7 }
                        false => { return 3 }
                    }
                }
            "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("kernel_args")),
            ..NativeBuildOptions::default()
        },
    )
    .required();

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .args(["alpha", "beta", "gamma"])
        .output()
        .required();
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(output.stdout, b"3:5 4 5 \n");
}

#[test]
fn default_project_lockfile_stays_in_project_directory() {
    let directory = unique_temp_dir("ysa_default_project")
        .required()
        .join("app");
    fs::create_dir_all(&directory).required();
    let project = resolve_project(&directory).required();
    assert_eq!(project.script_path, directory.join("build.ysa"));
    assert_eq!(project.source_root, directory.join("src"));
    assert_eq!(
        write_project_lockfile(&project).required(),
        directory.join("ysa.lock")
    );
    fs::remove_dir_all(directory).required();
}

#[test]
fn build_script_parse_errors_are_not_ignored() {
    let directory = unique_temp_dir("ysa-build-parse-error").required();
    fs::create_dir_all(&directory).required();
    let script_path = directory.join("build.ysa");
    fs::write(&script_path, "std :: @import(\"std\")\n build :: comptime proc(config: std.build.Config) std.build.Graph { return std.build.graph(\"app\", config) }\ninvalid ::").required();
    match resolve_project(&directory) {
        Err(NativeBuildError::Diagnostics(diagnostics)) => {
            assert!(diagnostics.iter().any(|diagnostic| {
                diagnostic.span.is_some()
                    && diagnostic.source_path.as_deref() == script_path.to_str()
            }));
        }
        other => panic!("expected a located parse diagnostic, got {other:?}"),
    }
    fs::remove_dir_all(directory).required();
}

#[test]
fn concurrent_object_cache_publication_keeps_complete_objects() {
    let directory = unique_temp_dir("ysa-cache-publication").required();
    fs::create_dir_all(&directory).required();
    let cache_path = directory.join("module.o");
    std::thread::scope(|scope| {
        for byte in 0..10u8 {
            let cache_path = &cache_path;
            scope.spawn(move || {
                crate::object_cache::publish_cached_object(cache_path, &vec![byte; 4096])
                    .required();
            });
        }
    });
    let object = fs::read(&cache_path).required();
    assert_eq!(object.len(), 4096);
    assert!(object.iter().all(|byte| *byte == object[0]));
    assert_eq!(fs::read_dir(&directory).required().count(), 1);
    fs::remove_dir_all(directory).required();
}

#[test]
fn build_script_config_describes_graph_evaluation() {
    let directory = unique_temp_dir("ysa-build-context").required();
    fs::create_dir_all(&directory).required();
    fs::write(
        directory.join("build.ysa"),
        r#"
        std :: @import("std")
        build :: comptime proc(config: std.build.Config) std.build.Graph {
            return std.build.graph("app", config)
        }
    "#,
    )
    .required();
    let defaults = build_defaults_for_input(directory.to_str().required()).required();
    assert_eq!(defaults.target, host_target().required());
    assert_eq!(defaults.profile, BuildProfile::Dev);
    fs::remove_dir_all(directory).required();
}
