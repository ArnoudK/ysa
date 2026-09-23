use super::helpers::*;

#[test]
fn windows_configuration_selects_mingw_and_wine() {
    let directory = unique_temp_dir("ysa-windows-config").required();
    fs::create_dir_all(&directory).required();
    fs::write(
        directory.join("build.ysa"),
        r#"
        std :: @import("std")
        build :: comptime proc(config: std.build.Config) std.build.Graph {
            graph : mut std.build.Graph = std.build.graph("windows_test", config)
            graph.defaults.default_target = std.build.Target.x86_64_windows
            graph.defaults.profile = "release"
            graph.targets = [std.build.targetOptions(std.build.Target.x86_64_windows)]
            return graph
        }
    "#,
    )
    .required();
    let defaults = build_defaults_for_input(directory.to_str().required()).required();
    assert_eq!(defaults.target, Target::WINDOWS_X86_64);
    assert_eq!(defaults.profile, BuildProfile::Release);
    let project = resolve_project(&directory).required();
    let target = project.build.targets.get("x86_64-windows").required();
    let options = merge_toolchain_options(Some(target), &NativeToolchainOptions::default());
    let toolchain = resolve_toolchain(defaults.target, &options).required();
    assert_eq!(toolchain.linker, PathBuf::from("x86_64-w64-mingw32-gcc"));
    assert_eq!(
        toolchain.runner,
        NativeRunner::Command {
            program: "wine".to_string(),
            args: vec![]
        }
    );
    assert_eq!(
        default_output_path("main.ysa", defaults.target).required(),
        PathBuf::from("out/x86_64-windows/main.exe")
    );
    fs::remove_dir_all(directory).required();
}

