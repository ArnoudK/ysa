use super::RequiredOption;
use crate::Database;

const SOURCE: &str = r#"helper :: proc(value: i32) i32 { return value + 1 }

main :: proc() i32 { return helper(1) }

test "adds one" {
    @assert(helper(1) == 2)
}

test "broken" {
    flag : bool = 5
    @assert(flag)
}
"#;

#[test]
fn test_bodies_are_checked_without_a_selected_test() {
    let (db, root) = Database::from_source("src/main.ysa", SOURCE).required();
    assert!(db.full_diagnostics(root).is_empty());
    let diagnostics = db.test_diagnostics(root);
    let start = SOURCE.find("5\n").required();
    let located: Vec<_> = diagnostics
        .iter()
        .map(|diagnostic| {
            (
                diagnostic.message.as_str(),
                diagnostic.span.map(|span| span.start),
            )
        })
        .collect();
    assert_eq!(
        located,
        [(
            "Binding `flag` expects `bool`. Found `untyped int` instead.",
            Some(start)
        )]
    );
}

#[test]
fn a_selected_test_replaces_the_module_entry() {
    let (mut db, root) = Database::from_source("src/main.ysa", SOURCE).required();
    db.set_test_entry(root, "adds one".to_owned());
    assert!(
        db.full_diagnostics(root).is_empty(),
        "{:?}",
        db.full_diagnostics(root)
    );
}
