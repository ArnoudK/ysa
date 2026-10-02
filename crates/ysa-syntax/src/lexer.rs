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
}

pub(crate) struct Lexer<'a> {
    input: &'a str,
    pos: usize,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(input: &'a str) -> Self {
        Self {
            input,
            pos: 0,
            diagnostics: Vec::new(),
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "single-pass token dispatch keeps every consumed byte and token boundary explicit"
    )]
    pub(crate) fn lex(mut self) -> LexResult {
        let mut tokens = Vec::new();

        while let Some(ch) = self.peek() {
            match ch {
                ' ' | '\t' | '\r' => {
                    self.pos += 1;
                }
                '\n' => {
                    let start = self.pos;
                    self.pos += 1;
                    tokens.push(Token {
                        kind: TokenKind::Newline,
                        span: Span::new(start, self.pos),
                    });
                }
                ';' => self.skip_comment(),
                '(' => tokens.push(self.simple_token(TokenKind::LParen)),
                ')' => tokens.push(self.simple_token(TokenKind::RParen)),
                '{' => tokens.push(self.simple_token(TokenKind::LBrace)),
                '}' => tokens.push(self.simple_token(TokenKind::RBrace)),
                '[' => tokens.push(self.simple_token(TokenKind::LBracket)),
                ']' => tokens.push(self.simple_token(TokenKind::RBracket)),
                '?' => tokens.push(self.simple_token(TokenKind::Question)),
                '!' => tokens.push(self.simple_token(TokenKind::Bang)),
                ',' => tokens.push(self.simple_token(TokenKind::Comma)),
                '<' if self.peek_next() == Some('=') && self.peek_n(2) == Some('.') => {
                    let start = self.pos;
                    self.pos += 3;
                    tokens.push(Token {
                        kind: TokenKind::LessEqualDot,
                        span: Span::new(start, self.pos),
                    });
                }
                '<' if self.peek_next() == Some('=') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::LessEqual,
                        span: Span::new(start, self.pos),
                    });
                }
                '<' if self.peek_next() == Some('.') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::LessDot,
                        span: Span::new(start, self.pos),
                    });
                }
                '<' => tokens.push(self.simple_token(TokenKind::Less)),
                '>' if self.peek_next() == Some('=') && self.peek_n(2) == Some('.') => {
                    let start = self.pos;
                    self.pos += 3;
                    tokens.push(Token {
                        kind: TokenKind::GreaterEqualDot,
                        span: Span::new(start, self.pos),
                    });
                }
                '>' if self.peek_next() == Some('=') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::GreaterEqual,
                        span: Span::new(start, self.pos),
                    });
                }
                '>' if self.peek_next() == Some('.') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::GreaterDot,
                        span: Span::new(start, self.pos),
                    });
                }
                '>' => tokens.push(self.simple_token(TokenKind::Greater)),
                '+' if self.peek_next() == Some('.') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::PlusDot,
                        span: Span::new(start, self.pos),
                    });
                }
                '+' if self.peek_next() == Some('%') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::PlusWrap,
                        span: Span::new(start, self.pos),
                    });
                }
                '+' if self.peek_next() == Some('|') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::PlusSat,
                        span: Span::new(start, self.pos),
                    });
                }
                '+' => tokens.push(self.simple_token(TokenKind::Plus)),
                '*' if self.peek_next() == Some('.') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::StarDot,
                        span: Span::new(start, self.pos),
                    });
                }
                '*' if self.peek_next() == Some('%') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::StarWrap,
                        span: Span::new(start, self.pos),
                    });
                }
                '*' if self.peek_next() == Some('|') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::StarSat,
                        span: Span::new(start, self.pos),
                    });
                }
                '*' => tokens.push(self.simple_token(TokenKind::Star)),
                '/' if self.peek_next() == Some('.') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::SlashDot,
                        span: Span::new(start, self.pos),
                    });
                }
                '/' => tokens.push(self.simple_token(TokenKind::Slash)),
                '%' if self.peek_next() == Some('.') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::PercentDot,
                        span: Span::new(start, self.pos),
                    });
                }
                '%' => tokens.push(self.simple_token(TokenKind::Percent)),
                '.' if self.peek_next() == Some('.') && self.peek_n(2) == Some('<') => {
                    let start = self.pos;
                    self.pos += 3;
                    tokens.push(Token {
                        kind: TokenKind::DotDotLt,
                        span: Span::new(start, self.pos),
                    });
                }
                '.' if self.peek_next() == Some('.') && self.peek_n(2) == Some('=') => {
                    let start = self.pos;
                    self.pos += 3;
                    tokens.push(Token {
                        kind: TokenKind::DotDotEqual,
                        span: Span::new(start, self.pos),
                    });
                }
                '.' if self.peek_next() == Some('.') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::DotDot,
                        span: Span::new(start, self.pos),
                    });
                }
                '.' => tokens.push(self.simple_token(TokenKind::Dot)),
                '-' if self.peek_next() == Some('%') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::MinusWrap,
                        span: Span::new(start, self.pos),
                    });
                }
                '-' if self.peek_next() == Some('|') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::MinusSat,
                        span: Span::new(start, self.pos),
                    });
                }
                '-' if self.peek_next() == Some('.') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::MinusDot,
                        span: Span::new(start, self.pos),
                    });
                }
                '-' => tokens.push(self.simple_token(TokenKind::Minus)),
                '^' => tokens.push(self.simple_token(TokenKind::Caret)),
                '|' => tokens.push(self.simple_token(TokenKind::Pipe)),
                '=' if self.peek_next() == Some('=') && self.peek_n(2) == Some('.') => {
                    let start = self.pos;
                    self.pos += 3;
                    tokens.push(Token {
                        kind: TokenKind::EqualEqualDot,
                        span: Span::new(start, self.pos),
                    });
                }
                '=' if self.peek_next() == Some('=') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::EqualEqual,
                        span: Span::new(start, self.pos),
                    });
                }
                '=' if self.peek_next() == Some('>') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::FatArrow,
                        span: Span::new(start, self.pos),
                    });
                }
                '=' => tokens.push(self.simple_token(TokenKind::Equal)),
                ':' if self.peek_next() == Some(':') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::DoubleColon,
                        span: Span::new(start, self.pos),
                    });
                }
                ':' if self.peek_next() == Some('=') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::ColonEqual,
                        span: Span::new(start, self.pos),
                    });
                }
                ':' => tokens.push(self.simple_token(TokenKind::Colon)),
                '@' => tokens.push(self.builtin_token()),
                '"' => tokens.push(self.string_token()),
                '0'..='9' => tokens.push(self.number_token()),
                'a'..='z' | 'A'..='Z' | '_' => tokens.push(self.ident_token()),
                _ => tokens.push(self.invalid_character_token()),
            }
        }

        tokens.push(Token {
            kind: TokenKind::Eof,
            span: Span::new(self.input.len(), self.input.len()),
        });

        LexResult {
            tokens,
            diagnostics: self.diagnostics,
        }
    }

    fn simple_token(&mut self, kind: TokenKind) -> Token {
        let start = self.pos;
        self.pos += 1;
        Token {
            kind,
            span: Span::new(start, self.pos),
        }
    }

    fn number_token(&mut self) -> Token {
        let start = self.pos;
        while matches!(self.peek(), Some(ch) if ch.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.peek() == Some('.') && self.peek_next().is_some_and(|next| next.is_ascii_digit()) {
            self.pos += 1;
            while matches!(self.peek(), Some(ch) if ch.is_ascii_digit()) {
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
        while matches!(self.peek(), Some(ch) if ch.is_ascii_alphanumeric() || ch == '_') {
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
        while matches!(self.peek(), Some(ch) if ch.is_ascii_alphanumeric() || ch == '_') {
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
        while let Some(ch) = self.peek() {
            if ch == '\n' {
                break;
            }
            self.pos += ch.len_utf8();
        }
    }

    fn invalid_character_token(&mut self) -> Token {
        let start = self.pos;
        let Some(ch) = self.peek() else {
            return Token {
                kind: TokenKind::Eof,
                span: Span::new(start, start),
            };
        };
        self.pos += 1;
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

    fn peek_next(&self) -> Option<char> {
        self.peek_n(1)
    }

    fn peek_n(&self, offset: usize) -> Option<char> {
        self.input.get(self.pos..)?.chars().nth(offset)
    }
}
