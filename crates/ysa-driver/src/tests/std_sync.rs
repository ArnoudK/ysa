use super::helpers::*;

#[test]
fn builds_and_runs_std_sync_mutex_and_condition_lifecycle() {
    let temp_dir = unique_temp_dir("ysa-driver-std-sync-lifecycle-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
            std :: @import("std")

            main :: proc() i32 {
                alloc :: @createAlloc(.c_alloc)
                io :: std.io.sync()
                mutex : mut ^mut std.sync.Mutex = @null(^mut std.sync.Mutex)
                condition : mut ^mut std.sync.Condition = @null(^mut std.sync.Condition)
                std.sync.mutex_create(alloc, ^mutex) catch |err| { return 1 }
                std.sync.condition_create(alloc, ^condition) catch |err| { return 2 }
                std.sync.mutex_lock(io, mutex) catch |err| { return 3 }
                std.sync.condition_signal(io, condition) catch |err| { return 4 }
                std.sync.condition_broadcast(io, condition) catch |err| { return 5 }
                std.sync.mutex_unlock(io, mutex) catch |err| { return 6 }
                std.sync.condition_destroy(alloc, condition) catch |err| { return 7 }
                std.sync.mutex_destroy(alloc, mutex) catch |err| { return 8 }
                return 0
            }
        "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("sync_lifecycle")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}

#[test]
fn std_condition_wait_coordinates_a_spawned_thread() {
    let temp_dir = unique_temp_dir("ysa-driver-std-sync-wait-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
            std :: @import("std")

            State :: struct {
                mutex: ^mut std.sync.Mutex,
                condition: ^mut std.sync.Condition,
                io: std.io.Io,
                ready: bool,
            }

            worker :: proc(raw: ^mut u8) ^mut u8 {
                gc :: @createGC()
                state : mut ^mut State = @ptrCast(^mut State, raw)
                std.sync.mutex_lock(state^.io, state^.mutex) catch |err| { return raw }
                state^.ready = true
                std.sync.condition_signal(state^.io, state^.condition) catch |err| { return raw }
                std.sync.mutex_unlock(state^.io, state^.mutex) catch |err| { return raw }
                _ = gc.collect()
                return raw
            }

            main :: proc() i32 {
                gc :: @createGC()
                alloc :: @createAlloc(.c_alloc)
                io :: std.io.sync()
                state : mut State = State.{
                    mutex: @null(^mut std.sync.Mutex),
                    condition: @null(^mut std.sync.Condition),
                    io: io,
                    ready: false,
                }
                std.sync.mutex_create(alloc, ^state.mutex) catch |err| { return 1 }
                std.sync.condition_create(alloc, ^state.condition) catch |err| { return 2 }
                std.sync.mutex_lock(io, state.mutex) catch |err| { return 3 }
                handle : mut std.thread.Handle = std.thread.Handle.{ id: 0 }
                result : i32 = gc.spawn(worker, @ptrCast(^mut u8, ^state), ^handle.id)
                match result == 0 {
                    true => {}
                    false => { return 4 }
                }
                while state.ready == false {
                    std.sync.condition_wait(io, state.condition, state.mutex) catch |err| { return 5 }
                }
                std.sync.mutex_unlock(io, state.mutex) catch |err| { return 6 }
                std.thread.join(io, handle) catch |err| { return 7 }
                std.sync.condition_destroy(alloc, state.condition) catch |err| { return 8 }
                std.sync.mutex_destroy(alloc, state.mutex) catch |err| { return 9 }
                return 0
            }
        "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("sync_wait")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}
