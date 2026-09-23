use super::{Database, RequiredOption};
use crate::BuildChecks;

#[test]
fn fixed_width_checks_written_types_through_the_original_ast() {
    for text in [
        "main :: proc(value: usize) isize { return 0 }",
        "Record :: struct { items: []?usize }",
        "Choice :: tag { value: isize }",
        "Bits :: flags(usize) { flag }",
        "api :: @extern(.c, \"api\", proc(value: ^isize) usize)",
        "Alias :: usize",
        "unused :: proc(value: Box(usize)) void {}",
        "Factory :: comptime proc(T: type) type { return struct { method :: proc(value: isize) void {} } }",
        "test \"unselected\" { value : usize = @intCast(usize, 1) }",
        "main :: proc() void { while false { value : isize = 0 } }",
    ] {
        let mut db = Database::new();
        let root = db.insert_source("integers.ysa", text);
        assert!(
            db.parse(root).diagnostics.is_empty(),
            "{text}: {:?}",
            db.parse(root).diagnostics
        );
        assert!(db.source_check_diagnostics(root).is_empty());
        db.set_build_checks(
            root,
            BuildChecks {
                require_fixed_width_integers: true,
                ..BuildChecks::default()
            },
        );
        let diagnostics = db.source_check_diagnostics(root);
        let expected = text
            .match_indices("usize")
            .chain(text.match_indices("isize"))
            .map(|(start, _)| start)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(diagnostics.len(), expected.len(), "{text}: {diagnostics:?}");
        assert_eq!(
            diagnostics
                .iter()
                .map(|d| d.span.required().start)
                .collect::<std::collections::BTreeSet<_>>(),
            expected
        );
        for diagnostic in diagnostics {
            let span = diagnostic.span.required();
            assert!(matches!(&text[span.start..span.end], "usize" | "isize"));
            assert_eq!(diagnostic.source_path.as_deref(), Some("integers.ysa"));
            assert!(
                diagnostic
                    .message
                    .contains("checks.require_fixed_width_integers")
            );
        }
        db.set_build_checks(root, BuildChecks::default());
        assert!(db.source_check_diagnostics(root).is_empty());
    }
}

#[test]
fn fixed_width_allows_inference_and_qualified_field_names() {
    let text = r#"
        Record :: struct { usize: u64, isize: i64 }
        main :: proc() i32 {
            ; usize and isize in comments and strings are not type uses.
            text :: "usize isize"
            record :: Record.{usize: 1, isize: 2}
            _ = record.usize
            _ = record.isize
            index :: @sizeOf(u8)
            values : [2]i32 = [12, 34]
            return values[index]
        }
    "#;
    let mut db = Database::new();
    let root = db.insert_source("inferred.ysa", text);
    db.set_build_checks(
        root,
        BuildChecks {
            require_fixed_width_integers: true,
            ..BuildChecks::default()
        },
    );
    assert!(
        db.full_diagnostics(root).is_empty(),
        "{:?}",
        db.full_diagnostics(root)
    );
}
