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
                alloc :: @createAlloc(.c_alloc)
                state := alloc.create(State)
                state^ = State.{
                    completed: @atomicInit(u64, 0),
                }
                first : mut u64 = 0
                second : mut u64 = 0
                result : mut i32 = gc.spawn(worker, @ptrCast(^mut u8, state), ^first)
                result = result + gc.spawn(worker, @ptrCast(^mut u8, state), ^second)
                io :: std.io.sync()
                result = result + join_status(io, std.thread.Handle.{ id: first })
                result = result + join_status(io, std.thread.Handle.{ id: second })
                completed :: @atomicLoad(^state^.completed, .acquire)
                alloc.free(state)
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
