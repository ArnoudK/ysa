use super::helpers::*;
use crate::*;

#[test]
fn rejects_returning_an_address_into_the_current_frame() {
    let analyzed = analyze(
        &parse(
            r"
            bad :: proc() ^i32 {
                value : mut i32 = 1
                return ^value
            }
        ",
        )
        .module,
    );

    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::InvalidReferenceLifetime { .. }
        ) && diagnostic.span.is_some()),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn infers_a_returned_slice_borrowed_from_a_parameter() {
    let analyzed = analyze(
        &parse(
            r"
            first :: proc(items: []i32) []i32 {
                return items[0..1]
            }

            main :: proc(items: []i32) i32 {
                view :: first(items)
                return view[0]
            }
        ",
        )
        .module,
    );

    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_use_after_free_and_realloc() {
    for operation in ["free", "realloc"] {
        let tail = if operation == "free" {
            "alloc.free(alias)"
        } else {
            "replacement :: alloc.realloc(alias, 2)\n                _ = replacement"
        };
        let source = format!(
            r"
                main :: proc() i32 {{
                    alloc :: @createAlloc(.c_alloc)
                    items :: alloc.alloc(i32, 1)
                    alias :: items
                    {tail}
                    return items[0]
                }}
            "
        );
        let analyzed = analyze(&parse(&source).module);
        assert!(
            analyzed.diagnostics.iter().any(|diagnostic| matches!(
                diagnostic.kind,
                DiagnosticKind::UseAfterInvalidation { .. }
            ) && diagnostic.span.is_some()),
            "{operation}: {:?}",
            analyzed.diagnostics
        );
    }
}

#[test]
fn rejects_an_invalidation_reused_by_a_later_loop_iteration() {
    let analyzed = analyze(
        &parse(
            r"
                main :: proc() void {
                    alloc :: @createAlloc(.c_alloc)
                    items :: alloc.alloc(i32, 1)
                    keep_going : bool = true
                    while keep_going {
                        _ = items[0]
                        alloc.free(items)
                    }
                }
            ",
        )
        .module,
    );

    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::UseAfterInvalidation { .. }
        )),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_transferring_a_frame_address_to_a_gc_thread() {
    let analyzed = analyze(
        &parse(
            r"
            worker :: proc(raw: ^mut u8) ^mut u8 {
                return raw
            }

            main :: proc() void {
                @withGC()
                gc :: @createGC()
                value : mut u8 = 1
                handle : mut u64 = 0
                _ = @gcSpawn(gc, worker, ^value, ^handle)
            }
        ",
        )
        .module,
    );

    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::InvalidReferenceLifetime { .. }
        ) && diagnostic.span.is_some()),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_overlapping_mutable_borrows() {
    let analyzed = analyze(
        &parse(
            r"
            main :: proc() i32 {
                value : mut i32 = 1
                first :: ^value
                second :: ^value
                return first^ + second^
            }
        ",
        )
        .module,
    );

    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::BorrowConflict { .. }
        ) && diagnostic.span.is_some()),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn ends_a_mutable_borrow_after_its_last_use() {
    let analyzed = analyze(
        &parse(
            r"
            main :: proc() i32 {
                value : mut i32 = 1
                first :: ^value
                observed :: first^
                second :: ^value
                second^ = 2
                return observed + second^
            }
        ",
        )
        .module,
    );

    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn allows_multiple_shared_borrows() {
    let analyzed = analyze(
        &parse(
            r"
            main :: proc() i32 {
                value : i32 = 1
                first :: ^value
                second :: ^value
                return first^ + second^
            }
        ",
        )
        .module,
    );

    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_owner_write_during_a_live_borrow() {
    let analyzed = analyze(
        &parse(
            r"
            main :: proc() i32 {
                value : mut i32 = 1
                borrowed :: ^value
                value = 2
                return borrowed^
            }
        ",
        )
        .module,
    );

    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::BorrowConflict { .. }
        ) && diagnostic.span.is_some()),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_overlapping_mutable_call_arguments() {
    let analyzed = analyze(
        &parse(
            r"
            touch :: proc(left: []mut i32, right: []mut i32) void {
                left[0] = right[0]
            }

            main :: proc(items: []mut i32) void {
                touch(items, items)
            }
        ",
        )
        .module,
    );

    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::BorrowConflict { .. }
        ) && diagnostic.span.is_some()),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn allows_returning_a_pointer_minted_by_inline_assembly() {
    let analyzed = analyze(
        &parse(
            r#"
            mint :: proc(bits: i64) ^mut u8 {
                result : mut ^mut u8 = @null(^mut u8)
                @asm(
                    ["movq $$1, $$0"],
                    [
                        out ("rax") result,
                        in ("rdi") bits,
                    ],
                    [],
                )
                return result
            }
        "#,
        )
        .module,
    );

    assert!(
        !analyzed.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::InvalidReferenceLifetime { .. }
        )),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn match_arm_invalidation_does_not_leak_from_a_returning_arm() {
    let analyzed = analyze(
        &parse(
            r"
            main :: proc(fail: bool) i32 {
                alloc :: @createAlloc(.c_alloc)
                value := alloc.create(i32)
                match fail {
                    true => {
                        alloc.free(value)
                        return 1
                    }
                    false => {}
                }
                value^ = 2
                alloc.free(value)
                return 0
            }
        ",
        )
        .module,
    );

    assert!(
        !analyzed.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::UseAfterInvalidation { .. }
        )),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn match_arm_invalidation_reaches_code_after_the_match() {
    let analyzed = analyze(
        &parse(
            r"
            main :: proc(free_value: bool) i32 {
                alloc :: @createAlloc(.c_alloc)
                value := alloc.create(i32)
                match free_value {
                    true => { alloc.free(value) }
                    false => {}
                }
                return value^
            }
        ",
        )
        .module,
    );

    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::UseAfterInvalidation { .. }
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
