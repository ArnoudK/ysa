use super::helpers::*;

#[test]
fn builds_and_runs_imported_std_file_round_trip() {
    let temp_dir = unique_temp_dir("ysa-driver-std-file-round-trip-test").required();
    fs::create_dir_all(&temp_dir).required();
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
                    std.io.transfers.write_all(std.file.File, io_value, ^created, out) catch |err| {{
                        return 2
                    }}
                    std.io.transfers.flush(std.file.File, io_value, ^created) catch |err| {{
                        return 2
                    }}
                    created.close(io_value) catch |err| {{
                        return 2
                    }}
                    opened : mut std.file.File = dir.open(io_value, "{}", std.file.open_read_only()) catch |err| {{
                        return 3
                    }}
                    std.io.transfers.read_exact(std.file.File, io_value, ^opened, input) catch |err| {{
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
    assert_eq!(output.status.code(), Some(60));
    assert!(output.stdout.is_empty());
}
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
fn builds_and_runs_imported_std_file_process_streams() {
    let temp_dir = unique_temp_dir("ysa-driver-std-file-process-streams-test").required();
    fs::create_dir_all(&temp_dir).required();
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
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stdout.is_empty());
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
                            match std.path.is_absolute("/tmp") {
                                true => {}
                                false => { return 6 }
                            }
                            match std.path.is_root("/") {
                                true => {}
                                false => { return 7 }
                            }
                            stem :: std.path.stem("archive.tar")
                            match stem.len == 7 {
                                true => {}
                                false => { return 8 }
                            }
                            backing :: std.mem.CBytesAllocator.{}
                            joined : mut std.buffer.Buffer = std.buffer.init()
                            std.path.append_join(^joined, backing.allocator(), "/tmp", "file.txt") catch |_| { return 1 }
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
