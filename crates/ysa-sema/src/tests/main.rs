use super::helpers::*;
use crate::*;

#[test]
fn rejects_top_level_struct_named_main() {
    let source = r"
            main :: struct {
                value : i32,
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::TopLevelMainReserved
                if diagnostic.span.map(|span| span.start)
                    == Some(source.find("main :: struct").required())
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_multiple_top_level_main_procs() {
    let source = r"
            main :: proc() i32 {
                return 1
            }

            main :: proc() i32 {
                return 2
            }
        ";

    let parsed = ysa_syntax::parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed
            .diagnostics
            .iter()
            .filter(|diag| matches!(&diag.kind, DiagnosticKind::TopLevelMainNotUnique))
            .count()
            >= 2,
        "{:?}",
        analyzed.diagnostics
    );
}
