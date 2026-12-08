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

// C that passes and receives by-value structs in each x86_64 register class:
// one integer register, mixed SSE and integer, two SSE vectors, and memory.
const AGGREGATE_CALLBACKS_C: &str = r"
            #include <stdint.h>
            typedef struct { uint8_t tag; uint32_t value; } Packed;
            typedef struct { double scale; int32_t code; } Mixed;
            typedef struct { float a, b, c, d; } Quad;
            typedef struct { uint64_t a, b, c; } Large;

            int32_t call_packed(int32_t (*f)(Packed), uint8_t tag, uint32_t value) {
                Packed packed = { tag, value };
                return f(packed);
            }
            int32_t call_mixed(int32_t (*f)(int32_t, Mixed), double scale, int32_t code) {
                Mixed mixed = { scale, code };
                return f(1, mixed);
            }
            int32_t call_quad(int32_t (*f)(Quad)) {
                Quad quad = { 1.0f, 2.0f, 3.0f, 4.0f };
                return f(quad);
            }
            uint64_t call_make_packed(Packed (*f)(uint32_t)) {
                Packed packed = f(40);
                return packed.tag + packed.value;
            }
            uint64_t call_make_large(Large (*f)(uint64_t)) {
                Large large = f(10);
                return large.a + large.b + large.c;
            }
        ";

const AGGREGATE_CALLBACKS_YSA: &str = r#"
            @link(@objectFile("./aggregates.o"))

            Packed :: struct { low: u8, value: u32 }
            Mixed :: struct { scale: f64, code: i32 }
            Quad :: struct { a: f32, b: f32, c: f32, d: f32 }
            Large :: struct { a: u64, b: u64, c: u64 }

            call_packed :: @extern(.c, "call_packed", proc(f: proc(packed: Packed) i32, low: u8, value: u32) i32, @callbackBorrowed("f"))
            call_mixed :: @extern(.c, "call_mixed", proc(f: proc(first: i32, mixed: Mixed) i32, scale: f64, code: i32) i32, @callbackBorrowed("f"))
            call_quad :: @extern(.c, "call_quad", proc(f: proc(quad: Quad) i32) i32, @callbackBorrowed("f"))
            call_make_packed :: @extern(.c, "call_make_packed", proc(f: proc(value: u32) Packed) u64, @callbackBorrowed("f"))
            call_make_large :: @extern(.c, "call_make_large", proc(f: proc(base: u64) Large) u64, @callbackBorrowed("f"))

            sum_packed :: proc(packed: Packed) i32 {
                return @intCast(i32, packed.low) + @intCast(i32, packed.value)
            }

            sum_mixed :: proc(first: i32, mixed: Mixed) i32 {
                return first + @intFromFloat(i32, mixed.scale) + mixed.code
            }

            sum_quad :: proc(quad: Quad) i32 {
                return @intFromFloat(i32, quad.a +. quad.b +. quad.c +. quad.d)
            }

            make_packed :: proc(value: u32) Packed {
                return Packed.{low: 2, value: value}
            }

            make_large :: proc(base: u64) Large {
                return Large.{a: base, b: base + 1, c: base + 21}
            }

            main :: proc() i32 {
                match call_packed(sum_packed, 7, 35) == 42 {
                    true => {}
                    false => { return 1 }
                }
                match call_mixed(sum_mixed, 30.0, 11) == 42 {
                    true => {}
                    false => { return 2 }
                }
                match call_quad(sum_quad) == 10 {
                    true => {}
                    false => { return 3 }
                }
                match call_make_packed(make_packed) == 42 {
                    true => {}
                    false => { return 4 }
                }
                match call_make_large(make_large) == 52 {
                    true => {}
                    false => { return 5 }
                }
                return 0
            }
        "#;

#[test]
fn native_code_passes_aggregates_to_callbacks_in_the_c_abi() {
    let temp_dir = unique_temp_dir("ysa-driver-ffi-callback-aggregates").required();
    fs::create_dir_all(&temp_dir).required();
    let c_path = temp_dir.join("aggregates.c");
    let object_path = temp_dir.join("aggregates.o");
    fs::write(&c_path, AGGREGATE_CALLBACKS_C).required();
    compile_c_object(&c_path, &object_path);
    let source_path = temp_dir.join("main.ysa");
    fs::write(&source_path, AGGREGATE_CALLBACKS_YSA).required();

    let artifact = build_native_executable(
        source_path.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(temp_dir.join("ffi_callback_aggregates")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    assert_eq!(output.status.code(), Some(0), "{:?}", output.stderr);
}
