use super::helpers::*;
use crate::*;

#[test]
fn rejects_mem_copy_when_source_and_destination_are_the_same_slice() {
    let source = r"
            main :: proc(items: []mut i32) void {
                @memCopy(items, items)
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::MemCopyOverlap { builtin }
                if builtin == "@memCopy" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_mem_copy_n_when_known_ranges_overlap() {
    let source = r"
            main :: proc(items: []mut i32) void {
                @memCopyN(items[0..2], items[1..3], 2)
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::MemCopyOverlap { builtin }
                if builtin == "@memCopyN" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn invalid_memory_builtin_diagnostics_are_structured() {
    let source = r"
            main :: proc(items: []i32, mutable_items: []mut i32, bytes: []mut u8) void {
                @memCopy(1, mutable_items)
                @memCopy(items, mutable_items)
                @memCopy(mutable_items, 1)
                @memCopy(mutable_items, bytes)
                @memCopyN(mutable_items, mutable_items, false)
                @memCopyN(mutable_items, mutable_items, -1)
                @memSet(1, 0)
                @memSet(items, 0)
                @memSet(mutable_items, false)
            }
        ";

    let analyzed = analyze(&parse(source).module);
    assert_diagnostics(
        &analyzed.diagnostics,
        &[
            DiagnosticKind::MemCopyDestinationRequiresMutableSlice {
                actual: "untyped int".into(),
            },
            DiagnosticKind::MemCopyDestinationRequiresMutable,
            DiagnosticKind::MemCopySourceRequiresSlice {
                actual: "untyped int".into(),
            },
            DiagnosticKind::MemCopySliceStorageMismatch {
                builtin: "@memCopy".into(),
                destination: "[]mut i32".into(),
                source: "[]mut u8".into(),
            },
            DiagnosticKind::BuiltinIntegerArgumentTypeMismatch {
                builtin: "@memCopyN".into(),
                argument: "count".into(),
                actual: "bool".into(),
            },
            DiagnosticKind::BuiltinIntegerArgumentNegative {
                builtin: "@memCopyN".into(),
                argument: "count".into(),
            },
            DiagnosticKind::MemSetDestinationRequiresMutableSlice {
                actual: "untyped int".into(),
            },
            DiagnosticKind::MemSetDestinationRequiresMutable,
            DiagnosticKind::MemSetValueTypeMismatch {
                expected: "i32".into(),
                actual: "bool".into(),
            },
        ],
    );
}
