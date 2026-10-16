use super::helpers::*;

#[test]
fn builds_and_runs_a_native_host_executable() {
    let temp_dir = unique_temp_dir("ysa-driver-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                main :: proc() i32 {
                    return 41 + 1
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
    assert_eq!(output.status.code(), Some(42));
    assert!(output.stdout.is_empty());
}

#[test]
fn builds_and_runs_an_explicit_environment_callable() {
    let temp_dir = unique_temp_dir("ysa-driver-explicit-closure-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
            Environment :: struct { offset: i32 }

            add_offset :: proc(environment: ^mut Environment, value: i32) i32 {
                return environment^.offset + value
            }

            invoke :: proc(environment: ^mut Environment) i32 {
                callback : proc(value: i32) i32 = @closure(add_offset, environment)
                return callback(2)
            }
            main :: proc() i32 {
                environment_storage : mut Environment = Environment.{ offset: 40 }
                return invoke(^environment_storage)
            }
        ",
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("closure")),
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
#[cfg(unix)]
#[test]
fn native_index_bounds_trap_before_reads_writes_and_addresses() {
    let target = native_e2e_target();
    match target {
        Target::LinuxX86_64 | Target::LinuxAarch64 => {}
        _ => return,
    }
    let directory = unique_temp_dir("ysa-index-bounds").required();
    fs::create_dir_all(&directory).required();
    let path = directory.join("main.ysa");
    let array = "items : mut [3]i32 = [1, 2, 3]";
    let slice = "storage : mut [3]i32 = @splat([3]i32, 0) items :: @sliceFromPtr(@ptrCast([*]mut i32, ^storage[0]), 3)";
    for (declaration, index_type, index_value, access) in [
        (array, "usize", "@sizeOf([3]u8)", "return items[index]"),
        (slice, "isize", "-1", "return items[index]"),
        (array, "i8", "-1", "items[index] = 7 return 0"),
        (
            slice,
            "usize",
            "@sizeOf([3]u8)",
            "item :: ^items[index] return item^",
        ),
    ] {
        fs::write(&path, format!(
            "access :: proc(index: {index_type}) i32 {{ {declaration} {access} }}\nmain :: proc() i32 {{ return access({index_value}) }}"
        )).required();
        for profile in [BuildProfile::Dev, BuildProfile::Release] {
            let artifact = build_native_executable(
                path.to_str().required(),
                &NativeBuildOptions {
                    target,
                    profile,
                    output_path: Some(directory.join("bounds")),
                    ..NativeBuildOptions::default()
                },
            )
            .required();
            let output = Command::new(&artifact.execution_plan.program)
                .current_dir(&directory)
                .args(&artifact.execution_plan.args)
                .output()
                .required();
            assert_eq!(
                output.status.code(),
                Some(134),
                "{index_type}: {access}: {output:?}"
            );
            let report = String::from_utf8_lossy(&output.stderr);
            assert!(
                report.contains(&format!("{}:1:", path.display())),
                "{report}"
            );
            assert!(report.contains("index out of bounds"), "{report}");
        }
    }
    fs::remove_dir_all(directory).required();
}
#[test]
fn builds_and_runs_a_native_host_executable_with_ptr_cast_slice_to_unknown_array() {
    let temp_dir = unique_temp_dir("ysa-driver-ptr-cast-slice-unknown-array").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                write_first :: proc(items: [*]mut i32) void {
                    items[0] = 9
                }

                main :: proc() i32 {
                    items_storage : mut [2]i32 = @splat([2]i32, 0)
                    items :: @sliceFromPtr(@ptrCast([*]mut i32, ^items_storage[0]), 2)
                    write_first(@ptrCast([*]mut i32, items))
                    return items[0]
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
    assert_eq!(output.status.code(), Some(9));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_explicit_integer_conversions() {
    let temp_dir = unique_temp_dir("ysa-driver-explicit-integer-conversions").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                main :: proc() u8 {
                    value : u64 = 258
                    low : u8 = @truncate(u8, value)
                    widened : u64 = @intCast(u64, low)
                    return @intCast(u8, widened)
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
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_mem_set() {
    let temp_dir = unique_temp_dir("ysa-driver-mem-set-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                main :: proc() i32 {
                    values_storage : mut [3]i32 = @splat([3]i32, 0)
                    values :: @sliceFromPtr(@ptrCast([*]mut i32, ^values_storage[0]), 3)
                    @memSet(values, 4)
                    return values[0] + values[1] + values[2]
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
    assert_eq!(output.status.code(), Some(12));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_specialized_generic_proc() {
    let temp_dir = unique_temp_dir("ysa-driver-specialized-generic-proc-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                first :: proc(T: type, items: []T) T {
                    return items[0]
                }

                passthrough :: proc(T: type, items: []T) []T {
                    return items
                }

                main :: proc() i32 {
                    values_storage : mut [2]i32 = @splat([2]i32, 0)
                    values :: @sliceFromPtr(@ptrCast([*]mut i32, ^values_storage[0]), 2)
                    values[0] = 7
                    values[1] = 3
                    same :: passthrough(i32, values)
                    return first(i32, same)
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
    assert_eq!(output.status.code(), Some(7));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_defer() {
    let temp_dir = unique_temp_dir("ysa-driver-defer-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                cleanup :: proc(values: []mut i32) void {
                    defer {
                        values[0] = 11
                    }
                    defer {
                        values[0] = 10
                    }
                }

                main :: proc() i32 {
                    values_storage : mut [1]i32 = @splat([1]i32, 0)
                    values :: @sliceFromPtr(@ptrCast([*]mut i32, ^values_storage[0]), 1)
                    values[0] = 1
                    cleanup(values)
                    return values[0]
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
    assert_eq!(output.status.code(), Some(11));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_break_and_continue() {
    let temp_dir = unique_temp_dir("ysa-driver-break-continue-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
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
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_reassignable_nonmut_binding() {
    let temp_dir = unique_temp_dir("ysa-driver-reassignable-binding-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                main :: proc() i32 {
                    value : i32 = 1
                    value = 9
                    return value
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
    assert_eq!(output.status.code(), Some(9));
    assert!(output.stdout.is_empty());
}
#[test]
fn builds_and_runs_a_native_host_executable_with_imported_proc_body() {
    let temp_dir = unique_temp_dir("ysa-driver-imported-proc-body-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    let helper_path = temp_dir.join("helper.ysa");
    fs::write(
        &helper_path,
        r"
                pub add_one :: proc(value: i32) i32 {
                    return value + 1
                }
            ",
    )
    .required();
    fs::write(
        &source_path,
        r#"
                helper :: @import("./helper.ysa")

                main :: proc() i32 {
                    return helper.add_one(41)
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
    assert_eq!(output.status.code(), Some(42));
    assert!(output.stdout.is_empty());
}
#[test]
fn reports_diagnostic_for_field_assignment_through_reassignable_nonmut_binding() {
    let temp_dir = unique_temp_dir("ysa-driver-reassignable-nonmut-field-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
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
            ",
    )
    .required();

    let output = crate::compile::compile_path(source_path.to_str().required()).required();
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
    let temp_dir = unique_temp_dir("ysa-driver-args-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r"
                main :: proc(args: []string) u64 {
                    return args.len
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
        .args(["alpha", "beta", "gamma"])
        .output()
        .required();
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stdout.is_empty());
}
