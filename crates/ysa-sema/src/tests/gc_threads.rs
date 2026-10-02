use super::helpers::*;
use crate::*;

#[test]
fn gc_spawn_requires_a_named_native_thread_entry() {
    let accepted = analyze(
        &parse(
            r"
                worker :: proc(arg: ^mut u8) ^mut u8 {
                    gc :: @createGC()
                    return arg
                }
                main :: proc() i32 {
                    gc :: @createGC()
                    handle : mut u64 = 0
                    return @gcSpawn(gc, worker, @null(^mut u8), ^handle)
                }
            ",
        )
        .module,
    );
    assert!(
        accepted.diagnostics.is_empty(),
        "{:?}",
        accepted.diagnostics
    );

    let rejected = analyze(
        &parse(
            r"
                wrong :: proc(arg: i32) i32 { return arg }
                main :: proc() i32 {
                    gc :: @createGC()
                    handle : mut u64 = 0
                    return @gcSpawn(gc, wrong, @null(^mut u8), ^handle)
                }
            ",
        )
        .module,
    );
    assert!(
        rejected.diagnostics.iter().any(|diagnostic| {
            diagnostic
                .message
                .contains("named `proc(arg: ^mut u8) ^mut u8` procedure")
                && diagnostic.span.is_some()
        }),
        "{:?}",
        rejected.diagnostics
    );
}

#[test]
fn gc_join_requires_a_u64_runtime_handle() {
    let accepted = analyze(
        &parse(
            r"
                main :: proc() i32 {
                    gc :: @createGC()
                    return @gcJoin(gc, @intCast(u64, 1))
                }
            ",
        )
        .module,
    );
    assert!(
        accepted.diagnostics.is_empty(),
        "{:?}",
        accepted.diagnostics
    );

    let rejected = analyze(
        &parse(
            r"
                main :: proc() i32 {
                    gc :: @createGC()
                    return @gcJoin(gc, true)
                }
            ",
        )
        .module,
    );
    assert!(
        rejected
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("a `u64` thread handle")),
        "{:?}",
        rejected.diagnostics
    );
}
