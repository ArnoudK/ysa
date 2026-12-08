use ysa_diagnostics::{Diagnostic, Span};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TokenKind {
    Pub,
    Test,
    If,
    Comptime,
    Match,
    For,
    While,
    Defer,
    ErrDefer,
    Break,
    Continue,
    Not,
    And,
    Or,
    Try,
    Orelse,
    Catch,
    Proc,
    Struct,
    Tag,
    Error,
    Protocol,
    Opaque,
    Union,
    Give,
    Return,
    Mut,
    True,
    False,
    Ident,
    Builtin,
    String,
    Int(i64),
    Float(u64),
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Question,
    Bang,
    BangEqual,
    BangEqualDot,
    Colon,
    DoubleColon,
    ColonEqual,
    FatArrow,
    Pipe,
    DotDotLt,
    DotDotEqual,
    DotDot,
    Plus,
    PlusDot,
    PlusWrap,
    PlusSat,
    Star,
    StarDot,
    StarWrap,
    StarSat,
    Slash,
    SlashDot,
    Percent,
    PercentDot,
    Minus,
    MinusDot,
    MinusWrap,
    MinusSat,
    Comma,
    Dot,
    Caret,
    Less,
    LessDot,
    LessEqual,
    LessEqualDot,
    Greater,
    GreaterDot,
    GreaterEqual,
    GreaterEqualDot,
    EqualEqual,
    EqualEqualDot,
    Equal,
    BAnd,
    BOr,
    BXor,
    BShl,
    BShr,
    BRotL,
    BRotR,
    Newline,
    Invalid,
    Eof,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Token {
    pub(crate) kind: TokenKind,
    pub(crate) span: Span,
}

pub(crate) struct LexResult {
    pub(crate) tokens: Vec<Token>,
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) comments: Vec<Span>,
}

