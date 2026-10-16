use super::helpers::*;

#[test]
fn repeated_concurrent_gc_threads_collect_and_unregister_cleanly() {
    let temp_dir = unique_temp_dir("ysa-driver-gc-thread-stress-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
            std :: @import("std")

            State :: struct {
                completed: @atomic(u64),
            }

            worker :: proc(raw: ^mut u8) ^mut u8 {
                gc :: @createGC()
                _ = gc.collect()
                _ = gc.collect()
                state : mut ^mut State = @ptrCast(^mut State, raw)
                _ = @atomicFetchAdd(^state^.completed, 1, .acq_rel)
                return raw
            }

            join_status :: proc(io: std.io.Io, handle: std.thread.Handle) i32 {
                std.thread.join(io, handle) catch |err| { return 1 }
                return 0
            }

            main :: proc() i32 {
                gc :: @createGC()
                alloc :: std.mem.default_allocator()
                state_storage :: alloc.alloc(State, 1) catch |_| { return 1 }
                state :: ^state_storage[0]
                state^ = State.{
                    completed: @atomicInit(u64, 0),
                }
                first : mut u64 = 0
                second : mut u64 = 0
                result : mut i32 = @gcSpawn(gc, worker, @ptrCast(^mut u8, state), ^first)
                result = result + @gcSpawn(gc, worker, @ptrCast(^mut u8, state), ^second)
                io :: std.io.sync()
                result = result + join_status(io, std.thread.Handle.{ id: first })
                result = result + join_status(io, std.thread.Handle.{ id: second })
                completed :: @atomicLoad(^state^.completed, .acquire)
                alloc.free(State, state_storage)
                match completed == 2 {
                    true => { return result }
                    false => { return 99 }
                }
            }
        "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("gc_thread_stress")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    for _ in 0..25 {
        let output = Command::new(&artifact.execution_plan.program)
            .args(&artifact.execution_plan.args)
            .output()
            .required();
        assert_eq!(output.status.code(), Some(0), "{:?}", output.stderr);
        assert!(output.stdout.is_empty());
        assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    }
}

#[test]
fn kernel_gc_join_rejects_invalid_repeated_stale_and_self_handles() {
    let source_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../e2e/cases/thread/spawn_join.ysa");
    let temp_dir = unique_temp_dir("ysa-driver-kernel-gc-join-test").required();
    fs::create_dir_all(&temp_dir).required();
    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("kernel_gc_join")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(42), "{:?}", output.stderr);
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
}

#[test]
fn kernel_gc_preserves_a_root_owned_only_by_a_parked_worker() {
    let temp_dir = unique_temp_dir("ysa-driver-kernel-gc-thread-root-test").required();
    fs::create_dir_all(&temp_dir).required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
            std :: @import("std")

            State :: struct {
                ready: @atomic(u64),
                proceed: @atomic(u64),
                observed: @atomic(i32),
            }

            worker :: proc(raw: ^mut u8) ^mut u8 {
                gc :: @createGC()
                keep :: gc.allocator().alloc(i32, 1) catch |_| { return raw }
                keep[0] = 42
                state : mut ^mut State = @ptrCast(^mut State, raw)
                @atomicStore(^state^.ready, 1, .release)
                waiting : bool = true
                while waiting {
                    match @atomicLoad(^state^.proceed, .acquire) == 1 {
                        true => { waiting = false }
                        false => {}
                    }
                }
                @atomicStore(^state^.observed, keep[0], .release)
                return raw
            }

            main :: proc() i32 {
                gc :: @createGC()
                backing :: std.platform.linux.memory.MmapBytesAllocator.{}
                raw :: backing.allocator()
                state_storage :: raw.alloc(State, 1) catch |_| { return 1 }
                state :: ^state_storage[0]
                state^ = State.{
                    ready: @atomicInit(u64, 0),
                    proceed: @atomicInit(u64, 0),
                    observed: @atomicInit(i32, 0),
                }
                handle : mut u64 = 0
                status :: @gcSpawn(gc, worker, @ptrCast(^mut u8, state), ^handle)
                match status == 0 {
                    true => {}
                    false => { return 10 }
                }
                waiting : bool = true
                while waiting {
                    match @atomicLoad(^state^.ready, .acquire) == 1 {
                        true => { waiting = false }
                        false => {}
                    }
                }
                _ = gc.collect()
                @atomicStore(^state^.proceed, 1, .release)
                std.thread.join(std.io.sync(), std.thread.Handle.{id: handle}) catch {
                    return 11
                }
                observed :: @atomicLoad(^state^.observed, .acquire)
                raw.free(State, state_storage)
                return observed
            }
        "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            profile: BuildProfile::Release,
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("kernel_gc_thread_root")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    for _ in 0..10 {
        let output = Command::new(&artifact.execution_plan.program)
            .args(&artifact.execution_plan.args)
            .output()
            .required();
        assert_eq!(output.status.code(), Some(42), "{:?}", output.stderr);
        assert!(output.stdout.is_empty());
        assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    }
}

#[test]
fn kernel_gc_reads_typed_roots_from_imported_objects() {
    let temp_dir = unique_temp_dir("ysa-driver-kernel-gc-import-roots-test").required();
    fs::create_dir_all(&temp_dir).required();
    let helper_path = temp_dir.join("helper.ysa");
    fs::write(
        &helper_path,
        r"
            pub collect_with_live_root :: proc() i32 {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                keep :: alloc.alloc(i32, 1) catch |_| { return 1 }
                keep[0] = 42
                dead :: alloc.alloc(i32, 1) catch |_| { return 1 }
                dead[0] = 9
                _ = gc.collect()
                return keep[0]
            }
        ",
    )
    .required();
    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
            helper :: @import("./helper.ysa")

            main :: proc() i32 {
                @withGC()
                return helper.collect_with_live_root()
            }
        "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            link_mode: LinkMode::Kernel,
            output_path: Some(temp_dir.join("kernel_gc_import_roots")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(42), "{:?}", output.stderr);
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}
