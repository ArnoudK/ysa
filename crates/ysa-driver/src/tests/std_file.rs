use super::helpers::*;

#[test]
fn builds_and_runs_imported_std_file_rename_and_remove() {
    let temp_dir = unique_temp_dir("ysa-driver-std-file-rename-remove-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    let old_path = temp_dir.join("old.txt");
    let new_path = temp_dir.join("new.txt");
    let dir_path = temp_dir.join("empty-dir");
    fs::write(
        &source_path,
        format!(
            r#"
                std :: @import("std")

                main :: proc() u8 {{
                    io_value :: std.io.sync()
                    dir : mut std.file.Dir = std.file.cwd()
                    created : mut std.file.File = dir.create(io_value, "{}", std.file.create_write_truncate()) catch |err| {{
                        return 1
                    }}
                    created.close(io_value) catch |err| {{ return 2 }}
                    dir.rename(io_value, "{}", ^dir, "{}") catch |err| {{ return 3 }}
                    dir.remove_file(io_value, "{}") catch |err| {{ return 4 }}
                    dir.make_dir(io_value, "{}") catch |err| {{ return 5 }}
                    dir.remove_dir(io_value, "{}") catch |err| {{ return 6 }}
                    return 7
                }}
            "#,
            old_path.display(),
            old_path.display(),
            new_path.display(),
            new_path.display(),
            dir_path.display(),
            dir_path.display(),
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
    assert!(output.stderr.is_empty());
}
#[test]
fn builds_and_runs_imported_std_path_helpers() {
    let temp_dir = unique_temp_dir("ysa-driver-std-path-helpers-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")
                text :: std.bytes.of_string

                main :: proc() u8 {
                    pbase :: std.path.basename(text("/tmp/archive.tar"))
                    dir :: std.path.dirname(text("/tmp/archive.tar"))
                    ext_option :: std.path.extension(text("/tmp/archive.tar"))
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
                            match std.path.join_needs_separator(text("/tmp"), text("file")) {
                                true => {}
                                false => {
                                    return 5
                                }
                            }
                            match std.path.is_absolute(text("/tmp")) {
                                true => {}
                                false => { return 6 }
                            }
                            match std.path.is_root(text("/")) {
                                true => {}
                                false => { return 7 }
                            }
                            stem :: std.path.stem(text("archive.tar"))
                            match stem.len == 7 {
                                true => {}
                                false => { return 8 }
                            }
                            backing :: std.mem.CBytesAllocator.{}
                            joined : mut std.buffer.Buffer = std.buffer.init()
                            std.path.append_join(^joined, backing.allocator(), text("/tmp"), text("file.txt")) catch |_| { return 1 }
                            match joined.len == 13 {
                                true => {}
                                false => {
                                    joined.deinit(backing.allocator())
                                    return 9
                                }
                            }
                            joined.deinit(backing.allocator())
                            return @intCast(u8, pbase.len + dir.len + ext.len + 28)
                        }
                        None => {
                            return 1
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
    assert_eq!(output.status.code(), Some(46));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_deterministic_file_indexer_example() {
    let temp_dir = unique_temp_dir("ysa-driver-file-indexer-example-test").required();
    let entries = temp_dir.join("entries");
    fs::create_dir_all(&entries).required();
    fs::write(entries.join("zeta"), []).required();
    fs::write(entries.join("alpha"), []).required();
    fs::write(entries.join("middle"), []).required();
    let source_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/file_indexer/main.ysa");
    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("file-indexer")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .arg(&entries)
        .output()
        .required();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"alpha\nmiddle\nzeta\n");
    assert!(output.stderr.is_empty());
}

#[test]
fn linux_scratch_buffers_use_fixed_arrays_without_an_allocator() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../std/platform/linux");
    let directory = unique_temp_dir("ysa-linux-scratch-tests").required();
    fs::create_dir_all(&directory).required();
    for (file, name) in [
        (
            "pathname.ysa",
            "Linux pathnames require room for NUL and reject embedded NUL",
        ),
        (
            "dns.ysa",
            "DNS hostname strings retain length and label boundaries",
        ),
        (
            "dns.ysa",
            "DNS hosts matching compares complete hostname strings",
        ),
        (
            "dns.ysa",
            "DNS responses require the expected transaction and question",
        ),
    ] {
        let path = root.join(file);
        let source = fs::read_to_string(&path).required();
        for link_mode in [LinkMode::Libc, LinkMode::Kernel] {
            let options = NativeBuildOptions {
                target: native_e2e_target(),
                link_mode,
                output_path: Some(directory.join("scratch-test")),
                ..NativeBuildOptions::default()
            };
            let artifact = crate::build_native_test_executable(
                path.to_str().required(),
                &source,
                name,
                &options,
            )
            .required();
            let output = Command::new(&artifact.execution_plan.program)
                .args(&artifact.execution_plan.args)
                .output()
                .required();
            assert_eq!(output.status.code(), Some(0), "{name}: {output:?}");
        }
    }
    fs::remove_dir_all(directory).required();
}
