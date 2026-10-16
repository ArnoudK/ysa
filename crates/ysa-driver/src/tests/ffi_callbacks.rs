use super::helpers::*;

#[test]
fn callback_lifetime_contracts_work_across_native_c_integration() {
    let temp_dir = unique_temp_dir("ysa-driver-ffi-callback-test").required();
    fs::create_dir_all(&temp_dir).required();
    let c_path = temp_dir.join("callbacks.c");
    let object_path = temp_dir.join("callbacks.o");
    fs::write(
        &c_path,
        r"
            typedef int (*ysa_callback)(void *, int);
            static ysa_callback retained_callback;
            static void *retained_userdata;

            int invoke_twice(ysa_callback callback, void *userdata, int value) {
                return callback(userdata, value) + callback(userdata, value + 1);
            }

            void retain_callback(ysa_callback callback, void *userdata) {
                retained_callback = callback;
                retained_userdata = userdata;
            }

            int invoke_retained(int value) {
                return retained_callback(retained_userdata, value);
            }
        ",
    )
    .required();
    compile_c_object(&c_path, &object_path);

    let source_path = temp_dir.join("main.ysa");
    fs::write(
        &source_path,
        r#"
            @link(@objectFile("./callbacks.o"))

            State :: struct { base: i32 }

            add :: proc(userdata: ^mut u8, value: i32) i32 {
                state :: @ptrCast(^mut State, userdata)
                return state^.base + value
            }

            invoke_twice :: @extern(
                .c,
                "invoke_twice",
                proc(callback: proc(userdata: ^mut u8, value: i32) i32, userdata: ^mut u8, value: i32) i32,
                @callbackBorrowed("callback", "userdata"),
            )
            retain_callback :: @extern(
                .c,
                "retain_callback",
                proc(callback: proc(userdata: ^mut u8, value: i32) i32, userdata: ^mut u8) void,
                @callbackRetained("callback", "userdata"),
            )
            invoke_retained :: @extern(.c, "invoke_retained", proc(value: i32) i32)

            main :: proc() i32 {
                alloc :: @import("std").mem.default_allocator()
                state_storage :: alloc.alloc(State, 1) catch |_| { return 1 }
                state :: ^state_storage[0]
                state^.base = 40
                borrowed :: invoke_twice(add, @ptrCast(^mut u8, state), 0)
                match borrowed == 81 {
                    false => {
                        alloc.free(State, state_storage)
                        return 1
                    }
                    true => {}
                }
                retain_callback(add, @ptrCast(^mut u8, state))
                retained :: invoke_retained(2)
                alloc.free(State, state_storage)
                return retained
            }
        "#,
    )
    .required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("ffi_callbacks")),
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