#[test]
#[ignore = "requires x86_64-w64-mingw32-gcc and Wine"]
fn windows_executable_and_libraries_run_under_wine() {
    let directory = unique_temp_dir("ysa-windows-e2e").required();
    fs::create_dir_all(&directory).required();
    build_windows_libraries(&directory);
    let c_path = directory.join("abi.c");
    fs::write(
        &c_path,
        r"
        typedef struct { float value; } FloatBox;
        typedef struct { long long first, second, third; } Triple;
        FloatBox twice(FloatBox box) { return (FloatBox){box.value * 2}; }
        Triple triple(long long value) { return (Triple){value, value + 1, value + 2}; }
    ",
    )
    .required();
    let c_output = Command::new("x86_64-w64-mingw32-gcc")
        .arg("-c")
        .arg(&c_path)
        .arg("-o")
        .arg(directory.join("abi.o"))
        .output()
        .required();
    assert!(
        c_output.status.success(),
        "{}",
        String::from_utf8_lossy(&c_output.stderr)
    );
    let source_path = directory.join("main.ysa");
    fs::write(
        &source_path,
        r#"
        builtin :: @import("builtin")
        windows_target :: comptime proc() type {
            match builtin.target.os {
                .windows => { return struct {} }
                _ => { @compileError("expected a Windows target") }
            }
        }
        TargetCheck :: windows_target()
        @link(@libraryFile("math.dll.a"))
        @link(@objectFile("abi.o"))
        FloatBox :: struct { value: f32 }
        Triple :: struct { first: i64, second: i64, third: i64 }
        twice :: @extern(.c, "twice", proc(value: FloatBox) FloatBox)
        triple :: @extern(.c, "triple", proc(value: i64) Triple)
        add :: @extern(.c, "ysa_add", proc(left: i64, right: i64) i64)
        write :: @extern(.c, "_write", proc(fd: i32, bytes: ^u8, count: u32) i32)
        main :: proc(args: []string) i32 {
            message :: "Windows works\n"
            _ = write(1, @ptrCast(^u8, message.ptr), 14)
            doubled :: twice(FloatBox.{value: 2.0})
            values :: triple(10)
            match doubled.value ==. 4.0 {
                false => { return 2 }
                true => {}
            }
            match args.len {
                2 => { return @intCast(i32, add(values.first, values.second) + 21) }
                _ => { return 1 }
            }
        }
    "#,
    )
    .required();
    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: Target::WINDOWS_X86_64,
            output_path: Some(directory.join("main")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    assert_eq!(artifact.executable_path, directory.join("main.exe"));
    assert_eq!(&fs::read(&artifact.executable_path).required()[..2], b"MZ");
    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .args(["first", "second"])
        .env("WINEDEBUG", "-all")
        .env("WINEPREFIX", directory.join("wine"))
        .output()
        .required();
    assert_eq!(
        output.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace('\r', ""),
        "Windows works\n"
    );
    fs::remove_dir_all(directory).required();
}

#[test]
fn windows_rejects_elf_interpreter_configuration() {
    let directory = unique_temp_dir("ysa-windows-invalid-config").required();
    fs::create_dir_all(&directory).required();
    let path = directory.join("build.ysa");
    fs::write(&path, r#"
        std :: @import("std")
        build :: comptime proc(config: std.build.Config) std.build.Graph {
            graph : mut std.build.Graph = std.build.graph("app", config)
            options : mut std.build.TargetOptions = std.build.targetOptions(std.build.Target.x86_64_windows)
            options.dynamic_linker = "/lib/ld.so"
            graph.targets = [options]
            return graph
        }
    "#).required();
    match resolve_project(&directory) {
        Err(NativeBuildError::Diagnostics(diagnostics)) => {
            assert!(diagnostics.iter().any(|diagnostic| {
                diagnostic.message.contains("ELF dynamic linker")
                    && diagnostic.span.is_some()
                    && diagnostic.source_path.as_deref() == path.to_str()
            }));
        }
        other => panic!("expected a located configuration error, got {other:?}"),
    }
    fs::remove_dir_all(directory).required();
}

fn build_windows_libraries(directory: &std::path::Path) {
    let library_path = directory.join("math.ysa");
    fs::write(
        &library_path,
        r#"
        add :: proc(left: i64, right: i64) i64 { return left + right }
        @export(.c, "ysa_add", add)
    "#,
    )
    .required();
    for (kind, name) in [
        (NativeLibraryKind::Object, "math.o"),
        (NativeLibraryKind::Static, "libmath.a"),
        (NativeLibraryKind::Shared, "math.dll"),
    ] {
        build_native_library(
            library_path.to_str().required(),
            kind,
            &NativeBuildOptions {
                target: Target::WINDOWS_X86_64,
                output_path: Some(directory.join(name)),
                ..NativeBuildOptions::default()
            },
        )
        .required();
        assert!(directory.join(name).is_file());
    }
    assert!(directory.join("math.dll.a").is_file());
}

#[test]
#[ignore = "requires MinGW, Wine, and the x86_64-pc-windows-gnu Rust target"]
fn windows_standard_library_and_allocators_run_under_wine() {
    let directory = unique_temp_dir("ysa-windows-runtime").required();
    fs::create_dir_all(&directory).required();
    fs::write(
        directory.join("collector.ysa"),
        include_str!("../../../../tests/native/collector.ysa"),
    )
    .required();
    fs::write(
        directory.join("poll_shared.ysa"),
        include_str!("../../../../e2e/cases/stdlib/event_typed_poll_shared.ysa"),
    )
    .required();
    let programs = [
        (
            "allocators",
            include_str!("../../../../tests/native/allocators.ysa"),
        ),
        ("services", include_str!("windows/services.ysa")),
        ("files", include_str!("../../../../tests/native/files.ysa")),
        (
            "file_errors",
            include_str!("../../../../e2e/cases/stdlib/file_errors_hosted.ysa"),
        ),
        (
            "directories",
            include_str!("../../../../tests/native/directories.ysa"),
        ),
        (
            "network",
            include_str!("../../../../tests/native/network.ysa"),
        ),
        (
            "poll",
            "main :: proc() i32 { return @import(\"./poll_shared.ysa\").run() }",
        ),
        (
            "threads",
            include_str!("../../../../tests/native/threads.ysa"),
        ),
        (
            "futures",
            include_str!("../../../../tests/native/futures.ysa"),
        ),
    ];
    for (name, source) in programs {
        let source_path = directory.join(format!("{name}.ysa"));
        fs::write(&source_path, source).required();
        let profiles = if name == "allocators" {
            &[BuildProfile::Dev, BuildProfile::Release][..]
        } else {
            &[BuildProfile::Dev][..]
        };
        for &profile in profiles {
            let artifact = build_native_executable(
                source_path.to_str().required(),
                &NativeBuildOptions {
                    target: Target::WINDOWS_X86_64,
                    profile,
                    output_path: Some(directory.join(format!("{name}.exe"))),
                    ..NativeBuildOptions::default()
                },
            )
            .required();
            let output = Command::new(&artifact.execution_plan.program)
                .args(&artifact.execution_plan.args)
                .current_dir(&directory)
                .env("WINEPREFIX", directory.join("wine"))
                .env("WINEDEBUG", "-all")
                .env("WINEDLLOVERRIDES", "winedbg.exe=d")
                .output()
                .required();
            assert_eq!(
                output.status.code(),
                Some(0),
                "{name} ({profile:?}): {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
    fs::remove_dir_all(directory).required();
}
