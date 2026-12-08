use super::helpers::*;
use crate::*;

fn tag_errors(source: &str) -> Vec<(String, String)> {
    let analyzed = analyze(&parse(source).module);
    analyzed
        .diagnostics
        .iter()
        .filter(|diagnostic| matches!(diagnostic.kind, DiagnosticKind::InvalidTag { .. }))
        .map(|diagnostic| {
            let span = diagnostic.span.required();
            (
                diagnostic.message.clone(),
                source[span.start..span.end].to_string(),
            )
        })
        .collect()
}

#[test]
fn represented_tags_accept_payloadless_variants() {
    let analyzed = analyze(
        &parse(
            r"
            Style :: tag(u8) { body, muted, title }
            title :: proc() Style {
                return Style.title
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
fn tag_representations_must_be_unsigned_integers() {
    assert_eq!(
        tag_errors("Style :: tag(i32) { body }"),
        [(
            "tag `Style` must be represented by `u8`, `u16`, `u32`, or `u64`".to_string(),
            "Style".to_string()
        )]
    );
}

#[test]
fn represented_tag_variants_must_be_payloadless() {
    assert_eq!(
        tag_errors("Shape :: tag(u32) { empty, circle: f32 }"),
        [(
            "variant `circle` carries a payload, but tag `Shape` declares a representation; its variants must be payloadless"
                .to_string(),
            "circle".to_string()
        )]
    );
}

#[test]
fn represented_tags_must_fit_their_variants() {
    let variants = (0..257)
        .map(|index| format!("v{index}"))
        .collect::<Vec<_>>()
        .join(", ");
    assert_eq!(
        tag_errors(&format!("Wide :: tag(u8) {{ {variants} }}")),
        [(
            "tag `Wide` declares 257 variants, more than `u8` can number".to_string(),
            "Wide".to_string()
        )]
    );
}
