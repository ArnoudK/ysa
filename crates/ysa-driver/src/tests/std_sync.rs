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
                backing :: std.mem.CBytesAllocator.{}
                alloc :: backing.allocator()
                io :: std.io.sync()
                mutex :: std.sync.mutex_create(alloc) catch |_| { return 1 }
                condition :: std.sync.condition_create(alloc) catch |_| {
                    std.sync.mutex_destroy(alloc, mutex) catch |_| { return 1 }
                    return 1
                }
                std.sync.mutex_lock(io, mutex) catch |err| { return 3 }
                std.sync.condition_signal(io, condition) catch |err| { return 4 }
                std.sync.condition_broadcast(io, condition) catch |err| { return 5 }
                std.sync.mutex_unlock(io, mutex) catch |err| { return 6 }
                std.sync.condition_destroy(alloc, condition)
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
                backing :: std.mem.CBytesAllocator.{}
                alloc :: backing.allocator()
                io :: std.io.sync()
                mutex :: std.sync.mutex_create(alloc) catch |_| { return 1 }
                condition :: std.sync.condition_create(alloc) catch |_| {
                    std.sync.mutex_destroy(alloc, mutex) catch |_| { return 1 }
                    return 1
                }
                state : mut State = State.{
                    mutex: mutex,
                    condition: condition,
                    io: io,
                    ready: false,
                }
                std.sync.mutex_lock(io, state.mutex) catch |err| { return 3 }
                handle : mut std.thread.Handle = std.thread.Handle.{ id: 0 }
                result : i32 = @gcSpawn(gc, worker, @ptrCast(^mut u8, ^state), ^handle.id)
                match result == 0 {
                    true => {}
                    false => { return 4 }
                }
                while state.ready == false {
                    std.sync.condition_wait(io, state.condition, state.mutex) catch |err| { return 5 }
                }
                std.sync.mutex_unlock(io, state.mutex) catch |err| { return 6 }
                std.thread.join(io, handle) catch |err| { return 7 }
                std.sync.condition_destroy(alloc, state.condition)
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

#[test]
fn std_mutex_wakes_every_contended_worker_thread() {
    let temp_dir = unique_temp_dir("ysa-driver-std-sync-contended-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
            std :: @import("std")
            worker_thread :: std.platform.thread.worker

            State :: struct {
                mutex: ^mut std.sync.Mutex,
                io: std.io.Io,
                count: u32,
            }

            worker :: proc(raw: [*]mut u8) [*]mut u8 {
                state : mut ^mut State = @ptrCast(^mut State, raw)
                std.sync.mutex_lock(state^.io, state^.mutex) catch |err| { return raw }
                state^.count = state^.count + 1
                std.sync.mutex_unlock(state^.io, state^.mutex) catch |err| { return raw }
                return raw
            }

            main :: proc() i32 {
                backing :: std.mem.CBytesAllocator.{}
                alloc :: backing.allocator()
                io_value :: std.io.sync()
                mutex :: std.sync.mutex_create(alloc) catch |_| { return 1 }
                state : mut State = State.{mutex: mutex, io: io_value, count: 0}
                std.sync.mutex_lock(io_value, mutex) catch |err| { return 2 }
                handles : mut [3]u64 = [0, 0, 0]
                index : u64 = 0
                while index < 3 {
                    status :: worker_thread.create(^handles[index], @null(^worker_thread.ThreadAttributes), worker, @ptrCast([*]mut u8, ^state))
                    match status == 0 {
                        true => { index = index + 1 }
                        false => { return 3 }
                    }
                }
                std.sync.mutex_unlock(io_value, mutex) catch |err| { return 4 }
                index = 0
                while index < 3 {
                    match worker_thread.join(handles[index], @null(^mut [*]mut u8)) == 0 {
                        true => { index = index + 1 }
                        false => { return 5 }
                    }
                }
                match state.count == 3 {
                    true => {}
                    false => { return 6 }
                }
                std.sync.mutex_destroy(alloc, mutex) catch |err| { return 7 }
                return 0
            }
        "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("sync_contended")),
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
fn kernel_worker_join_returns_the_callback_result() {
    let temp_dir = unique_temp_dir("ysa-driver-kernel-worker-result-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
            std :: @import("std")
            worker_thread :: std.platform.thread.worker

            worker :: proc(raw: [*]mut u8) [*]mut u8 {
                return raw
            }

            main :: proc() i32 {
                value : mut i32 = 42
                handle : mut u64 = 0
                status :: worker_thread.create(
                    ^handle,
                    @null(^worker_thread.ThreadAttributes),
                    worker,
                    @ptrCast([*]mut u8, ^value),
                )
                match status == 0 {
                    true => {}
                    false => { return 1 }
                }
                result : mut [*]mut u8 = @null([*]mut u8)
                match worker_thread.join(handle, ^result) == 0 {
                    true => {}
                    false => { return 2 }
                }
                returned : ^mut i32 = @ptrCast(^mut i32, result)
                return returned^
            }
        "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("kernel_worker_result")),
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
