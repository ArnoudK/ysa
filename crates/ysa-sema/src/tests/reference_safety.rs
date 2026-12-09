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
            &diagnostic.kind,
            DiagnosticKind::BorrowConflict {
                conflict: BorrowConflict::Overlap { holder, new_is_mutable: true },
                ..
            } if holder == "first"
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
            &diagnostic.kind,
            DiagnosticKind::BorrowConflict {
                conflict: BorrowConflict::Write { owner, holder },
                ..
            } if owner == "value" && holder == "borrowed"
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
            DiagnosticKind::BorrowConflict {
                conflict: BorrowConflict::Arguments(1, 2),
                ..
            }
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
fn views_of_frame_storage_cannot_be_returned() {
    let source = r"
            Holder :: struct { items: [4]i32 }
            local_slice :: proc() []i32 {
                local : [2]i32 : [1, 2]
                return local[0..2]
            }
            by_value :: proc(items: [4]i32) []i32 {
                view :: items[1..3]
                return view
            }
            long_hand :: proc() []i32 {
                local : mut [2]i32 = [1, 2]
                return @sliceFromPtr(@ptrCast([*]i32, ^local[0]), 2)
            }
            through_pointer :: proc(holder: ^mut Holder) []mut i32 {
                return holder^.items[0..2]
            }
            temporary :: proc() i32 {
                view :: make()[0..1]
                return view[0]
            }
            make :: proc() [2]i32 {
                return [1, 2]
            }
        ";
    let analyzed = analyze(&parse(source).module);
    let found: Vec<_> = analyzed
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let text = diagnostic
                .span
                .map_or("", |span| &source[span.start..span.end]);
            (diagnostic.message.as_str(), text)
        })
        .collect();
    let escape =
        "cannot return a view of storage in the current frame; it ends when the procedure returns";
    assert_eq!(
        found,
        [
            (
                "only a fixed array stored in a binding, field, or element can be sliced; bind this value to a name first",
                "make()"
            ),
            (escape, "local[0..2]"),
            (escape, "view"),
            (escape, "@sliceFromPtr(@ptrCast([*]i32, ^local[0]), 2)"),
        ]
    );
}

#[test]
fn views_of_frame_storage_cannot_be_stored_through_parameters() {
    let source = r"
            Holder :: struct { items: []i32, first: ^i32 }
            Box :: struct { holder: ?Holder }
            through_pointer :: proc(holder: ^mut Holder) void {
                local : [2]i32 = [1, 2]
                holder^.items = local[0..2]
            }
            address :: proc(holder: ^mut Holder) void {
                value : i32 = 3
                holder^.first = ^value
            }
            into_slice :: proc(slots: []mut ^i32) void {
                value : i32 = 3
                slots[0] = ^value
            }
            wrapped :: proc(box: ^mut Box) void {
                local : [2]i32 = [1, 2]
                view :: local[0..1]
                box^.holder = Some(Holder.{items: view, first: ^local[0]})
            }
            stays_in_frame :: proc(holder: ^mut Holder, other: []i32) void {
                holder^.items = other[0..1]
                local : mut Holder = Holder.{items: other, first: ^other[0]}
                data : [2]i32 = [1, 2]
                local.items = data[0..2]
                inner :: ^local
                inner^.items = data[0..1]
            }
        ";
    let analyzed = analyze(&parse(source).module);
    let found: Vec<_> = analyzed
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let text = diagnostic
                .span
                .map_or("", |span| &source[span.start..span.end]);
            (diagnostic.message.as_str(), text)
        })
        .collect();
    let stored = |param: &str| {
        format!(
            "cannot store a view of storage in the current frame through parameter `{param}`; the storage ends when the procedure returns, but the caller can still reach the view"
        )
    };
    let expected = [
        (stored("holder"), "local[0..2]"),
        (stored("holder"), "^value"),
        (stored("slots"), "^value"),
        (
            stored("box"),
            "Some(Holder.{items: view, first: ^local[0]})",
        ),
    ];
    assert_eq!(
        found,
        expected
            .iter()
            .map(|(message, text)| (message.as_str(), *text))
            .collect::<Vec<_>>()
    );
}