pub(crate) struct Lexer<'a> {
    input: &'a str,
    pos: usize,
    diagnostics: Vec<Diagnostic>,
    comments: Vec<Span>,
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(input: &'a str) -> Self {
        Self {
            input,
            pos: 0,
            diagnostics: Vec::new(),
            comments: Vec::new(),
        }
    }

    pub(crate) fn lex(mut self) -> LexResult {
        let mut tokens = Vec::new();
        while let Some(&byte) = self.input.as_bytes().get(self.pos) {
            match byte {
                b' ' | b'\t' | b'\r' => self.pos += 1,
                b';' => self.skip_comment(),
                b'@' => tokens.push(self.builtin_token()),
                b'"' => tokens.push(self.string_token()),
                b'0'..=b'9' => tokens.push(self.number_token()),
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => tokens.push(self.ident_token()),
                _ => tokens.push(self.punctuation_token()),
            }
        }

        tokens.push(Token {
            kind: TokenKind::Eof,
            span: Span::new(self.input.len(), self.input.len()),
        });

        LexResult {
            tokens,
            diagnostics: self.diagnostics,
            comments: self.comments,
        }
    }

    fn punctuation_token(&mut self) -> Token {
        let (kind, width) = match &self.input.as_bytes()[self.pos..] {
            [b'\n', ..] => (TokenKind::Newline, 1),
            [b'(', ..] => (TokenKind::LParen, 1),
            [b')', ..] => (TokenKind::RParen, 1),
            [b'{', ..] => (TokenKind::LBrace, 1),
            [b'}', ..] => (TokenKind::RBrace, 1),
            [b'[', ..] => (TokenKind::LBracket, 1),
            [b']', ..] => (TokenKind::RBracket, 1),
            [b'?', ..] => (TokenKind::Question, 1),
            [b'!', b'=', b'.', ..] => (TokenKind::BangEqualDot, 3),
            [b'!', b'=', ..] => (TokenKind::BangEqual, 2),
            [b'!', ..] => (TokenKind::Bang, 1),
            [b',', ..] => (TokenKind::Comma, 1),
            [b'<', b'=', b'.', ..] => (TokenKind::LessEqualDot, 3),
            [b'<', b'=', ..] => (TokenKind::LessEqual, 2),
            [b'<', b'.', ..] => (TokenKind::LessDot, 2),
            [b'<', ..] => (TokenKind::Less, 1),
            [b'>', b'=', b'.', ..] => (TokenKind::GreaterEqualDot, 3),
            [b'>', b'=', ..] => (TokenKind::GreaterEqual, 2),
            [b'>', b'.', ..] => (TokenKind::GreaterDot, 2),
            [b'>', ..] => (TokenKind::Greater, 1),
            [b'+', b'.', ..] => (TokenKind::PlusDot, 2),
            [b'+', b'%', ..] => (TokenKind::PlusWrap, 2),
            [b'+', b'|', ..] => (TokenKind::PlusSat, 2),
            [b'+', ..] => (TokenKind::Plus, 1),
            [b'*', b'.', ..] => (TokenKind::StarDot, 2),
            [b'*', b'%', ..] => (TokenKind::StarWrap, 2),
            [b'*', b'|', ..] => (TokenKind::StarSat, 2),
            [b'*', ..] => (TokenKind::Star, 1),
            [b'/', b'.', ..] => (TokenKind::SlashDot, 2),
            [b'/', ..] => (TokenKind::Slash, 1),
            [b'%', b'.', ..] => (TokenKind::PercentDot, 2),
            [b'%', ..] => (TokenKind::Percent, 1),
            [b'.', b'.', b'<', ..] => (TokenKind::DotDotLt, 3),
            [b'.', b'.', b'=', ..] => (TokenKind::DotDotEqual, 3),
            [b'.', b'.', ..] => (TokenKind::DotDot, 2),
            [b'.', ..] => (TokenKind::Dot, 1),
            [b'-', b'%', ..] => (TokenKind::MinusWrap, 2),
            [b'-', b'|', ..] => (TokenKind::MinusSat, 2),
            [b'-', b'.', ..] => (TokenKind::MinusDot, 2),
            [b'-', ..] => (TokenKind::Minus, 1),
            [b'^', ..] => (TokenKind::Caret, 1),
            [b'|', ..] => (TokenKind::Pipe, 1),
            [b'=', b'=', b'.', ..] => (TokenKind::EqualEqualDot, 3),
            [b'=', b'=', ..] => (TokenKind::EqualEqual, 2),
            [b'=', b'>', ..] => (TokenKind::FatArrow, 2),
            [b'=', ..] => (TokenKind::Equal, 1),
            [b':', b':', ..] => (TokenKind::DoubleColon, 2),
            [b':', b'=', ..] => (TokenKind::ColonEqual, 2),
            [b':', ..] => (TokenKind::Colon, 1),
            _ => return self.invalid_character_token(),
        };
        let start = self.pos;
        self.pos += width;
        Token {
            kind,
            span: Span::new(start, self.pos),
        }
    }

    /// Lexes one numeric literal. The token runs over every letter, digit, and
    /// `_` that follows, so `12abc` or `0x1G` is one invalid literal rather than
    /// a number followed by a name.
    fn number_token(&mut self) -> Token {
        let start = self.pos;
        self.skip_literal_word();
        let is_float = self.peek_byte(0) == Some(b'.')
            && self.peek_byte(1).is_some_and(|byte| byte.is_ascii_digit());
        if is_float {
            self.pos += 1;
            self.skip_literal_word();
        }
        let span = Span::new(start, self.pos);
        let literal = &self.input[start..self.pos];
        let kind = if is_float {
            float_literal(literal)
        } else {
            int_literal(literal)
        };
        match kind {
            Ok(kind) => Token { kind, span },
            Err(message) => {
                self.diagnostics
                    .push(Diagnostic::parse_error(message, Some(span)));
                Token {
                    kind: TokenKind::Invalid,
                    span,
                }
            }
        }
    }

    fn skip_literal_word(&mut self) {
        while self
            .peek_byte(0)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            self.pos += 1;
        }
    }

    fn builtin_token(&mut self) -> Token {
        let start = self.pos;
        self.pos += 1;
        while self
            .peek_byte(0)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            self.pos += 1;
        }
        Token {
            kind: TokenKind::Builtin,
            span: Span::new(start, self.pos),
        }
    }

    fn string_token(&mut self) -> Token {
        let start = self.pos;
        self.pos += 1;
        let mut escaped = false;
        while let Some(ch) = self.peek() {
            if ch == '\n' || ch == '\r' {
                break;
            }
            self.pos += ch.len_utf8();
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '"' {
                return Token {
                    kind: TokenKind::String,
                    span: Span::new(start, self.pos),
                };
            }
        }
        self.diagnostics.push(Diagnostic::parse_error(
            "unterminated string literal",
            Some(Span::new(start, self.pos)),
        ));
        Token {
            kind: TokenKind::Invalid,
            span: Span::new(start, self.pos),
        }
    }

    fn ident_token(&mut self) -> Token {
        let start = self.pos;
        while self
            .peek_byte(0)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            self.pos += 1;
        }
        let kind = match &self.input[start..self.pos] {
            "pub" => TokenKind::Pub,
            "test" => TokenKind::Test,
            "if" => TokenKind::If,
            "proc" => TokenKind::Proc,
            "comptime" => TokenKind::Comptime,
            "match" => TokenKind::Match,
            "for" => TokenKind::For,
            "while" => TokenKind::While,
            "defer" => TokenKind::Defer,
            "errdefer" => TokenKind::ErrDefer,
            "break" => TokenKind::Break,
            "continue" => TokenKind::Continue,
            "try" => TokenKind::Try,
            "orelse" => TokenKind::Orelse,
            "catch" => TokenKind::Catch,
            "struct" => TokenKind::Struct,
            "tag" => TokenKind::Tag,
            "error" => TokenKind::Error,
            "protocol" => TokenKind::Protocol,
            "opaque" => TokenKind::Opaque,
            "union" => TokenKind::Union,
            "give" => TokenKind::Give,
            "return" => TokenKind::Return,
            "mut" => TokenKind::Mut,
            "not" => TokenKind::Not,
            "and" => TokenKind::And,
            "or" => TokenKind::Or,
            "true" => TokenKind::True,
            "false" => TokenKind::False,
            "bAnd" => TokenKind::BAnd,
            "bOr" => TokenKind::BOr,
            "bXor" => TokenKind::BXor,
            "bShl" => TokenKind::BShl,
            "bShr" => TokenKind::BShr,
            "bRotL" => TokenKind::BRotL,
            "bRotR" => TokenKind::BRotR,
            _ => TokenKind::Ident,
        };
        Token {
            kind,
            span: Span::new(start, self.pos),
        }
    }

    fn skip_comment(&mut self) {
        let start = self.pos;
        self.pos += self.input[self.pos..]
            .find('\n')
            .unwrap_or(self.input.len() - self.pos);
        self.comments.push(Span::new(start, self.pos));
    }

    fn invalid_character_token(&mut self) -> Token {
        let start = self.pos;
        let Some(ch) = self.peek() else {
            return Token {
                kind: TokenKind::Eof,
                span: Span::new(start, start),
            };
        };
        self.pos += ch.len_utf8();
        let span = Span::new(start, self.pos);
        self.diagnostics.push(Diagnostic::parse_error(
            format!("invalid character `{ch}`"),
            Some(span),
        ));
        Token {
            kind: TokenKind::Invalid,
            span,
        }
    }

    fn peek(&self) -> Option<char> {
        self.input.get(self.pos..)?.chars().next()
    }

    fn peek_byte(&self, offset: usize) -> Option<u8> {
        self.input.as_bytes().get(self.pos + offset).copied()
    }
}

