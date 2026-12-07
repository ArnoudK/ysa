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

    fn number_token(&mut self) -> Token {
        let start = self.pos;
        while self.peek_byte(0).is_some_and(|byte| byte.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.peek_byte(0) == Some(b'.')
            && self.peek_byte(1).is_some_and(|byte| byte.is_ascii_digit())
        {
            self.pos += 1;
            while self.peek_byte(0).is_some_and(|byte| byte.is_ascii_digit()) {
                self.pos += 1;
            }
            let literal = &self.input[start..self.pos];
            let Ok(value) = literal.parse::<f64>() else {
                self.diagnostics.push(Diagnostic::parse_error(
                    format!("invalid float literal `{literal}`"),
                    Some(Span::new(start, self.pos)),
                ));
                return Token {
                    kind: TokenKind::Invalid,
                    span: Span::new(start, self.pos),
                };
            };
            if !value.is_finite() {
                self.diagnostics.push(Diagnostic::parse_error(
                    "float literal is outside the finite f64 range",
                    Some(Span::new(start, self.pos)),
                ));
                return Token {
                    kind: TokenKind::Invalid,
                    span: Span::new(start, self.pos),
                };
            }
            return Token {
                kind: TokenKind::Float(value.to_bits()),
                span: Span::new(start, self.pos),
            };
        }
        let literal = &self.input[start..self.pos];
        let Ok(value) = literal.parse() else {
            self.diagnostics.push(Diagnostic::parse_error(
                format!("invalid integer literal `{literal}`"),
                Some(Span::new(start, self.pos)),
            ));
            return Token {
                kind: TokenKind::Invalid,
                span: Span::new(start, self.pos),
            };
        };
        Token {
            kind: TokenKind::Int(value),
            span: Span::new(start, self.pos),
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

#[cfg(test)]
mod tests;
