use super::helpers::*;

#[test]
fn builds_and_runs_imported_std_io_sync_future_and_group_tasks() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-sync-future-group-tasks-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                noop :: proc(io: std.io.Io) std.io.Error!void {
                    return
                }

                main :: proc() u8 {
                    io_value :: std.io.sync()
                    future : mut std.io.TaskFuture = io_value.async(noop) catch |err| {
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
fn builds_and_runs_imported_std_io_typed_future_value_storage() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-typed-future-value-storage-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                main :: proc() u8 {
                    future : std.io.Future(u8) = std.io.Future(u8).{
                        done: true,
                        canceled: false,
                        failed: false,
                    failure_code: None,
                        value: Some(7),
                        state: None,
                    }
                    match future.done {
                        true => {}
                        false => {
                            return 1
                        }
                    }
                    match future.value {
                        Some(value) => {
                            return value
                        }
                        None => {
                            return 2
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
fn builds_and_runs_imported_std_io_sync_typed_future_task() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-sync-typed-future-task-test").required();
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
                    io_value :: std.io.sync()
                    future : mut std.io.Future(u8) = std.io.async_value(io_value, u8, produce) catch |err| {
                        return 1
                    }
                    result :: std.io.await_value(io_value, u8, ^future) catch |err| {
                        return 2
                    }
                    return result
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
fn builds_and_runs_imported_std_io_sync_typed_future_task_errors() {
    let temp_dir =
        unique_temp_dir("ysa-driver-std-io-sync-typed-future-task-errors-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                fail_task :: proc(io: std.io.Io) std.io.Error!u8 {
                    return std.io.Error.timeout
                }

                main :: proc() u8 {
                    io_value :: std.io.sync()
                    future : mut std.io.Future(u8) = std.io.async_value(io_value, u8, fail_task) catch |err| {
                        return 1
                    }
                    _ = std.io.await_value(io_value, u8, ^future) catch |err| {
                        match err {
                            .timeout => {
                                match future.failed {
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
fn builds_and_runs_imported_std_io_sync_future_task_errors() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-sync-future-task-errors-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                fail_task :: proc(io: std.io.Io) std.io.Error!void {
                    return std.io.Error.timeout
                }

                main :: proc() u8 {
                    io_value :: std.io.sync()
                    future : mut std.io.TaskFuture = io_value.async(fail_task) catch |err| {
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
fn builds_and_runs_imported_std_io_sync_group_task_errors() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-sync-group-task-errors-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                fail_task :: proc(io: std.io.Io) std.io.Error!void {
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
fn builds_and_runs_imported_std_io_sync_cancellation_controls() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-sync-cancel-controls-test").required();
    fs::create_dir_all(&temp_dir).required();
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
fn builds_and_runs_imported_std_io_sync_rejects_concurrent_task() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-sync-concurrent-task-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                noop :: proc(io: std.io.Io) std.io.Error!void {
                    return
                }

                main :: proc() u8 {
                    io_value :: std.io.sync()
                    _ = io_value.concurrent(noop) catch |err| {
                        match err {
                            .concurrency_unavailable => { return 7 }
                            _ => { return 1 }
                        }
                    }
                    return 2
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
fn builds_and_runs_imported_std_platform_thread_identity() {
    let temp_dir = unique_temp_dir("ysa-driver-std-platform-thread-identity-test").required();
    fs::create_dir_all(&temp_dir).required();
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
fn builds_and_runs_imported_std_io_threaded_future_task() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-threaded-future-task-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                noop :: proc(io: std.io.Io) std.io.Error!void {
                    return
                }

                main :: proc() u8 {
                    match std.platform.thread.join(std.thread.self()) == 22 {
                        true => {}
                        false => { return 3 }
                    }
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.threaded(std.mem.default_allocator())
                    future : mut std.io.TaskFuture = io_value.async(noop) catch |err| {
                        return 1
                    }
                    io_value.await(^future) catch |err| {
                        return 2
                    }
                    io_value.cancel(^future) catch |err| {
                        return 3
                    }
                    return 7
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
fn builds_and_runs_imported_std_io_threaded_task_cancellation_point() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-threaded-task-cancellation-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                wait_for_cancel :: proc(io: std.io.Io) std.io.Error!void {
                    waiting : bool = true
                    while waiting {
                        match io.cancel_requested() {
                            true => { waiting = false }
                            false => {}
                        }
                    }
                    return std.io.check_canceled(io)
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.threaded(std.mem.default_allocator())
                    future : mut std.io.TaskFuture = io_value.concurrent(wait_for_cancel) catch |err| {
                        return 1
                    }
                    io_value.cancel(^future) catch |err| {
                        match err {
                            .canceled => { return 7 }
                            _ => { return 2 }
                        }
                    }
                    return 3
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
fn builds_and_runs_imported_std_io_threaded_future_task_errors() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-threaded-future-task-errors-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                fail_task :: proc(io: std.io.Io) std.io.Error!void {
                    return std.io.Error.timeout
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.threaded(std.mem.default_allocator())
                    future : mut std.io.TaskFuture = io_value.async(fail_task) catch |err| {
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
fn builds_and_runs_imported_std_io_threaded_typed_future_task() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-threaded-typed-future-task-test").required();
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
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.threaded(std.mem.default_allocator())
                    future : mut std.io.Future(u8) = std.io.concurrent_value(io_value, u8, produce) catch |err| {
                        return 1
                    }
                    result :: std.io.await_value(io_value, u8, ^future) catch |err| {
                        return 2
                    }
                    return result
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
fn builds_and_runs_imported_std_io_threaded_group_tasks() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-threaded-group-tasks-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                noop :: proc(io: std.io.Io) std.io.Error!void {
                    return
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.threaded(std.mem.default_allocator())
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
fn builds_and_runs_imported_std_io_threaded_group_task_errors() {
    let temp_dir = unique_temp_dir("ysa-driver-std-io-threaded-group-task-errors-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
                std :: @import("std")

                fail_task :: proc(io: std.io.Io) std.io.Error!void {
                    return std.io.Error.timeout
                }

                main :: proc() u8 {
                    alloc :: @createAlloc(.c_alloc)
                    io_value :: std.io.threaded(std.mem.default_allocator())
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
fn builds_and_runs_imported_std_platform_event_poll() {
    let temp_dir = unique_temp_dir("ysa-driver-std-platform-event-poll-test").required();
    fs::create_dir_all(&temp_dir).required();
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
                        returned_events: 3,
                    }
                    count :: std.platform.event.poll(events, 0) catch |err| {
                        return 1
                    }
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
