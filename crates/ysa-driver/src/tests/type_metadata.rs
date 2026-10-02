use super::helpers::*;

#[test]
fn type_visitors_trace_active_reference_fields_without_gc() {
    let temp_dir = unique_temp_dir("ysa-type-visitor-test").required();
    fs::create_dir_all(&temp_dir).required();
    let c_path = temp_dir.join("visitor.c");
    let object_path = temp_dir.join("visitor.o");
    fs::write(
        &c_path,
        r"
        #include <stdint.h>
        #include <stddef.h>
        typedef void (*visit_fn)(void *, void *);
        typedef void (*trace_fn)(void *, size_t, void *, visit_fn);
        struct State { void *expected; int count; int invalid; };
        static void visit(void *context, void *edge) {
            struct State *state = context;
            state->count += 1;
            if (edge != state->expected) state->invalid = 1;
        }
        int trace_count(void *trace, void *storage, uint64_t count, void *expected) {
            struct State state = { expected, 0, 0 };
            ((trace_fn)trace)(storage, count, &state, visit);
            return state.invalid ? -1 : state.count;
        }
        uint64_t pointer_bits(void *pointer) { return (uintptr_t)pointer; }
    ",
    )
    .required();
    compile_c_object(&c_path, &object_path);
    let source_path = temp_dir.join("main.ysa");
    fs::write(&source_path, r#"
        @link(@objectFile("./visitor.o"))
        builtin :: @import("builtin")
        Choice :: tag { empty: void, pointer: ^mut i32 }
        Failure :: error { failed }
        Fields :: struct {
            number: u64, edges: [2]^mut i32, choice: Choice,
            optional: ?^mut i32, result: Failure!^mut i32,
        }
        trace_count :: @extern(.c, "trace_count", proc(trace: [*]u8, storage: ^mut u8, count: u64, expected: ^mut i32) i32)
        pointer_bits :: @extern(.c, "pointer_bits", proc(pointer: ^mut i32) u64)
        main :: proc() i32 {
            number : mut i32 = 42
            fields : mut Fields = Fields.{
                number: pointer_bits(^number), edges: [^number, ^number],
                choice: Choice.pointer{^number}, optional: Some(^number), result: Failure.failed,
            }
            layout :: builtin.type_layout(Fields)()
            storage :: @ptrCast(^mut u8, ^fields)
            empty_count :: trace_count(layout.trace, @null(^mut u8), 0, ^number)
            @assert(empty_count == 0)
            active_count :: trace_count(layout.trace, storage, 1, ^number)
            @assert(active_count == 4)
            fields.choice = Choice.empty{}
            fields.optional = None
            fields.result = ^number
            updated_count :: trace_count(layout.trace, storage, 1, ^number)
            @assert(updated_count == 3)
            scalar_count :: trace_count(@typeTrace(u64), @ptrCast(^mut u8, ^fields.number), 1, ^number)
            @assert(scalar_count == 0)
            return 0
        }
    "#).required();
    for profile in [BuildProfile::Dev, BuildProfile::Release] {
        let artifact = build_native_executable(
            source_path.to_str().required(),
            &NativeBuildOptions {
                target: native_e2e_target(),
                profile,
                output_path: Some(temp_dir.join(format!("visitor-{profile:?}"))),
                ..NativeBuildOptions::default()
            },
        )
        .required();
        let output = Command::new(&artifact.execution_plan.program)
            .args(&artifact.execution_plan.args)
            .output()
            .required();
        assert_eq!(output.status.code(), Some(0), "{:?}", output.stderr);
        assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    }
}
