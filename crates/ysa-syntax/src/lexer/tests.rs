use super::{Lexer, TokenKind};
use ysa_diagnostics::Span;

#[test]
fn punctuation_uses_the_longest_prefix_and_preserves_spans() {
    let cases = [
        ("\n", TokenKind::Newline),
        ("(", TokenKind::LParen),
        (")", TokenKind::RParen),
        ("{", TokenKind::LBrace),
        ("}", TokenKind::RBrace),
        ("[", TokenKind::LBracket),
        ("]", TokenKind::RBracket),
        ("?", TokenKind::Question),
        ("!", TokenKind::Bang),
        (",", TokenKind::Comma),
        ("<=.", TokenKind::LessEqualDot),
        ("<=", TokenKind::LessEqual),
        ("<.", TokenKind::LessDot),
        ("<", TokenKind::Less),
        (">=.", TokenKind::GreaterEqualDot),
        (">=", TokenKind::GreaterEqual),
        (">.", TokenKind::GreaterDot),
        (">", TokenKind::Greater),
        ("+.", TokenKind::PlusDot),
        ("+%", TokenKind::PlusWrap),
        ("+|", TokenKind::PlusSat),
        ("+", TokenKind::Plus),
        ("*.", TokenKind::StarDot),
        ("*%", TokenKind::StarWrap),
        ("*|", TokenKind::StarSat),
        ("*", TokenKind::Star),
        ("/.", TokenKind::SlashDot),
        ("/", TokenKind::Slash),
        ("%.", TokenKind::PercentDot),
        ("%", TokenKind::Percent),
        ("..<", TokenKind::DotDotLt),
        ("..=", TokenKind::DotDotEqual),
        ("..", TokenKind::DotDot),
        (".", TokenKind::Dot),
        ("-%", TokenKind::MinusWrap),
        ("-|", TokenKind::MinusSat),
        ("-.", TokenKind::MinusDot),
        ("-", TokenKind::Minus),
        ("^", TokenKind::Caret),
        ("|", TokenKind::Pipe),
        ("==.", TokenKind::EqualEqualDot),
        ("==", TokenKind::EqualEqual),
        ("=>", TokenKind::FatArrow),
        ("=", TokenKind::Equal),
        ("::", TokenKind::DoubleColon),
        (":=", TokenKind::ColonEqual),
        (":", TokenKind::Colon),
    ];
    for (source, kind) in cases {
        for suffix in ["", "name"] {
            let text = format!("{source}{suffix}");
            let result = Lexer::new(&text).lex();
            assert!(result.diagnostics.is_empty());
            assert_eq!(result.tokens[0].kind, kind, "{text:?}");
            assert_eq!(result.tokens[0].span, Span::new(0, source.len()));
            if !suffix.is_empty() {
                assert_eq!(result.tokens[1].kind, TokenKind::Ident);
                assert_eq!(result.tokens[1].span, Span::new(source.len(), text.len()));
            }
        }
    }
}

#[test]
fn invalid_unicode_consumes_one_character_and_continues_lexing() {
    let result = Lexer::new("é🙂 main").lex();
    assert_eq!(result.diagnostics.len(), 2);
    assert_eq!(result.diagnostics[0].span, Some(Span::new(0, 2)));
    assert_eq!(result.diagnostics[1].span, Some(Span::new(2, 6)));
    assert_eq!(result.tokens[2].kind, TokenKind::Ident);
    assert_eq!(result.tokens[2].span, Span::new(7, 11));
    assert_eq!(result.tokens[3].kind, TokenKind::Eof);
}

#[test]
fn comments_strings_and_numeric_ranges_keep_utf8_and_token_boundaries() {
    let text = "; é🙂\n\"é🙂\" 1.5 1..<2 @sizeOf";
    let result = Lexer::new(text).lex();
    assert!(result.diagnostics.is_empty());
    let kinds: Vec<_> = result.tokens.iter().map(|token| &token.kind).collect();
    assert_eq!(
        kinds,
        vec![
            &TokenKind::Newline,
            &TokenKind::String,
            &TokenKind::Float(1.5_f64.to_bits()),
            &TokenKind::Int(1),
            &TokenKind::DotDotLt,
            &TokenKind::Int(2),
            &TokenKind::Builtin,
            &TokenKind::Eof,
        ]
    );
    for token in &result.tokens {
        assert!(text.get(token.span.start..token.span.end).is_some());
    }
}