/// Parses an integer literal: decimal, or `0x`, `0o`, or `0b` followed by
/// digits of that base. `_` may separate two digits.
fn int_literal(literal: &str) -> Result<TokenKind, String> {
    let (radix, digits, base) = match literal.get(..2) {
        Some("0x") => (16, &literal[2..], "hexadecimal"),
        Some("0o") => (8, &literal[2..], "octal"),
        Some("0b") => (2, &literal[2..], "binary"),
        Some(prefix @ ("0X" | "0O" | "0B")) => {
            return Err(format!(
                "integer literal `{literal}` has an uppercase base prefix; write `{}`",
                prefix.to_ascii_lowercase()
            ));
        }
        _ => (10, literal, "decimal"),
    };
    if digits.is_empty() {
        return Err(format!(
            "integer literal `{literal}` needs at least one {base} digit after its prefix"
        ));
    }
    let digits = literal_digits(literal, digits, radix, base)?;
    i64::from_str_radix(&digits, radix)
        .map(TokenKind::Int)
        .map_err(|_| {
            format!(
                "integer literal `{literal}` is larger than {}, the largest integer literal",
                i64::MAX
            )
        })
}

/// Parses a decimal float literal of the form `digits.digits`.
fn float_literal(literal: &str) -> Result<TokenKind, String> {
    let Some((whole, fraction)) = literal.split_once('.') else {
        unreachable!("float literals contain a `.` by construction");
    };
    if whole.len() > 1 && whole.as_bytes()[0] == b'0' && whole.as_bytes()[1].is_ascii_alphabetic() {
        return Err(format!(
            "float literal `{literal}` must be decimal; a base prefix only applies to integers"
        ));
    }
    let whole = literal_digits(literal, whole, 10, "decimal")?;
    let fraction = literal_digits(literal, fraction, 10, "decimal")?;
    let value: f64 = format!("{whole}.{fraction}")
        .parse()
        .map_err(|_| format!("invalid float literal `{literal}`"))?;
    if !value.is_finite() {
        return Err(format!(
            "float literal `{literal}` is outside the finite f64 range"
        ));
    }
    Ok(TokenKind::Float(value.to_bits()))
}

/// Returns `digits` without its `_` separators after checking that every
/// character is a digit of `radix` and every separator sits between two digits.
fn literal_digits(literal: &str, digits: &str, radix: u32, base: &str) -> Result<String, String> {
    let mut cleaned = String::with_capacity(digits.len());
    let mut previous_was_digit = false;
    for character in digits.chars() {
        if character == '_' {
            if !previous_was_digit {
                return Err(format!(
                    "digit separator `_` in `{literal}` must sit between two digits"
                ));
            }
            previous_was_digit = false;
            continue;
        }
        if !character.is_digit(radix) {
            return Err(format!(
                "`{character}` is not a {base} digit in the literal `{literal}`"
            ));
        }
        cleaned.push(character);
        previous_was_digit = true;
    }
    if !previous_was_digit {
        return Err(format!(
            "digit separator `_` in `{literal}` must sit between two digits"
        ));
    }
    Ok(cleaned)
}

#[cfg(test)]
mod tests;
