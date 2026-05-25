use ysa_diagnostics::{Diagnostic, Span};

pub type Note = Vec<String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleSyntax {
    pub package: Option<String>,
    pub items: Vec<ItemSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemSyntax {
    Directive(DirectiveSyntax),
    Struct(StructSyntax),
    Tag(TagSyntax),
    Error(ErrorSyntax),
    Protocol(ProtocolSyntax),
    Const(ConstSyntax),
    Proc(ProcSyntax),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectiveSyntax {
    pub expr: ExprSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StructMemberSyntax {
    Field(FieldSyntax),
    Item(ItemSyntax),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructSyntax {
    pub name: String,
    pub name_span: Span,
    pub note: Option<Note>,
    pub members: Vec<StructMemberSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagSyntax {
    pub name: String,
    pub name_span: Span,
    pub note: Option<Note>,
    pub variants: Vec<FieldSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorSyntax {
    pub name: String,
    pub name_span: Span,
    pub note: Option<Note>,
    pub variants: Vec<NameExprSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtocolSyntax {
    pub name: String,
    pub name_span: Span,
    pub note: Option<Note>,
    pub methods: Vec<ProcSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldSyntax {
    pub name: String,
    pub name_span: Span,
    pub mutable: bool,
    pub ty: TypeSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcSyntax {
    pub name: String,
    pub name_span: Span,
    pub note: Option<Note>,
    pub comptime: bool,
    pub params: Vec<ParamSyntax>,
    pub params_trailing_comma: bool,
    pub return_type: Option<TypeSyntax>,
    pub body: BlockSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstSyntax {
    pub name: String,
    pub name_span: Span,
    pub note: Option<Note>,
    pub value: ExprSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamSyntax {
    pub mutable: bool,
    pub name: String,
    pub name_span: Span,
    pub ty: TypeSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockSyntax {
    pub statements: Vec<StmtSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StmtSyntax {
    Binding(BindingSyntax),
    Assign(AssignSyntax),
    Match(MatchSyntax),
    For(ForSyntax),
    While(WhileSyntax),
    Defer(BlockSyntax),
    Break(Span),
    Continue(Span),
    Give(ExprSyntax),
    Return(Option<ExprSyntax>),
    Expr(ExprSyntax),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingSyntax {
    pub reassignable: bool,
    pub mutable: bool,
    pub name: String,
    pub name_span: Span,
    pub note: Option<Note>,
    pub ty: Option<TypeSyntax>,
    pub value: ExprSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssignSyntax {
    pub target: PlaceSyntax,
    pub value: ExprSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchSyntax {
    pub value: ExprSyntax,
    pub arms: Vec<MatchArmSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhileSyntax {
    pub condition: ExprSyntax,
    pub body: BlockSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForSyntax {
    pub source: ForSourceSyntax,
    pub bindings: Vec<ForBindingSyntax>,
    pub body: BlockSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForSourceSyntax {
    Expr(ExprSyntax),
    Range {
        start: ExprSyntax,
        end: ExprSyntax,
        inclusive: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForBindingSyntax {
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchArmSyntax {
    pub pattern: MatchPatternSyntax,
    pub block: BlockSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatchPatternSyntax {
    Wildcard(Span),
    Int(i64, Span),
    Bool(bool, Span),
    String(String, Span),
    TagVariant {
        name: String,
        binding: Option<OptionPatternBindingSyntax>,
        span: Span,
    },
    OptionNone(Span),
    OptionSome {
        binding: OptionPatternBindingSyntax,
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionPatternBindingSyntax {
    Wildcard(Span),
    Name(String, Span),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceSyntax {
    pub root: String,
    pub root_span: Span,
    pub projections: Vec<PlaceProjectionSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceProjectionSyntax {
    Deref(Span),
    Field(String, Span),
    Index(ExprSyntax, Span),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructValueFieldSyntax {
    pub name: String,
    pub name_span: Span,
    pub value: ExprSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExprSyntax {
    Int(i64, Span),
    Float(u64, Span),
    Bool(bool, Span),
    String(String, Span),
    ArrayValue(Vec<ExprSyntax>, Span),
    StructType(Vec<StructMemberSyntax>, Span),
    StructValue(TypeSyntax, Vec<StructValueFieldSyntax>, Span),
    Type(TypeSyntax),
    Name(NameExprSyntax),
    InferredMember(NameExprSyntax),
    Builtin(BuiltinExprSyntax),
    AddressOf(Box<ExprSyntax>, Span),
    Deref(Box<ExprSyntax>, Span),
    Field(Box<ExprSyntax>, NameExprSyntax),
    Index(Box<ExprSyntax>, Box<ExprSyntax>, Span),
    SliceRange {
        base: Box<ExprSyntax>,
        start: Box<ExprSyntax>,
        end: Option<Box<ExprSyntax>>,
        span: Span,
    },
    TagValue(Box<ExprSyntax>, Option<Box<ExprSyntax>>, Span),
    Call(Box<ExprSyntax>, Vec<ExprSyntax>),
    Not(Box<ExprSyntax>, Span),
    Try(Box<ExprSyntax>, Span),
    OrElse(Box<ExprSyntax>, Box<ExprSyntax>, Span),
    Catch {
        expr: Box<ExprSyntax>,
        binding: Option<OptionPatternBindingSyntax>,
        block: BlockSyntax,
        span: Span,
    },
    Neg(Box<ExprSyntax>, Span),
    Binary(Box<ExprSyntax>, BinaryOpSyntax, Box<ExprSyntax>, Span),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOpSyntax {
    Eq,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    FloatAdd,
    FloatSub,
    FloatMul,
    FloatDiv,
    FloatRem,
    FloatEq,
    FloatLt,
    FloatLe,
    FloatGt,
    FloatGe,
    AddWrap,
    SubWrap,
    MulWrap,
    BitAnd,
    BitOr,
    BitXor,
    BitShl,
    BitShr,
    BitRotL,
    BitRotR,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameExprSyntax {
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltinExprSyntax {
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeSyntax {
    Named {
        name: String,
        span: Span,
    },
    Path {
        segments: Vec<NameExprSyntax>,
        span: Span,
    },
    Call {
        callee: Vec<NameExprSyntax>,
        callee_span: Span,
        args: Vec<ExprSyntax>,
        span: Span,
    },
    BuiltinCall {
        builtin: BuiltinExprSyntax,
        args: Vec<ExprSyntax>,
        span: Span,
    },
    Slice {
        span: Span,
        allocator: Option<Box<ExprSyntax>>,
        zero_terminated: bool,
        mutable: bool,
        element: Box<TypeSyntax>,
    },
    UnknownArray {
        span: Span,
        allocator: Option<Box<ExprSyntax>>,
        zero_terminated: bool,
        mutable: bool,
        element: Box<TypeSyntax>,
    },
    FixedArray {
        span: Span,
        len: u64,
        element: Box<TypeSyntax>,
    },
    Option {
        span: Span,
        inner: Box<TypeSyntax>,
    },
    ErrorUnion {
        span: Span,
        error: Box<TypeSyntax>,
        payload: Box<TypeSyntax>,
    },
    Pointer {
        span: Span,
        allocator: Option<Box<ExprSyntax>>,
        mutable: bool,
        pointee: Box<TypeSyntax>,
    },
    Proc {
        span: Span,
        params: Vec<ParamSyntax>,
        params_trailing_comma: bool,
        return_type: Option<Box<TypeSyntax>>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseResult {
    pub module: ModuleSyntax,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn parse(text: &str) -> ParseResult {
    let tokens = Lexer::new(text).lex();
    let mut result = Parser::new(tokens).parse_module();
    annotate_notes(text, &mut result.module);
    result
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TokenKind {
    Comptime,
    Match,
    For,
    While,
    Defer,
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
    Give,
    Return,
    Mut,
    True,
    False,
    Ident(String),
    Builtin(String),
    String(String),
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
    Star,
    StarDot,
    StarWrap,
    Slash,
    SlashDot,
    Percent,
    PercentDot,
    Minus,
    MinusDot,
    MinusWrap,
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
    Eof,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Token {
    kind: TokenKind,
    span: Span,
}

struct Lexer<'a> {
    input: &'a str,
    chars: Vec<char>,
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input,
            chars: input.chars().collect(),
            pos: 0,
        }
    }

    fn lex(mut self) -> Vec<Token> {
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
                '<' if self.peek_next() == Some('=')
                    && self.chars.get(self.pos + 2) == Some(&'.') =>
                {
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
                '>' if self.peek_next() == Some('=')
                    && self.chars.get(self.pos + 2) == Some(&'.') =>
                {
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
                '.' if self.peek_next() == Some('.')
                    && self.chars.get(self.pos + 2) == Some(&'<') =>
                {
                    let start = self.pos;
                    self.pos += 3;
                    tokens.push(Token {
                        kind: TokenKind::DotDotLt,
                        span: Span::new(start, self.pos),
                    });
                }
                '.' if self.peek_next() == Some('.')
                    && self.chars.get(self.pos + 2) == Some(&'=') =>
                {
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
                '=' if self.peek_next() == Some('=')
                    && self.chars.get(self.pos + 2) == Some(&'.') =>
                {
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
                _ => {
                    self.pos += 1;
                }
            }
        }

        tokens.push(Token {
            kind: TokenKind::Eof,
            span: Span::new(self.input.len(), self.input.len()),
        });

        tokens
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
            let value = self.input[start..self.pos]
                .parse::<f64>()
                .unwrap_or_default();
            return Token {
                kind: TokenKind::Float(value.to_bits()),
                span: Span::new(start, self.pos),
            };
        }
        let value = self.input[start..self.pos].parse().unwrap_or_default();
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
            kind: TokenKind::Builtin(self.input[start + 1..self.pos].to_string()),
            span: Span::new(start, self.pos),
        }
    }

    fn string_token(&mut self) -> Token {
        let start = self.pos;
        self.pos += 1;
        while let Some(ch) = self.peek() {
            self.pos += 1;
            if ch == '"' {
                break;
            }
        }
        let end = self.pos.saturating_sub(1);
        Token {
            kind: TokenKind::String(self.input[start + 1..end].to_string()),
            span: Span::new(start, self.pos),
        }
    }

    fn ident_token(&mut self) -> Token {
        let start = self.pos;
        while matches!(self.peek(), Some(ch) if ch.is_ascii_alphanumeric() || ch == '_') {
            self.pos += 1;
        }
        let kind = match &self.input[start..self.pos] {
            "proc" => TokenKind::Proc,
            "comptime" => TokenKind::Comptime,
            "match" => TokenKind::Match,
            "for" => TokenKind::For,
            "while" => TokenKind::While,
            "defer" => TokenKind::Defer,
            "break" => TokenKind::Break,
            "continue" => TokenKind::Continue,
            "try" => TokenKind::Try,
            "orelse" => TokenKind::Orelse,
            "catch" => TokenKind::Catch,
            "struct" => TokenKind::Struct,
            "tag" => TokenKind::Tag,
            "error" => TokenKind::Error,
            "protocol" => TokenKind::Protocol,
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
            other => TokenKind::Ident(other.to_string()),
        };
        Token {
            kind,
            span: Span::new(start, self.pos),
        }
    }

    fn skip_comment(&mut self) {
        while let Some(ch) = self.peek() {
            self.pos += 1;
            if ch == '\n' {
                self.pos -= 1;
                break;
            }
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<char> {
        self.chars.get(self.pos + 1).copied()
    }
}

struct Parser {
    tokens: Vec<Token>,
    index: usize,
    diagnostics: Vec<Diagnostic>,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            index: 0,
            diagnostics: Vec::new(),
        }
    }

    fn parse_module(mut self) -> ParseResult {
        let mut items = Vec::new();
        self.skip_newlines();

        while !self.at(&TokenKind::Eof) {
            match self.parse_item() {
                Some(item) => items.push(item),
                None => self.synchronize_item(),
            }
            self.skip_newlines();
        }

        ParseResult {
            module: ModuleSyntax {
                package: None,
                items,
            },
            diagnostics: self.diagnostics,
        }
    }

    fn parse_item(&mut self) -> Option<ItemSyntax> {
        if matches!(self.current_kind(), TokenKind::Builtin(_)) {
            let expr = self.parse_expr()?;
            return Some(ItemSyntax::Directive(DirectiveSyntax { expr }));
        }
        let (name, name_span) = self.expect_ident_with_span("expected item name")?;
        self.expect(TokenKind::DoubleColon, "expected `::` after item name");
        let comptime = if self.at(&TokenKind::Comptime) {
            self.bump();
            true
        } else {
            false
        };
        match self.current_kind() {
            TokenKind::Struct if !comptime => {
                Some(ItemSyntax::Struct(self.parse_struct(name, name_span)))
            }
            TokenKind::Tag if !comptime => Some(ItemSyntax::Tag(self.parse_tag(name, name_span))),
            TokenKind::Error if !comptime => {
                Some(ItemSyntax::Error(self.parse_error(name, name_span)))
            }
            TokenKind::Protocol if !comptime => {
                Some(ItemSyntax::Protocol(self.parse_protocol(name, name_span)))
            }
            TokenKind::Struct => {
                self.error_here("`comptime` is only allowed before `proc`");
                None
            }
            TokenKind::Tag => {
                self.error_here("`comptime` is only allowed before `proc`");
                None
            }
            TokenKind::Error => {
                self.error_here("`comptime` is only allowed before `proc`");
                None
            }
            TokenKind::Protocol => {
                self.error_here("`comptime` is only allowed before `proc`");
                None
            }
            TokenKind::Proc => Some(ItemSyntax::Proc(self.parse_proc(name, name_span, comptime))),
            _ if !comptime => Some(ItemSyntax::Const(self.parse_const(name, name_span)?)),
            _ => {
                self.error_here(
                    "expected `struct`, `tag`, `error`, `protocol`, `proc`, or a comptime value after `::`",
                );
                None
            }
        }
    }

    fn parse_const(&mut self, name: String, name_span: Span) -> Option<ConstSyntax> {
        let value = self.parse_expr()?;
        Some(ConstSyntax {
            name,
            name_span,
            note: None,
            value,
        })
    }

    fn parse_struct(&mut self, name: String, name_span: Span) -> StructSyntax {
        self.bump();
        self.expect(TokenKind::LBrace, "expected `{` after `struct`");
        self.skip_newlines();

        let mut members = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            self.skip_newlines();
            if self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof) {
                break;
            }
            let Some((member_name, member_name_span)) =
                self.expect_ident_with_span("expected member name")
            else {
                self.synchronize_brace();
                break;
            };

            match self.current_kind() {
                TokenKind::Colon => {
                    self.bump();
                    let mutable = if self.at(&TokenKind::Mut) {
                        self.bump();
                        true
                    } else {
                        true
                    };
                    let ty = self.parse_type();
                    members.push(StructMemberSyntax::Field(FieldSyntax {
                        name: member_name,
                        name_span: member_name_span,
                        mutable,
                        ty,
                    }));
                    if self.at(&TokenKind::Comma) {
                        self.bump();
                    }
                }
                TokenKind::DoubleColon => {
                    self.bump();
                    let comptime = if self.at(&TokenKind::Comptime) {
                        self.bump();
                        true
                    } else {
                        false
                    };
                    match self.current_kind() {
                        TokenKind::Struct if !comptime => members.push(StructMemberSyntax::Item(
                            ItemSyntax::Struct(self.parse_struct(member_name, member_name_span)),
                        )),
                        TokenKind::Tag if !comptime => members.push(StructMemberSyntax::Item(
                            ItemSyntax::Tag(self.parse_tag(member_name, member_name_span)),
                        )),
                        TokenKind::Error if !comptime => members.push(StructMemberSyntax::Item(
                            ItemSyntax::Error(self.parse_error(member_name, member_name_span)),
                        )),
                        TokenKind::Protocol if !comptime => {
                            members.push(StructMemberSyntax::Item(ItemSyntax::Protocol(
                                self.parse_protocol(member_name, member_name_span),
                            )))
                        }
                        TokenKind::Struct => {
                            self.error_here("`comptime` is only allowed before `proc`");
                            self.synchronize_brace();
                            break;
                        }
                        TokenKind::Tag => {
                            self.error_here("`comptime` is only allowed before `proc`");
                            self.synchronize_brace();
                            break;
                        }
                        TokenKind::Error => {
                            self.error_here("`comptime` is only allowed before `proc`");
                            self.synchronize_brace();
                            break;
                        }
                        TokenKind::Protocol => {
                            self.error_here("`comptime` is only allowed before `proc`");
                            self.synchronize_brace();
                            break;
                        }
                        TokenKind::Proc => {
                            members.push(StructMemberSyntax::Item(ItemSyntax::Proc(
                                self.parse_proc(member_name, member_name_span, comptime),
                            )))
                        }
                        _ if !comptime => {
                            match self.parse_const(member_name.clone(), member_name_span) {
                                Some(item) => {
                                    members.push(StructMemberSyntax::Item(ItemSyntax::Const(item)))
                                }
                                None => {
                                    members.push(StructMemberSyntax::Item(ItemSyntax::Error(
                                        ErrorSyntax {
                                            name: member_name,
                                            name_span: member_name_span,
                                            note: None,
                                            variants: Vec::new(),
                                        },
                                    )));
                                    self.synchronize_brace();
                                    break;
                                }
                            }
                        }
                        _ => {
                            self.error_here(
                                "expected `struct`, `tag`, `error`, `protocol`, `proc`, or a comptime value after `::`",
                            );
                            self.synchronize_brace();
                            break;
                        }
                    }
                }
                _ => {
                    self.error_here("expected `:` for field or `::` for nested item");
                    self.synchronize_brace();
                    break;
                }
            }
            self.skip_newlines();
        }

        self.expect(TokenKind::RBrace, "expected `}` after struct body");
        StructSyntax {
            name,
            name_span,
            note: None,
            members,
        }
    }

    fn parse_tag(&mut self, name: String, name_span: Span) -> TagSyntax {
        self.bump();
        self.expect(TokenKind::LBrace, "expected `{` after `tag`");
        self.skip_newlines();

        let mut variants = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let Some((variant_name, variant_name_span)) =
                self.expect_ident_with_span("expected variant name")
            else {
                self.synchronize_brace();
                break;
            };
            self.expect(TokenKind::Colon, "expected `:` after variant name");
            let ty = self.parse_type();
            variants.push(FieldSyntax {
                name: variant_name,
                name_span: variant_name_span,
                mutable: false,
                ty,
            });
            if self.at(&TokenKind::Comma) {
                self.bump();
            }
            self.skip_newlines();
        }

        self.expect(TokenKind::RBrace, "expected `}` after tag body");
        TagSyntax {
            name,
            name_span,
            note: None,
            variants,
        }
    }

    fn parse_error(&mut self, name: String, name_span: Span) -> ErrorSyntax {
        self.bump();
        self.expect(TokenKind::LBrace, "expected `{` after `error`");
        self.skip_newlines();

        let mut variants = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let Some((variant_name, variant_name_span)) =
                self.expect_ident_with_span("expected error variant name")
            else {
                self.synchronize_brace();
                break;
            };
            variants.push(NameExprSyntax {
                name: variant_name,
                span: variant_name_span,
            });
            if self.at(&TokenKind::Comma) {
                self.bump();
            }
            self.skip_newlines();
        }

        self.expect(TokenKind::RBrace, "expected `}` after error body");
        ErrorSyntax {
            name,
            name_span,
            note: None,
            variants,
        }
    }

    fn parse_protocol(&mut self, name: String, name_span: Span) -> ProtocolSyntax {
        self.bump();
        self.expect(TokenKind::LBrace, "expected `{` after `protocol`");
        self.skip_newlines();

        let mut methods = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let Some((method_name, method_name_span)) =
                self.expect_ident_with_span("expected protocol method name")
            else {
                self.synchronize_brace();
                break;
            };
            self.expect(
                TokenKind::DoubleColon,
                "expected `::` after protocol method name",
            );
            if !self.at(&TokenKind::Proc) {
                self.error_here("protocol members must be `proc` signatures");
                self.synchronize_brace();
                break;
            }
            methods.push(self.parse_proc_signature(method_name, method_name_span, false));
            if self.at(&TokenKind::Comma) {
                self.bump();
            }
            self.skip_newlines();
        }

        self.expect(TokenKind::RBrace, "expected `}` after protocol body");
        ProtocolSyntax {
            name,
            name_span,
            note: None,
            methods,
        }
    }

    fn parse_proc(&mut self, name: String, name_span: Span, comptime: bool) -> ProcSyntax {
        let mut proc = self.parse_proc_signature(name, name_span, comptime);
        proc.body = self.parse_block();
        proc
    }

    fn parse_proc_signature(
        &mut self,
        name: String,
        name_span: Span,
        comptime: bool,
    ) -> ProcSyntax {
        self.bump();
        self.expect(TokenKind::LParen, "expected `(` after `proc`");

        let mut params = Vec::new();
        let mut params_trailing_comma = false;
        self.skip_newlines();
        while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
            let Some((param_name, param_name_span)) =
                self.expect_ident_with_span("expected parameter name")
            else {
                break;
            };
            self.expect(TokenKind::Colon, "expected `:` after parameter name");
            let mutable = if self.at(&TokenKind::Mut) {
                self.bump();
                true
            } else {
                false
            };
            let ty = self.parse_type();
            params.push(ParamSyntax {
                mutable,
                name: param_name,
                name_span: param_name_span,
                ty,
            });

            if self.at(&TokenKind::Comma) {
                self.bump();
                params_trailing_comma = true;
                self.skip_newlines();
            } else {
                break;
            }
        }
        self.expect(TokenKind::RParen, "expected `)` after parameters");

        let return_type = if self.at_type_start() {
            Some(self.parse_type())
        } else {
            None
        };

        ProcSyntax {
            name,
            name_span,
            note: None,
            comptime,
            params,
            params_trailing_comma,
            return_type,
            body: BlockSyntax {
                statements: Vec::new(),
            },
        }
    }

    fn parse_block(&mut self) -> BlockSyntax {
        self.expect(TokenKind::LBrace, "expected `{` to start block");
        self.skip_newlines();

        let mut statements = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            match self.parse_statement() {
                Some(statement) => statements.push(statement),
                None => self.synchronize_stmt(),
            }
            self.skip_newlines();
        }

        self.expect(TokenKind::RBrace, "expected `}` to end block");
        BlockSyntax { statements }
    }

    fn parse_statement(&mut self) -> Option<StmtSyntax> {
        match self.current_kind() {
            TokenKind::Match => Some(StmtSyntax::Match(self.parse_match_statement()?)),
            TokenKind::For => Some(StmtSyntax::For(self.parse_for_statement()?)),
            TokenKind::While => Some(StmtSyntax::While(self.parse_while_statement()?)),
            TokenKind::Defer => Some(StmtSyntax::Defer(self.parse_defer_statement()?)),
            TokenKind::Break => {
                let span = self.current_span();
                self.bump();
                Some(StmtSyntax::Break(span))
            }
            TokenKind::Continue => {
                let span = self.current_span();
                self.bump();
                Some(StmtSyntax::Continue(span))
            }
            TokenKind::Give => {
                self.bump();
                Some(StmtSyntax::Give(self.parse_expr()?))
            }
            TokenKind::Return => {
                self.bump();
                if self.is_stmt_terminator() {
                    Some(StmtSyntax::Return(None))
                } else {
                    Some(StmtSyntax::Return(Some(self.parse_expr()?)))
                }
            }
            TokenKind::Ident(_) => {
                if self.looks_like_binding() {
                    Some(StmtSyntax::Binding(self.parse_binding()?))
                } else if self.looks_like_assignment() {
                    Some(StmtSyntax::Assign(self.parse_assignment()?))
                } else {
                    Some(StmtSyntax::Expr(self.parse_expr()?))
                }
            }
            _ => Some(StmtSyntax::Expr(self.parse_expr()?)),
        }
    }

    fn parse_match_statement(&mut self) -> Option<MatchSyntax> {
        self.expect(TokenKind::Match, "expected `match`");
        let value = self.parse_expr_before_block()?;
        self.skip_newlines();
        self.expect(TokenKind::LBrace, "expected `{` after match value");
        self.skip_newlines();

        let mut arms = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let pattern = self.parse_match_pattern()?;
            self.expect(TokenKind::FatArrow, "expected `=>` after match pattern");
            let block = self.parse_block();
            arms.push(MatchArmSyntax { pattern, block });
            self.skip_newlines();
        }

        self.expect(TokenKind::RBrace, "expected `}` after match arms");
        Some(MatchSyntax { value, arms })
    }

    fn parse_while_statement(&mut self) -> Option<WhileSyntax> {
        self.expect(TokenKind::While, "expected `while`");
        let condition = self.parse_expr_before_block()?;
        self.skip_newlines();
        let body = self.parse_block();
        Some(WhileSyntax { condition, body })
    }

    fn parse_defer_statement(&mut self) -> Option<BlockSyntax> {
        self.expect(TokenKind::Defer, "expected `defer`");
        self.skip_newlines();
        Some(self.parse_block())
    }

    fn parse_for_statement(&mut self) -> Option<ForSyntax> {
        self.expect(TokenKind::For, "expected `for`");
        let first = self.parse_expr()?;
        let source = match self.current_kind() {
            TokenKind::DotDotLt => {
                self.bump();
                let end = self.parse_expr()?;
                ForSourceSyntax::Range {
                    start: first,
                    end,
                    inclusive: false,
                }
            }
            TokenKind::DotDotEqual => {
                self.bump();
                let end = self.parse_expr()?;
                ForSourceSyntax::Range {
                    start: first,
                    end,
                    inclusive: true,
                }
            }
            _ => ForSourceSyntax::Expr(first),
        };
        self.skip_newlines();
        self.expect(TokenKind::Pipe, "expected `|` before `for` bindings");
        let mut bindings = Vec::new();
        while !self.at(&TokenKind::Pipe) && !self.at(&TokenKind::Eof) {
            let (name, span) = self.expect_ident_with_span("expected `for` binding name")?;
            bindings.push(ForBindingSyntax { name, span });
            if self.at(&TokenKind::Comma) {
                self.bump();
                self.skip_newlines();
            } else {
                break;
            }
        }
        self.expect(TokenKind::Pipe, "expected closing `|` after `for` bindings");
        self.skip_newlines();
        let body = self.parse_block();
        Some(ForSyntax {
            source,
            bindings,
            body,
        })
    }

    fn parse_match_pattern(&mut self) -> Option<MatchPatternSyntax> {
        match self.current_kind() {
            TokenKind::Ident(name) if name == "_" => {
                let span = self.current_span();
                self.bump();
                Some(MatchPatternSyntax::Wildcard(span))
            }
            TokenKind::Ident(name) if name == "None" => {
                let span = self.current_span();
                self.bump();
                Some(MatchPatternSyntax::OptionNone(span))
            }
            TokenKind::Ident(name) if name == "Some" => {
                let start = self.current_span().start;
                self.bump();
                self.expect(
                    TokenKind::LParen,
                    "expected `(` after `Some` in match pattern",
                );
                let binding = match self.current_kind() {
                    TokenKind::Ident(name) if name == "_" => {
                        let span = self.current_span();
                        self.bump();
                        OptionPatternBindingSyntax::Wildcard(span)
                    }
                    TokenKind::Ident(name) => {
                        let name = name.clone();
                        let span = self.current_span();
                        self.bump();
                        OptionPatternBindingSyntax::Name(name, span)
                    }
                    _ => {
                        self.error_here("expected `_` or a binding name in `Some(...)`");
                        return None;
                    }
                };
                let end = self.current_span().end;
                self.expect(TokenKind::RParen, "expected `)` after `Some(...)`");
                Some(MatchPatternSyntax::OptionSome {
                    binding,
                    span: Span::new(start, end),
                })
            }
            TokenKind::Dot => {
                let start = self.current_span().start;
                self.bump();
                let Some((name, _)) =
                    self.expect_ident_with_span("expected variant name after `.`")
                else {
                    return None;
                };
                let binding = if self.at(&TokenKind::Pipe) {
                    self.bump();
                    let binding = match self.current_kind() {
                        TokenKind::Ident(name) if name == "_" => {
                            let span = self.current_span();
                            self.bump();
                            OptionPatternBindingSyntax::Wildcard(span)
                        }
                        TokenKind::Ident(name) => {
                            let name = name.clone();
                            let span = self.current_span();
                            self.bump();
                            OptionPatternBindingSyntax::Name(name, span)
                        }
                        _ => {
                            self.error_here("expected `_` or a binding name in variant capture");
                            return None;
                        }
                    };
                    self.expect(
                        TokenKind::Pipe,
                        "expected closing `|` after variant capture",
                    );
                    Some(binding)
                } else {
                    None
                };
                let end = self.tokens[self.index - 1].span.end;
                Some(MatchPatternSyntax::TagVariant {
                    name,
                    binding,
                    span: Span::new(start, end),
                })
            }
            TokenKind::Int(value) => {
                let span = self.current_span();
                let value = *value;
                self.bump();
                Some(MatchPatternSyntax::Int(value, span))
            }
            TokenKind::True => {
                let span = self.current_span();
                self.bump();
                Some(MatchPatternSyntax::Bool(true, span))
            }
            TokenKind::False => {
                let span = self.current_span();
                self.bump();
                Some(MatchPatternSyntax::Bool(false, span))
            }
            TokenKind::String(value) => {
                let span = self.current_span();
                let value = value.clone();
                self.bump();
                Some(MatchPatternSyntax::String(value, span))
            }
            _ => {
                self.error_here(
                    "expected `.variant`, `.variant |binding|`, `true`, `false`, `None`, `Some(...)`, integer, string, or `_` in match pattern",
                );
                None
            }
        }
    }

    fn parse_binding(&mut self) -> Option<BindingSyntax> {
        let (name, name_span) = self.expect_ident_with_span("expected binding name")?;
        let (reassignable, mutable, ty) = match self.current_kind() {
            TokenKind::DoubleColon => {
                self.bump();
                (false, false, None)
            }
            TokenKind::ColonEqual => {
                self.bump();
                (true, false, None)
            }
            TokenKind::Colon => {
                self.bump();
                let mutable = if self.at(&TokenKind::Mut) {
                    self.bump();
                    true
                } else {
                    false
                };
                let ty = self.parse_type();
                let reassignable = match self.current_kind() {
                    TokenKind::Colon => {
                        if mutable {
                            self.error_here("mutable typed bindings use `=` before the value");
                            return None;
                        }
                        self.bump();
                        false
                    }
                    TokenKind::Equal => {
                        self.bump();
                        true
                    }
                    _ => {
                        self.error_here("expected `:` or `=` before binding value");
                        return None;
                    }
                };
                (reassignable, mutable, Some(ty))
            }
            _ => {
                self.error_here("expected `::`, `:=`, or `: type :`/`: type =` binding syntax");
                return None;
            }
        };

        let value = self.parse_expr()?;
        Some(BindingSyntax {
            reassignable,
            mutable,
            name,
            name_span,
            note: None,
            ty,
            value,
        })
    }

    fn parse_assignment(&mut self) -> Option<AssignSyntax> {
        let target = self.parse_place()?;
        self.expect(TokenKind::Equal, "expected `=` in assignment");
        let value = self.parse_expr()?;
        Some(AssignSyntax { target, value })
    }

    fn parse_place(&mut self) -> Option<PlaceSyntax> {
        let (root, root_span) = self.expect_ident_with_span("expected assignment target")?;
        let mut projections = Vec::new();
        loop {
            if self.at(&TokenKind::Caret) {
                let span = self.current_span();
                self.bump();
                projections.push(PlaceProjectionSyntax::Deref(span));
                continue;
            }
            if self.at(&TokenKind::Dot) {
                self.bump();
                let (field, span) = self.expect_ident_with_span("expected field name after `.`")?;
                projections.push(PlaceProjectionSyntax::Field(field, span));
                continue;
            }
            if self.at(&TokenKind::LBracket) {
                let span = self.current_span();
                self.bump();
                let index = self.parse_expr()?;
                self.expect(TokenKind::RBracket, "expected `]` after index expression");
                projections.push(PlaceProjectionSyntax::Index(index, span));
                continue;
            }
            break;
        }
        Some(PlaceSyntax {
            root,
            root_span,
            projections,
        })
    }

    fn parse_expr(&mut self) -> Option<ExprSyntax> {
        self.parse_compare_expr(true)
    }

    fn parse_expr_without_tag_value(&mut self) -> Option<ExprSyntax> {
        self.parse_compare_expr(false)
    }

    fn parse_expr_before_block(&mut self) -> Option<ExprSyntax> {
        let checkpoint = self.index;
        let diagnostics_len = self.diagnostics.len();
        if let Some(expr) = self.parse_expr()
            && self.at(&TokenKind::LBrace)
        {
            return Some(expr);
        }
        self.index = checkpoint;
        self.diagnostics.truncate(diagnostics_len);
        self.parse_expr_without_tag_value()
    }

    fn parse_compare_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        let mut expr = self.parse_bitwise_expr(allow_tag_value)?;
        while let Some(op) = self.current_compare_op() {
            self.bump();
            let rhs = self.parse_bitwise_expr(allow_tag_value)?;
            let span = Span::new(syntax_expr_span(&expr).start, syntax_expr_span(&rhs).end);
            expr = ExprSyntax::Binary(Box::new(expr), op, Box::new(rhs), span);
        }
        Some(expr)
    }

    fn parse_bitwise_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        let mut expr = self.parse_add_expr(allow_tag_value)?;
        while let Some(op) = self.current_bitwise_op() {
            let span = self.current_span();
            self.bump();
            let rhs = self.parse_add_expr(allow_tag_value)?;
            expr = ExprSyntax::Binary(Box::new(expr), op, Box::new(rhs), span);
        }
        Some(expr)
    }

    fn parse_add_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        let mut expr = self.parse_mul_expr(allow_tag_value)?;
        while let Some(op) = self.current_add_op() {
            let span = self.current_span();
            self.bump();
            let rhs = self.parse_mul_expr(allow_tag_value)?;
            expr = ExprSyntax::Binary(Box::new(expr), op, Box::new(rhs), span);
        }
        Some(expr)
    }

    fn parse_mul_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        let mut expr = self.parse_unary_expr(allow_tag_value)?;
        while let Some(op) = self.current_mul_op() {
            let span = self.current_span();
            self.bump();
            let rhs = self.parse_unary_expr(allow_tag_value)?;
            expr = ExprSyntax::Binary(Box::new(expr), op, Box::new(rhs), span);
        }
        Some(expr)
    }

    fn parse_unary_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        if self.at(&TokenKind::Not) {
            let span = self.current_span();
            self.bump();
            let expr = self.parse_unary_expr(allow_tag_value)?;
            return Some(ExprSyntax::Not(Box::new(expr), span));
        }

        if self.at(&TokenKind::Minus) {
            let span = self.current_span();
            self.bump();
            let expr = self.parse_unary_expr(allow_tag_value)?;
            return Some(ExprSyntax::Neg(Box::new(expr), span));
        }

        if self.at(&TokenKind::Caret) {
            let span = self.current_span();
            self.bump();
            let expr = self.parse_unary_expr(allow_tag_value)?;
            return Some(ExprSyntax::AddressOf(Box::new(expr), span));
        }

        if self.at(&TokenKind::Try) {
            let span = self.current_span();
            self.bump();
            let expr = self.parse_unary_expr(allow_tag_value)?;
            return Some(ExprSyntax::Try(Box::new(expr), span));
        }

        if matches!(
            self.current_kind(),
            TokenKind::Ident(_) | TokenKind::LBracket
        ) && let Some(expr) = self.try_parse_struct_value_expr()
        {
            return Some(expr);
        }

        let mut expr = match self.current_kind() {
            TokenKind::Int(value) => {
                let value = *value;
                let span = self.current_span();
                self.bump();
                ExprSyntax::Int(value, span)
            }
            TokenKind::Float(bits) => {
                let bits = *bits;
                let span = self.current_span();
                self.bump();
                ExprSyntax::Float(bits, span)
            }
            TokenKind::True => {
                let span = self.current_span();
                self.bump();
                ExprSyntax::Bool(true, span)
            }
            TokenKind::False => {
                let span = self.current_span();
                self.bump();
                ExprSyntax::Bool(false, span)
            }
            TokenKind::String(value) => {
                let value = value.clone();
                let span = self.current_span();
                self.bump();
                ExprSyntax::String(value, span)
            }
            TokenKind::LBracket => {
                let start = self.current_span().start;
                self.bump();
                self.skip_newlines();
                let mut values = Vec::new();
                while !self.at(&TokenKind::RBracket) && !self.at(&TokenKind::Eof) {
                    let Some(value) = self.parse_expr() else {
                        break;
                    };
                    values.push(value);
                    if self.at(&TokenKind::Comma) {
                        self.bump();
                        self.skip_newlines();
                    } else {
                        break;
                    }
                }
                let end = self.current_span().end;
                self.expect(TokenKind::RBracket, "expected `]` after array literal");
                ExprSyntax::ArrayValue(values, Span::new(start, end))
            }
            TokenKind::Ident(name) => {
                let name = name.clone();
                let span = self.current_span();
                self.bump();
                ExprSyntax::Name(NameExprSyntax { name, span })
            }
            TokenKind::Builtin(name) => {
                let name = name.clone();
                let span = self.current_span();
                self.bump();
                ExprSyntax::Builtin(BuiltinExprSyntax { name, span })
            }
            TokenKind::Dot => {
                let start = self.current_span().start;
                self.bump();
                let (name, end_span) =
                    self.expect_ident_with_span("expected member name after leading `.`")?;
                ExprSyntax::InferredMember(NameExprSyntax {
                    name,
                    span: Span::new(start, end_span.end),
                })
            }
            TokenKind::Struct => {
                let start = self.current_span().start;
                self.bump();
                self.expect(TokenKind::LBrace, "expected `{` after `struct`");
                self.skip_newlines();
                let mut members = Vec::new();
                while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                    self.skip_newlines();
                    if self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof) {
                        break;
                    }
                    let Some((member_name, member_name_span)) =
                        self.expect_ident_with_span("expected member name in anonymous struct")
                    else {
                        break;
                    };
                    match self.current_kind() {
                        TokenKind::Colon => {
                            self.bump();
                            let mutable = if self.at(&TokenKind::Mut) {
                                self.bump();
                                true
                            } else {
                                true
                            };
                            let ty = self.parse_type();
                            members.push(StructMemberSyntax::Field(FieldSyntax {
                                name: member_name,
                                name_span: member_name_span,
                                mutable,
                                ty,
                            }));
                            if self.at(&TokenKind::Comma) {
                                self.bump();
                                self.skip_newlines();
                            }
                        }
                        TokenKind::DoubleColon => {
                            self.bump();
                            let comptime = if self.at(&TokenKind::Comptime) {
                                self.bump();
                                true
                            } else {
                                false
                            };
                            match self.current_kind() {
                                TokenKind::Struct if !comptime => {
                                    members.push(StructMemberSyntax::Item(ItemSyntax::Struct(
                                        self.parse_struct(member_name, member_name_span),
                                    )))
                                }
                                TokenKind::Tag if !comptime => {
                                    members.push(StructMemberSyntax::Item(ItemSyntax::Tag(
                                        self.parse_tag(member_name, member_name_span),
                                    )))
                                }
                                TokenKind::Error if !comptime => {
                                    members.push(StructMemberSyntax::Item(ItemSyntax::Error(
                                        self.parse_error(member_name, member_name_span),
                                    )))
                                }
                                TokenKind::Protocol if !comptime => {
                                    members.push(StructMemberSyntax::Item(ItemSyntax::Protocol(
                                        self.parse_protocol(member_name, member_name_span),
                                    )))
                                }
                                TokenKind::Struct
                                | TokenKind::Tag
                                | TokenKind::Error
                                | TokenKind::Protocol
                                    if comptime =>
                                {
                                    self.error_here("`comptime` is only allowed before `proc`");
                                    self.synchronize_brace();
                                    break;
                                }
                                TokenKind::Proc => {
                                    members.push(StructMemberSyntax::Item(ItemSyntax::Proc(
                                        self.parse_proc(member_name, member_name_span, comptime),
                                    )))
                                }
                                _ if !comptime => {
                                    match self.parse_const(member_name.clone(), member_name_span) {
                                        Some(item) => members.push(StructMemberSyntax::Item(
                                            ItemSyntax::Const(item),
                                        )),
                                        None => {
                                            members.push(StructMemberSyntax::Item(
                                                ItemSyntax::Error(ErrorSyntax {
                                                    name: member_name,
                                                    name_span: member_name_span,
                                                    note: None,
                                                    variants: Vec::new(),
                                                }),
                                            ));
                                            self.synchronize_brace();
                                            break;
                                        }
                                    }
                                }
                                _ => {
                                    self.error_here(
                                        "expected `struct`, `tag`, `error`, `protocol`, `proc`, or a comptime value after `::`",
                                    );
                                    self.synchronize_brace();
                                    break;
                                }
                            }
                        }
                        _ => {
                            self.error_here("expected `:` for field or `::` for nested item");
                            self.synchronize_brace();
                            break;
                        }
                    }
                }
                let end = self.current_span().end;
                self.expect(
                    TokenKind::RBrace,
                    "expected `}` after anonymous struct members",
                );
                ExprSyntax::StructType(members, Span::new(start, end))
            }
            TokenKind::Proc => ExprSyntax::Type(self.parse_type()),
            _ => {
                self.error_here("expected expression");
                return None;
            }
        };

        loop {
            if self.at(&TokenKind::Caret) {
                let span = self.current_span();
                self.bump();
                expr = ExprSyntax::Deref(Box::new(expr), span);
                continue;
            }
            if self.at(&TokenKind::Dot) {
                self.bump();
                let (field, span) = self.expect_ident_with_span("expected field name after `.`")?;
                expr = ExprSyntax::Field(Box::new(expr), NameExprSyntax { name: field, span });
                continue;
            }
            if self.at(&TokenKind::LBracket) {
                let start = syntax_expr_span(&expr).start;
                self.bump();
                let index = self.parse_expr()?;
                if self.at(&TokenKind::DotDot) {
                    self.bump();
                    let range_end = if self.at(&TokenKind::RBracket) {
                        None
                    } else {
                        Some(Box::new(self.parse_expr()?))
                    };
                    let end = range_end
                        .as_ref()
                        .map(|expr| syntax_expr_span(expr).end)
                        .unwrap_or_else(|| syntax_expr_span(&index).end);
                    self.expect(TokenKind::RBracket, "expected `]` after slice range");
                    expr = ExprSyntax::SliceRange {
                        base: Box::new(expr),
                        start: Box::new(index),
                        end: range_end,
                        span: Span::new(start, end),
                    };
                } else {
                    let end = syntax_expr_span(&index).end;
                    self.expect(TokenKind::RBracket, "expected `]` after index expression");
                    expr =
                        ExprSyntax::Index(Box::new(expr), Box::new(index), Span::new(start, end));
                }
                continue;
            }
            if allow_tag_value
                && self.at(&TokenKind::LBrace)
                && matches!(expr, ExprSyntax::Field(_, _))
            {
                let span = self.current_span();
                self.bump();
                let value = if self.at(&TokenKind::RBrace) {
                    None
                } else {
                    Some(Box::new(self.parse_expr()?))
                };
                self.expect(TokenKind::RBrace, "expected `}` after tag payload");
                expr = ExprSyntax::TagValue(Box::new(expr), value, span);
                continue;
            }
            if self.at(&TokenKind::LParen) {
                self.bump();
                let mut args = Vec::new();
                self.skip_newlines();
                while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                    if args.is_empty()
                        && matches!(&expr, ExprSyntax::Builtin(builtin) if matches!(builtin.name.as_str(), "intCast" | "truncate" | "ptrCast"))
                    {
                        args.push(ExprSyntax::Type(self.parse_type()));
                    } else {
                        args.push(self.parse_expr()?);
                    }
                    if self.at(&TokenKind::Comma) {
                        self.bump();
                        self.skip_newlines();
                    } else {
                        break;
                    }
                }
                self.expect(TokenKind::RParen, "expected `)` after call arguments");
                expr = ExprSyntax::Call(Box::new(expr), args);
                continue;
            }
            if self.at(&TokenKind::Catch) {
                let start = syntax_expr_span(&expr).start;
                self.bump();
                let binding = if self.at(&TokenKind::Pipe) {
                    self.bump();
                    let binding = match self.current_kind() {
                        TokenKind::Ident(name) if name == "_" => {
                            let span = self.current_span();
                            self.bump();
                            OptionPatternBindingSyntax::Wildcard(span)
                        }
                        TokenKind::Ident(name) => {
                            let name = name.clone();
                            let span = self.current_span();
                            self.bump();
                            OptionPatternBindingSyntax::Name(name, span)
                        }
                        _ => {
                            self.error_here("expected `_` or a binding name in `catch` capture");
                            return None;
                        }
                    };
                    self.expect(
                        TokenKind::Pipe,
                        "expected closing `|` after `catch` capture",
                    );
                    Some(binding)
                } else {
                    None
                };
                self.skip_newlines();
                let block = self.parse_block();
                let end = self.tokens[self.index - 1].span.end;
                expr = ExprSyntax::Catch {
                    expr: Box::new(expr),
                    binding,
                    block,
                    span: Span::new(start, end),
                };
                continue;
            }
            if self.at(&TokenKind::Orelse) {
                let start = syntax_expr_span(&expr).start;
                self.bump();
                let fallback = self.parse_expr()?;
                let end = syntax_expr_span(&fallback).end;
                expr =
                    ExprSyntax::OrElse(Box::new(expr), Box::new(fallback), Span::new(start, end));
                continue;
            }
            break;
        }

        Some(expr)
    }

    fn try_parse_struct_value_expr(&mut self) -> Option<ExprSyntax> {
        let start = self.index;
        let diagnostics_len = self.diagnostics.len();
        let ty = self.parse_type();
        if !self.at(&TokenKind::Dot) || self.peek_kind_n(1) != Some(&TokenKind::LBrace) {
            self.index = start;
            self.diagnostics.truncate(diagnostics_len);
            return None;
        }

        let literal_start = type_span(&ty).start;
        self.bump();
        self.expect(
            TokenKind::LBrace,
            "expected `{` after `.` in struct value literal",
        );
        self.skip_newlines();
        let mut fields = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let Some((name, name_span)) =
                self.expect_ident_with_span("expected field name in struct value literal")
            else {
                break;
            };
            self.expect(TokenKind::Colon, "expected `:` after field name");
            let Some(value) = self.parse_expr() else {
                break;
            };
            fields.push(StructValueFieldSyntax {
                name,
                name_span,
                value,
            });
            if self.at(&TokenKind::Comma) {
                self.bump();
                self.skip_newlines();
            } else {
                break;
            }
        }
        let end = self.current_span().end;
        self.expect(TokenKind::RBrace, "expected `}` after struct value fields");
        Some(ExprSyntax::StructValue(
            ty,
            fields,
            Span::new(literal_start, end),
        ))
    }

    fn current_add_op(&self) -> Option<BinaryOpSyntax> {
        match self.current_kind() {
            TokenKind::Plus => Some(BinaryOpSyntax::Add),
            TokenKind::Minus => Some(BinaryOpSyntax::Sub),
            TokenKind::PlusDot => Some(BinaryOpSyntax::FloatAdd),
            TokenKind::MinusDot => Some(BinaryOpSyntax::FloatSub),
            TokenKind::PlusWrap => Some(BinaryOpSyntax::AddWrap),
            TokenKind::MinusWrap => Some(BinaryOpSyntax::SubWrap),
            _ => None,
        }
    }

    fn current_compare_op(&self) -> Option<BinaryOpSyntax> {
        match self.current_kind() {
            TokenKind::EqualEqual => Some(BinaryOpSyntax::Eq),
            TokenKind::Less => Some(BinaryOpSyntax::Lt),
            TokenKind::LessEqual => Some(BinaryOpSyntax::Le),
            TokenKind::Greater => Some(BinaryOpSyntax::Gt),
            TokenKind::GreaterEqual => Some(BinaryOpSyntax::Ge),
            TokenKind::EqualEqualDot => Some(BinaryOpSyntax::FloatEq),
            TokenKind::LessDot => Some(BinaryOpSyntax::FloatLt),
            TokenKind::LessEqualDot => Some(BinaryOpSyntax::FloatLe),
            TokenKind::GreaterDot => Some(BinaryOpSyntax::FloatGt),
            TokenKind::GreaterEqualDot => Some(BinaryOpSyntax::FloatGe),
            _ => None,
        }
    }

    fn current_mul_op(&self) -> Option<BinaryOpSyntax> {
        match self.current_kind() {
            TokenKind::Star => Some(BinaryOpSyntax::Mul),
            TokenKind::Slash => Some(BinaryOpSyntax::Div),
            TokenKind::Percent => Some(BinaryOpSyntax::Rem),
            TokenKind::StarDot => Some(BinaryOpSyntax::FloatMul),
            TokenKind::SlashDot => Some(BinaryOpSyntax::FloatDiv),
            TokenKind::PercentDot => Some(BinaryOpSyntax::FloatRem),
            TokenKind::StarWrap => Some(BinaryOpSyntax::MulWrap),
            _ => None,
        }
    }

    fn current_bitwise_op(&self) -> Option<BinaryOpSyntax> {
        match self.current_kind() {
            TokenKind::BAnd => Some(BinaryOpSyntax::BitAnd),
            TokenKind::BOr => Some(BinaryOpSyntax::BitOr),
            TokenKind::BXor => Some(BinaryOpSyntax::BitXor),
            TokenKind::BShl => Some(BinaryOpSyntax::BitShl),
            TokenKind::BShr => Some(BinaryOpSyntax::BitShr),
            TokenKind::BRotL => Some(BinaryOpSyntax::BitRotL),
            TokenKind::BRotR => Some(BinaryOpSyntax::BitRotR),
            _ => None,
        }
    }

    fn parse_type(&mut self) -> TypeSyntax {
        let base = if self.at(&TokenKind::LBracket) {
            let start = self.current_span().start;
            self.bump();
            let fixed_len = match self.current_kind() {
                TokenKind::Int(value) => {
                    let len = if *value >= 0 {
                        *value as u64
                    } else {
                        self.error_here("fixed array length must be non-negative");
                        0
                    };
                    self.bump();
                    Some(len)
                }
                _ => None,
            };
            let many = if fixed_len.is_none() && matches!(self.current_kind(), TokenKind::Star) {
                self.bump();
                true
            } else {
                false
            };
            let zero_terminated = if fixed_len.is_none() && self.at(&TokenKind::Colon) {
                self.bump();
                match self.current_kind() {
                    TokenKind::Int(0) => {
                        self.bump();
                        true
                    }
                    _ => {
                        self.error_here("expected `0` in zero-terminated slice type");
                        false
                    }
                }
            } else {
                false
            };
            self.expect(TokenKind::RBracket, "expected `]` in slice type");
            let allocator = if fixed_len.is_none() && self.at(&TokenKind::LParen) {
                self.bump();
                let allocator = self.parse_expr().map(Box::new).unwrap_or_else(|| {
                    Box::new(ExprSyntax::Name(NameExprSyntax {
                        name: "_".to_string(),
                        span: Span::new(0, 0),
                    }))
                });
                self.expect(TokenKind::RParen, "expected `)` after slice allocator");
                Some(allocator)
            } else {
                None
            };
            let mutable = if self.at(&TokenKind::Mut) {
                self.bump();
                true
            } else {
                false
            };
            let element = self.parse_type();
            let end = type_span(&element).end;
            if let Some(len) = fixed_len {
                TypeSyntax::FixedArray {
                    span: Span::new(start, end),
                    len,
                    element: Box::new(element),
                }
            } else if many {
                TypeSyntax::UnknownArray {
                    span: Span::new(start, end),
                    allocator,
                    zero_terminated,
                    mutable,
                    element: Box::new(element),
                }
            } else {
                TypeSyntax::Slice {
                    span: Span::new(start, end),
                    allocator,
                    zero_terminated,
                    mutable,
                    element: Box::new(element),
                }
            }
        } else if self.at(&TokenKind::Question) {
            let start = self.current_span().start;
            self.bump();
            let inner = self.parse_type();
            let end = type_span(&inner).end;
            TypeSyntax::Option {
                span: Span::new(start, end),
                inner: Box::new(inner),
            }
        } else if self.at(&TokenKind::Caret) {
            let start = self.current_span().start;
            self.bump();
            let mutable = if self.at(&TokenKind::Mut) {
                self.bump();
                true
            } else {
                false
            };
            let allocator = if self.at(&TokenKind::LParen) {
                self.bump();
                let allocator = self.parse_expr().map(Box::new).unwrap_or_else(|| {
                    Box::new(ExprSyntax::Name(NameExprSyntax {
                        name: "_".to_string(),
                        span: Span::new(0, 0),
                    }))
                });
                self.expect(TokenKind::RParen, "expected `)` after pointer allocator");
                Some(allocator)
            } else {
                None
            };
            let pointee = self.parse_type();
            let end = type_span(&pointee).end;
            TypeSyntax::Pointer {
                span: Span::new(start, end),
                allocator,
                mutable,
                pointee: Box::new(pointee),
            }
        } else if self.at(&TokenKind::Proc) {
            self.parse_proc_type()
        } else if matches!(self.current_kind(), TokenKind::Builtin(_)) {
            let (name, builtin_span) = self
                .expect_builtin_with_span("expected builtin type constructor")
                .unwrap_or_else(|| ("_".to_string(), Span::new(0, 0)));
            let builtin = BuiltinExprSyntax {
                name,
                span: builtin_span,
            };
            let start = builtin_span.start;
            self.expect(
                TokenKind::LParen,
                "expected `(` after builtin type constructor",
            );
            let mut args = Vec::new();
            self.skip_newlines();
            while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                if builtin.name == "conforms" && self.at_type_start() {
                    args.push(ExprSyntax::Type(self.parse_type()));
                } else {
                    args.push(self.parse_expr().unwrap_or_else(|| {
                        ExprSyntax::Name(NameExprSyntax {
                            name: "_".to_string(),
                            span: Span::new(0, 0),
                        })
                    }));
                }
                if self.at(&TokenKind::Comma) {
                    self.bump();
                    self.skip_newlines();
                } else {
                    break;
                }
            }
            let end = self.current_span().end;
            self.expect(
                TokenKind::RParen,
                "expected `)` after builtin type arguments",
            );
            TypeSyntax::BuiltinCall {
                builtin,
                args,
                span: Span::new(start, end),
            }
        } else {
            let (name, span) = self
                .expect_ident_with_span("expected type name")
                .unwrap_or_else(|| ("_".to_string(), Span::new(0, 0)));
            let mut segments = vec![NameExprSyntax {
                name: name.clone(),
                span,
            }];
            while self.at(&TokenKind::Dot)
                && matches!(self.peek_kind_n(1), Some(TokenKind::Ident(_)))
            {
                self.bump();
                let (segment, segment_span) = self
                    .expect_ident_with_span("expected type member name after `.`")
                    .unwrap_or_else(|| ("_".to_string(), Span::new(0, 0)));
                segments.push(NameExprSyntax {
                    name: segment,
                    span: segment_span,
                });
            }
            let callee_span = Span::new(
                segments
                    .first()
                    .map(|segment| segment.span.start)
                    .unwrap_or(span.start),
                segments
                    .last()
                    .map(|segment| segment.span.end)
                    .unwrap_or(span.end),
            );
            if self.at(&TokenKind::LParen) {
                let start = callee_span.start;
                self.bump();
                let mut args = Vec::new();
                self.skip_newlines();
                while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                    args.push(self.parse_expr().unwrap_or_else(|| {
                        ExprSyntax::Name(NameExprSyntax {
                            name: "_".to_string(),
                            span: Span::new(0, 0),
                        })
                    }));
                    if self.at(&TokenKind::Comma) {
                        self.bump();
                        self.skip_newlines();
                    } else {
                        break;
                    }
                }
                let end = self.current_span().end;
                self.expect(TokenKind::RParen, "expected `)` after type arguments");
                TypeSyntax::Call {
                    callee: segments,
                    callee_span,
                    args,
                    span: Span::new(start, end),
                }
            } else if segments.len() == 1 {
                TypeSyntax::Named { name, span }
            } else {
                TypeSyntax::Path {
                    segments,
                    span: callee_span,
                }
            }
        };

        if self.at(&TokenKind::Bang) {
            let start = type_span(&base).start;
            self.bump();
            let payload = self.parse_type();
            TypeSyntax::ErrorUnion {
                span: Span::new(start, type_span(&payload).end),
                error: Box::new(base),
                payload: Box::new(payload),
            }
        } else {
            base
        }
    }

    fn parse_proc_type(&mut self) -> TypeSyntax {
        let start = self.current_span().start;
        self.bump();
        self.expect(TokenKind::LParen, "expected `(` after `proc`");

        let mut params = Vec::new();
        let mut params_trailing_comma = false;
        self.skip_newlines();
        while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
            let Some((param_name, param_name_span)) =
                self.expect_ident_with_span("expected parameter name")
            else {
                break;
            };
            self.expect(TokenKind::Colon, "expected `:` after parameter name");
            let mutable = if self.at(&TokenKind::Mut) {
                self.bump();
                true
            } else {
                false
            };
            let ty = self.parse_type();
            params.push(ParamSyntax {
                mutable,
                name: param_name,
                name_span: param_name_span,
                ty,
            });

            if self.at(&TokenKind::Comma) {
                self.bump();
                params_trailing_comma = true;
                self.skip_newlines();
            } else {
                break;
            }
        }
        self.expect(TokenKind::RParen, "expected `)` after parameters");

        let return_type = if self.at_type_start() {
            Some(Box::new(self.parse_type()))
        } else {
            None
        };
        let end = return_type
            .as_ref()
            .map(|ty| type_span(ty).end)
            .unwrap_or_else(|| self.current_span().start);
        TypeSyntax::Proc {
            span: Span::new(start, end),
            params,
            params_trailing_comma,
            return_type,
        }
    }

    fn looks_like_binding(&self) -> bool {
        matches!(
            (self.current_kind(), self.peek_kind()),
            (
                TokenKind::Ident(_),
                Some(TokenKind::DoubleColon | TokenKind::ColonEqual | TokenKind::Colon)
            )
        )
    }

    fn looks_like_assignment(&self) -> bool {
        let mut idx = self.index;
        if !matches!(
            self.tokens.get(idx).map(|token| &token.kind),
            Some(TokenKind::Ident(_))
        ) {
            return false;
        }
        idx += 1;
        loop {
            match self.tokens.get(idx).map(|token| &token.kind) {
                Some(TokenKind::Caret) => idx += 1,
                Some(TokenKind::Dot) => {
                    idx += 1;
                    if !matches!(
                        self.tokens.get(idx).map(|token| &token.kind),
                        Some(TokenKind::Ident(_))
                    ) {
                        return false;
                    }
                    idx += 1;
                }
                Some(TokenKind::LBracket) => {
                    idx += 1;
                    let mut depth = 1usize;
                    while let Some(kind) = self.tokens.get(idx).map(|token| &token.kind) {
                        match kind {
                            TokenKind::LBracket => depth += 1,
                            TokenKind::RBracket => {
                                depth -= 1;
                                if depth == 0 {
                                    idx += 1;
                                    break;
                                }
                            }
                            TokenKind::Eof => return false,
                            _ => {}
                        }
                        idx += 1;
                    }
                    if depth != 0 {
                        return false;
                    }
                }
                _ => break,
            }
        }
        matches!(
            self.tokens.get(idx).map(|token| &token.kind),
            Some(TokenKind::Equal)
        )
    }

    fn at_type_start(&self) -> bool {
        matches!(
            self.current_kind(),
            TokenKind::Ident(_)
                | TokenKind::LBracket
                | TokenKind::Question
                | TokenKind::Caret
                | TokenKind::Proc
        )
    }

    fn skip_newlines(&mut self) {
        while self.at(&TokenKind::Newline) {
            self.bump();
        }
    }

    fn is_stmt_terminator(&self) -> bool {
        self.at(&TokenKind::Newline) || self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof)
    }

    fn expect_ident_with_span(&mut self, message: &str) -> Option<(String, Span)> {
        match self.current_kind() {
            TokenKind::Ident(name) => {
                let name = name.clone();
                let span = self.current_span();
                self.bump();
                Some((name, span))
            }
            _ => {
                self.error_here(message);
                None
            }
        }
    }

    fn expect_builtin_with_span(&mut self, message: &str) -> Option<(String, Span)> {
        match self.current_kind() {
            TokenKind::Builtin(name) => {
                let name = name.clone();
                let span = self.current_span();
                self.bump();
                Some((name, span))
            }
            _ => {
                self.error_here(message);
                None
            }
        }
    }

    fn expect(&mut self, expected: TokenKind, message: &str) {
        if self.at(&expected) {
            self.bump();
        } else {
            self.error_here(message);
        }
    }

    fn at(&self, kind: &TokenKind) -> bool {
        self.current_kind().same_variant(kind)
    }

    fn current_kind(&self) -> &TokenKind {
        &self.tokens[self.index].kind
    }

    fn current_span(&self) -> Span {
        self.tokens[self.index].span
    }

    fn peek_kind(&self) -> Option<&TokenKind> {
        self.tokens.get(self.index + 1).map(|token| &token.kind)
    }

    fn peek_kind_n(&self, offset: usize) -> Option<&TokenKind> {
        self.tokens
            .get(self.index + offset)
            .map(|token| &token.kind)
    }

    fn bump(&mut self) {
        if self.index < self.tokens.len().saturating_sub(1) {
            self.index += 1;
        }
    }

    fn error_here(&mut self, message: &str) {
        let span = self.tokens.get(self.index).map(|token| token.span);
        self.diagnostics.push(Diagnostic::error(message, span));
    }

    fn synchronize_item(&mut self) {
        while !self.at(&TokenKind::Eof) {
            if matches!(self.current_kind(), TokenKind::Ident(_))
                && matches!(self.peek_kind(), Some(TokenKind::DoubleColon))
            {
                break;
            }
            self.bump();
        }
    }

    fn synchronize_stmt(&mut self) {
        while !self.is_stmt_terminator() {
            self.bump();
        }
    }

    fn synchronize_brace(&mut self) {
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            self.bump();
        }
    }
}

impl TokenKind {
    fn same_variant(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

fn annotate_notes(source: &str, module: &mut ModuleSyntax) {
    for item in &mut module.items {
        match item {
            ItemSyntax::Directive(_) => {}
            ItemSyntax::Struct(item) => {
                item.note = extract_note_before(source, item.name_span);
                annotate_struct_member_notes(source, &mut item.members);
            }
            ItemSyntax::Tag(item) => {
                item.note = extract_note_before(source, item.name_span);
            }
            ItemSyntax::Error(item) => {
                item.note = extract_note_before(source, item.name_span);
            }
            ItemSyntax::Protocol(item) => {
                item.note = extract_note_before(source, item.name_span);
                for method in &mut item.methods {
                    method.note = extract_note_before(source, method.name_span);
                }
            }
            ItemSyntax::Const(item) => {
                item.note = extract_note_before(source, item.name_span);
            }
            ItemSyntax::Proc(item) => {
                item.note = extract_note_before(source, item.name_span);
                annotate_block_notes(source, &mut item.body);
            }
        }
    }
}

fn annotate_struct_member_notes(source: &str, members: &mut [StructMemberSyntax]) {
    for member in members {
        if let StructMemberSyntax::Item(item) = member {
            match item {
                ItemSyntax::Directive(_) => {}
                ItemSyntax::Struct(item) => {
                    item.note = extract_note_before(source, item.name_span);
                    annotate_struct_member_notes(source, &mut item.members);
                }
                ItemSyntax::Tag(item) => {
                    item.note = extract_note_before(source, item.name_span);
                }
                ItemSyntax::Error(item) => {
                    item.note = extract_note_before(source, item.name_span);
                }
                ItemSyntax::Protocol(item) => {
                    item.note = extract_note_before(source, item.name_span);
                    for method in &mut item.methods {
                        method.note = extract_note_before(source, method.name_span);
                    }
                }
                ItemSyntax::Const(item) => {
                    item.note = extract_note_before(source, item.name_span);
                }
                ItemSyntax::Proc(item) => {
                    item.note = extract_note_before(source, item.name_span);
                    annotate_block_notes(source, &mut item.body);
                }
            }
        }
    }
}

fn annotate_block_notes(source: &str, block: &mut BlockSyntax) {
    for statement in &mut block.statements {
        if let StmtSyntax::Binding(binding) = statement {
            binding.note = extract_note_before(source, binding.name_span);
        }
    }
}

fn extract_note_before(source: &str, span: Span) -> Option<Note> {
    let lines = source.lines().collect::<Vec<_>>();
    let mut starts = Vec::with_capacity(lines.len());
    let mut offset = 0usize;
    for line in &lines {
        starts.push(offset);
        offset += line.len() + 1;
    }

    let line_index = starts
        .iter()
        .enumerate()
        .rev()
        .find(|(_, start)| **start <= span.start)
        .map(|(index, _)| index)?;

    if line_index == 0 {
        return None;
    }

    let mut note = Vec::new();
    let mut index = line_index;
    while index > 0 {
        index -= 1;
        let trimmed = lines[index].trim_start();
        if let Some(comment) = trimmed.strip_prefix(';') {
            let comment = comment.strip_prefix(' ').unwrap_or(comment).to_string();
            note.push(comment);
            continue;
        }
        break;
    }

    if note.is_empty() {
        None
    } else {
        note.reverse();
        Some(note)
    }
}

fn type_span(ty: &TypeSyntax) -> Span {
    match ty {
        TypeSyntax::Named { span, .. } => *span,
        TypeSyntax::Path { span, .. } => *span,
        TypeSyntax::Call { span, .. } => *span,
        TypeSyntax::BuiltinCall { span, .. } => *span,
        TypeSyntax::Slice { span, .. }
        | TypeSyntax::UnknownArray { span, .. }
        | TypeSyntax::FixedArray { span, .. } => *span,
        TypeSyntax::Option { span, .. } => *span,
        TypeSyntax::ErrorUnion { span, .. } => *span,
        TypeSyntax::Pointer { span, .. } => *span,
        TypeSyntax::Proc { span, .. } => *span,
    }
}

fn syntax_expr_span(expr: &ExprSyntax) -> Span {
    match expr {
        ExprSyntax::Int(_, span)
        | ExprSyntax::Float(_, span)
        | ExprSyntax::Bool(_, span)
        | ExprSyntax::String(_, span)
        | ExprSyntax::ArrayValue(_, span)
        | ExprSyntax::StructType(_, span)
        | ExprSyntax::StructValue(_, _, span)
        | ExprSyntax::AddressOf(_, span)
        | ExprSyntax::Deref(_, span)
        | ExprSyntax::TagValue(_, _, span)
        | ExprSyntax::Index(_, _, span)
        | ExprSyntax::SliceRange { span, .. }
        | ExprSyntax::Not(_, span)
        | ExprSyntax::Try(_, span)
        | ExprSyntax::OrElse(_, _, span)
        | ExprSyntax::Catch { span, .. }
        | ExprSyntax::Neg(_, span)
        | ExprSyntax::Binary(_, _, _, span) => *span,
        ExprSyntax::Type(ty) => type_span(ty),
        ExprSyntax::Name(name) | ExprSyntax::InferredMember(name) => name.span,
        ExprSyntax::Builtin(name) => name.span,
        ExprSyntax::Field(_, field) => field.span,
        ExprSyntax::Call(callee, args) => args
            .last()
            .map(syntax_expr_span)
            .unwrap_or_else(|| syntax_expr_span(callee)),
    }
}

#[cfg(test)]
mod tests {
    use super::{ItemSyntax, StructMemberSyntax, parse};

    #[test]
    fn parses_name_first_items_and_bindings() {
        let source = r#"
            ; a comment
            Vec2 :: struct {
                x : i64,
                y : i64,
            }

            main :: proc (input: mut Vec2,) i64 {
                point : Vec2 = input
                value :: 1
                typed : i64 = value
                counter := 1
                counter = 2
                self_ty :: @This()
                point.x = value
                return value
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        assert_eq!(result.module.items.len(), 2);
        match &result.module.items[0] {
            ItemSyntax::Struct(item) => {
                assert_eq!(item.note, Some(vec!["a comment".to_string()]));
                assert_eq!(item.members.len(), 2);
            }
            _ => panic!("expected struct"),
        }
        match &result.module.items[1] {
            ItemSyntax::Proc(proc) => {
                assert!(proc.params[0].mutable);
                assert!(proc.params_trailing_comma);
                assert_eq!(proc.note, None);
                match &proc.body.statements[0] {
                    super::StmtSyntax::Binding(binding) => {
                        assert_eq!(binding.note, None);
                        assert!(binding.reassignable);
                        assert!(!binding.mutable);
                    }
                    _ => panic!("expected binding"),
                }
                match &proc.body.statements[3] {
                    super::StmtSyntax::Binding(binding) => {
                        assert!(binding.reassignable);
                        assert!(!binding.mutable);
                    }
                    _ => panic!("expected typed reassignable binding"),
                }
            }
            _ => panic!("expected proc"),
        }
    }

    #[test]
    fn parses_mutable_typed_binding_separately_from_reassignable_binding() {
        let source = r#"
            main :: proc() {
                owned : mut Vec2 = input
                reassignable : Vec2 = input
                readonly : Vec2 : input
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        let bindings = proc
            .body
            .statements
            .iter()
            .map(|statement| match statement {
                super::StmtSyntax::Binding(binding) => binding,
                _ => panic!("expected binding"),
            })
            .collect::<Vec<_>>();

        assert!(bindings[0].reassignable);
        assert!(bindings[0].mutable);
        assert!(bindings[1].reassignable);
        assert!(!bindings[1].mutable);
        assert!(!bindings[2].reassignable);
        assert!(!bindings[2].mutable);
    }

    #[test]
    fn attaches_leading_comment_blocks_to_bindings() {
        let source = r#"
            main :: proc () {
                ; first
                ; second
                value :: 1
            }
        "#;

        let result = parse(source);
        match &result.module.items[0] {
            ItemSyntax::Proc(proc) => match &proc.body.statements[0] {
                super::StmtSyntax::Binding(binding) => {
                    assert_eq!(
                        binding.note,
                        Some(vec!["first".to_string(), "second".to_string()])
                    );
                }
                _ => panic!("expected binding"),
            },
            _ => panic!("expected proc"),
        }
    }

    #[test]
    fn parses_nested_struct_members() {
        let source = r#"
            Vec2 :: struct {
                x : i64,
                zero :: proc() Vec2 {
                    return value
                }
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        match &result.module.items[0] {
            ItemSyntax::Struct(item) => {
                assert!(matches!(item.members[0], StructMemberSyntax::Field(_)));
                assert!(matches!(
                    item.members[1],
                    StructMemberSyntax::Item(ItemSyntax::Proc(_))
                ));
            }
            _ => panic!("expected struct"),
        }
    }

    #[test]
    fn parses_nested_tag_members() {
        let source = r#"
            Node :: struct {
                Kind :: tag {
                    leaf : void,
                }
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        match &result.module.items[0] {
            ItemSyntax::Struct(item) => {
                assert!(matches!(
                    item.members[0],
                    StructMemberSyntax::Item(ItemSyntax::Tag(_))
                ));
            }
            _ => panic!("expected struct"),
        }
    }

    #[test]
    fn parses_const_items_and_nested_const_members() {
        let source = r#"
            Name :: @This()

            Bar :: struct {
                Foo :: 42
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        assert!(matches!(result.module.items[0], ItemSyntax::Const(_)));
        match &result.module.items[1] {
            ItemSyntax::Struct(item) => {
                assert!(matches!(
                    item.members[0],
                    StructMemberSyntax::Item(ItemSyntax::Const(_))
                ));
            }
            _ => panic!("expected struct"),
        }
    }

    #[test]
    fn parses_import_calls_and_string_literals() {
        let source = r#"
            main :: proc() {
                std :: @import("std")
                debug :: std.debug
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        match &result.module.items[0] {
            ItemSyntax::Proc(proc) => match &proc.body.statements[0] {
                super::StmtSyntax::Binding(binding) => match &binding.value {
                    super::ExprSyntax::Call(callee, args) => {
                        assert!(matches!(callee.as_ref(), super::ExprSyntax::Builtin(_)));
                        assert!(matches!(args[0], super::ExprSyntax::String(_, _)));
                    }
                    _ => panic!("expected call"),
                },
                _ => panic!("expected binding"),
            },
            _ => panic!("expected proc"),
        }
    }

    #[test]
    fn parses_slice_and_pointer_types() {
        let source = r#"
            Buf :: struct {
                bytes : []u8,
                inline : [4]u8,
                head : ^i32,
            }

            main :: proc(
                input: []i64,
                unknown: [*]mut u8,
                inline: [3]i32,
                ptr: ^f32,
            ) string {
                view : []u8 : input
                values : [3]i32 : [1, 2, 3]
                return "ok"
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    }

    #[test]
    fn parses_negative_integer_literals() {
        let source = r#"
            main :: proc() i32 {
                value : i32 : -12
                return value
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    }

    #[test]
    fn parses_binary_operators_with_precedence() {
        let source = r#"
            main :: proc() i32 {
                value : i32 : 1 + 2 * 3
                same : bool : value == 7
                mask : i32 : value bAnd 7
                wrap : i32 : value +% 1
                return value
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    }

    #[test]
    fn parses_type_calls_and_anonymous_struct_type_exprs() {
        let source = r#"
            ArrayList :: comptime proc(T: type) type {
                return struct {
                    items: []T,
                    len: u64,
                }
            }

            main :: proc(list: ArrayList(i32)) u64 {
                return list.len
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(type_proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        assert!(type_proc.comptime);
        assert!(matches!(
            type_proc.params[0].ty,
            super::TypeSyntax::Named { ref name, .. } if name == "type"
        ));
        assert!(matches!(
            type_proc.return_type,
            Some(super::TypeSyntax::Named { ref name, .. }) if name == "type"
        ));
        let super::StmtSyntax::Return(Some(super::ExprSyntax::StructType(members, _))) =
            &type_proc.body.statements[0]
        else {
            panic!("expected anonymous struct return");
        };
        assert_eq!(members.len(), 2);

        let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
            panic!("expected proc");
        };
        assert!(matches!(
            main_proc.params[0].ty,
            super::TypeSyntax::Call { ref callee, ref args, .. }
                if callee.len() == 1 && callee[0].name == "ArrayList" && args.len() == 1
        ));
    }

    #[test]
    fn parses_proc_members_in_anonymous_struct_type_exprs() {
        let source = r#"
            ArrayList :: comptime proc(T: type) type {
                return struct {
                    size: u64,
                    items: []T,
                    first :: proc(self: ArrayList(T)) T {
                        return self.items.ptr[0]
                    }
                }
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(type_proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::Return(Some(super::ExprSyntax::StructType(members, _))) =
            &type_proc.body.statements[0]
        else {
            panic!("expected anonymous struct return");
        };
        assert!(matches!(
            members[2],
            StructMemberSyntax::Item(ItemSyntax::Proc(_))
        ));
    }

    #[test]
    fn parses_slice_index_expressions() {
        let source = r#"
            main :: proc(items: []i32) i32 {
                return items[0]
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::Return(Some(super::ExprSyntax::Index(_, _, _))) =
            &proc.body.statements[0]
        else {
            panic!("expected index expression");
        };
    }

    #[test]
    fn parses_comptime_proc_modifier() {
        let source = r#"
            Builder :: comptime proc(T: type, size: i32) type {
                return T
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        assert!(proc.comptime);
        assert_eq!(proc.params.len(), 2);
    }

    #[test]
    fn parses_type_calls_with_mixed_comptime_arguments() {
        let source = r#"
            main :: proc(list: Array(i32, 4)) u64 {
                return list.len
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        let super::TypeSyntax::Call {
            ref callee,
            ref args,
            ..
        } = proc.params[0].ty
        else {
            panic!("expected type call");
        };
        assert_eq!(callee.len(), 1);
        assert_eq!(callee[0].name, "Array");
        assert_eq!(args.len(), 2);
        assert!(matches!(args[0], super::ExprSyntax::Name(_)));
        assert!(matches!(args[1], super::ExprSyntax::Int(4, _)));
    }

    #[test]
    fn parses_qualified_type_calls() {
        let source = r#"
            main :: proc(pair: math.Pair(i32)) i32 {
                return pair.left
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        let super::TypeSyntax::Call {
            ref callee,
            ref args,
            ..
        } = proc.params[0].ty
        else {
            panic!("expected qualified type call");
        };
        assert_eq!(callee.len(), 2);
        assert_eq!(callee[0].name, "math");
        assert_eq!(callee[1].name, "Pair");
        assert_eq!(args.len(), 1);
    }

    #[test]
    fn parses_builtin_allocator_aware_type_constructors() {
        let source = r#"
            main :: proc(items: [](.c_alloc)mut i32, ptr: ^(.c_alloc)i32, text: [:0]u8, bytes: ^mut (.stack)u8) void {
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        assert!(matches!(
            proc.params[0].ty,
            super::TypeSyntax::Slice {
                allocator: Some(_),
                zero_terminated: false,
                mutable: true,
                ..
            }
        ));
        assert!(matches!(
            proc.params[1].ty,
            super::TypeSyntax::Pointer {
                allocator: Some(_),
                ..
            }
        ));
        assert!(matches!(
            proc.params[2].ty,
            super::TypeSyntax::Slice {
                allocator: None,
                zero_terminated: true,
                ..
            }
        ));
        assert!(matches!(
            proc.params[3].ty,
            super::TypeSyntax::Pointer {
                allocator: Some(_),
                mutable: true,
                ..
            }
        ));
    }

    #[test]
    fn parses_qualified_type_paths_and_wrappers() {
        let source = r#"
            main :: proc(
                node: ^math.List.Node,
                maybe: ?math.List.Node,
                result: math.ParseError!i32,
            ) void {
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        assert!(matches!(
            proc.params[0].ty,
            super::TypeSyntax::Pointer { ref pointee, .. }
                if matches!(
                    pointee.as_ref(),
                    super::TypeSyntax::Path { segments, .. }
                        if segments.iter().map(|segment| segment.name.as_str()).collect::<Vec<_>>()
                            == vec!["math", "List", "Node"]
                )
        ));
        assert!(matches!(
            proc.params[1].ty,
            super::TypeSyntax::Option { ref inner, .. }
                if matches!(
                    inner.as_ref(),
                    super::TypeSyntax::Path { segments, .. }
                        if segments.iter().map(|segment| segment.name.as_str()).collect::<Vec<_>>()
                            == vec!["math", "List", "Node"]
                )
        ));
        assert!(matches!(
            proc.params[2].ty,
            super::TypeSyntax::ErrorUnion { ref error, ref payload, .. }
                if matches!(
                    error.as_ref(),
                    super::TypeSyntax::Path { segments, .. }
                        if segments.iter().map(|segment| segment.name.as_str()).collect::<Vec<_>>()
                            == vec!["math", "ParseError"]
                ) && matches!(payload.as_ref(), super::TypeSyntax::Named { name, .. } if name == "i32")
        ));
    }

    #[test]
    fn parses_typed_struct_value_literals() {
        let source = r#"
            Vec2 :: struct {
                x : i32,
                y : i32,
            }

            main :: proc() i32 {
                point : Vec2 : Vec2.{
                    y: 2,
                    x: 1,
                }
                return point.x
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::Binding(binding) = &main_proc.body.statements[0] else {
            panic!("expected binding");
        };
        let super::ExprSyntax::StructValue(
            super::TypeSyntax::Named { ref name, .. },
            ref fields,
            _,
        ) = binding.value
        else {
            panic!("expected struct value literal");
        };
        assert_eq!(name, "Vec2");
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].name, "y");
        assert_eq!(fields[1].name, "x");
    }

    #[test]
    fn parses_match_statements() {
        let source = r#"
            main :: proc(value: bool) i32 {
                match value {
                    true => {
                        return 1
                    }
                    _ => {
                        return 0
                    }
                }
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(main_proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::Match(match_stmt) = &main_proc.body.statements[0] else {
            panic!("expected match statement");
        };
        assert_eq!(match_stmt.arms.len(), 2);
        assert!(matches!(
            match_stmt.arms[0].pattern,
            super::MatchPatternSyntax::Bool(true, _)
        ));
        assert!(matches!(
            match_stmt.arms[1].pattern,
            super::MatchPatternSyntax::Wildcard(_)
        ));
    }

    #[test]
    fn parses_for_range_and_slice_statements() {
        let source = r#"
            main :: proc(items: []string) i32 {
                for 0..<10 |index| {
                    value := index
                }
                for items |index, item| {
                    match item {
                        "x" => {
                            return 1
                        }
                        _ => {
                        }
                    }
                }
                return 0
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(main_proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::For(range_for) = &main_proc.body.statements[0] else {
            panic!("expected for statement");
        };
        assert!(matches!(
            range_for.source,
            super::ForSourceSyntax::Range {
                inclusive: false,
                ..
            }
        ));
        assert_eq!(range_for.bindings.len(), 1);

        let super::StmtSyntax::For(slice_for) = &main_proc.body.statements[1] else {
            panic!("expected slice for statement");
        };
        assert!(matches!(
            slice_for.source,
            super::ForSourceSyntax::Expr(super::ExprSyntax::Name(_))
        ));
        assert_eq!(slice_for.bindings.len(), 2);
    }

    #[test]
    fn parses_while_statements() {
        let source = r#"
            main :: proc() i32 {
                keep_going : bool = true
                while keep_going {
                    keep_going = false
                }
                return 0
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(main_proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::While(while_stmt) = &main_proc.body.statements[1] else {
            panic!("expected while statement");
        };
        assert!(matches!(while_stmt.condition, super::ExprSyntax::Name(_)));
    }

    #[test]
    fn parses_defer_blocks() {
        let source = r#"
            main :: proc() void {
                value : mut i32 = 1
                defer {
                    value = 2
                }
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(main_proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::Defer(block) = &main_proc.body.statements[1] else {
            panic!("expected defer statement");
        };
        assert_eq!(block.statements.len(), 1);
    }

    #[test]
    fn parses_break_and_continue() {
        let source = r#"
            main :: proc() void {
                while true {
                    continue
                    break
                }
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(main_proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::While(while_stmt) = &main_proc.body.statements[0] else {
            panic!("expected while statement");
        };
        assert!(matches!(
            while_stmt.body.statements[0],
            super::StmtSyntax::Continue(_)
        ));
        assert!(matches!(
            while_stmt.body.statements[1],
            super::StmtSyntax::Break(_)
        ));
    }

    #[test]
    fn parses_option_types_and_match_patterns() {
        let source = r#"
            Node :: struct {
                next : ?^Node,
            }

            main :: proc(value: ?i32) i32 {
                match value {
                    Some(item) => {
                        return item
                    }
                    None => {
                        return 0
                    }
                }
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Struct(node) = &result.module.items[0] else {
            panic!("expected struct");
        };
        assert!(matches!(
            node.members[0],
            StructMemberSyntax::Field(super::FieldSyntax {
                ty: super::TypeSyntax::Option { .. },
                ..
            })
        ));

        let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
            panic!("expected proc");
        };
        assert!(matches!(
            main_proc.params[0].ty,
            super::TypeSyntax::Option { .. }
        ));
        let super::StmtSyntax::Match(match_stmt) = &main_proc.body.statements[0] else {
            panic!("expected match");
        };
        assert!(matches!(
            match_stmt.arms[0].pattern,
            super::MatchPatternSyntax::OptionSome {
                binding: super::OptionPatternBindingSyntax::Name(_, _),
                ..
            }
        ));
        assert!(matches!(
            match_stmt.arms[1].pattern,
            super::MatchPatternSyntax::OptionNone(_)
        ));
    }

    #[test]
    fn parses_tag_declarations_constructors_and_patterns() {
        let source = r#"
            MyTag :: tag {
                num : i32,
                float : f32,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.num{7}
                match value {
                    .num |item| => {
                        return item
                    }
                    .float |_| => {
                        return 0
                    }
                }
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Tag(tag) = &result.module.items[0] else {
            panic!("expected tag");
        };
        assert_eq!(tag.variants.len(), 2);
        let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::Binding(binding) = &main_proc.body.statements[0] else {
            panic!("expected binding");
        };
        assert!(matches!(
            binding.value,
            super::ExprSyntax::TagValue(_, _, _)
        ));
        let super::StmtSyntax::Match(match_stmt) = &main_proc.body.statements[1] else {
            panic!("expected match");
        };
        assert!(matches!(
            match_stmt.arms[0].pattern,
            super::MatchPatternSyntax::TagVariant { ref name, binding: Some(_), .. } if name == "num"
        ));
        assert!(matches!(
            match_stmt.arms[1].pattern,
            super::MatchPatternSyntax::TagVariant { ref name, binding: Some(_), .. } if name == "float"
        ));
    }

    #[test]
    fn parses_empty_tag_variant_construction_and_pattern() {
        let source = r#"
            MyTag :: tag {
                empty : void,
                int : i32,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.empty{}
                match value {
                    .empty => {
                        return 0
                    }
                    .int |item| => {
                        return item
                    }
                }
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::Binding(binding) = &main_proc.body.statements[0] else {
            panic!("expected binding");
        };
        assert!(matches!(
            binding.value,
            super::ExprSyntax::TagValue(_, None, _)
        ));
        let super::StmtSyntax::Match(match_stmt) = &main_proc.body.statements[1] else {
            panic!("expected match");
        };
        assert!(matches!(
            match_stmt.arms[0].pattern,
            super::MatchPatternSyntax::TagVariant { ref name, binding: None, .. } if name == "empty"
        ));
    }

    #[test]
    fn parses_error_declarations_and_bare_variant_values() {
        let source = r#"
            MyError :: error {
                not_found,
                bad_input,
            }

            main :: proc() MyError {
                return MyError.not_found
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Error(error) = &result.module.items[0] else {
            panic!("expected error item");
        };
        assert_eq!(error.variants.len(), 2);
        let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::Return(Some(super::ExprSyntax::Field(_, field))) =
            &main_proc.body.statements[0]
        else {
            panic!("expected bare error variant field expression");
        };
        assert_eq!(field.name, "not_found");
    }

    #[test]
    fn parses_protocol_declarations() {
        let result = parse(
            r#"
            Writer :: protocol {
                write :: proc(bytes: []u8) u64
                flush :: proc() void
            }

            copy :: proc(T: @conforms(Writer)) void {
            }
            "#,
        );
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Protocol(protocol) = &result.module.items[0] else {
            panic!("expected protocol");
        };
        assert_eq!(protocol.name, "Writer");
        assert_eq!(protocol.methods.len(), 2);
        assert_eq!(protocol.methods[0].name, "write");
        assert_eq!(protocol.methods[0].params.len(), 1);
        assert!(protocol.methods[0].body.statements.is_empty());
        assert_eq!(protocol.methods[1].name, "flush");
        let ItemSyntax::Proc(proc) = &result.module.items[1] else {
            panic!("expected proc");
        };
        assert!(matches!(
            proc.params[0].ty,
            super::TypeSyntax::BuiltinCall { .. }
        ));
    }

    #[test]
    fn parses_direct_tag_constructors_in_match_scrutinees() {
        let source = r#"
            MyTag :: tag {
                num : i32,
                empty : void,
            }

            main :: proc() i32 {
                match MyTag.num{7} {
                    .num |item| => {
                        return item
                    }
                    .empty => {
                        return 0
                    }
                }
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::Match(match_stmt) = &main_proc.body.statements[0] else {
            panic!("expected match");
        };
        assert!(matches!(
            match_stmt.value,
            super::ExprSyntax::TagValue(_, _, _)
        ));
    }

    #[test]
    fn parses_error_union_types() {
        let source = r#"
            MyError :: error {
                not_found,
            }

            parse :: proc() MyError!i32 {
                return 0
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(proc) = &result.module.items[1] else {
            panic!("expected proc");
        };
        assert!(matches!(
            proc.return_type,
            Some(super::TypeSyntax::ErrorUnion { .. })
        ));
    }

    #[test]
    fn rejects_old_typed_mutable_binding_syntax() {
        let source = r#"
            main :: proc() {
                count : mut i32 : 0
            }
        "#;

        let result = parse(source);
        assert!(!result.diagnostics.is_empty());
    }

    #[test]
    fn parses_try_catch_and_give() {
        let source = r#"
            MyError :: error {
                not_found,
            }

            main :: proc() i32 {
                value := try parse()
                other := parse() catch |err| {
                    match err {
                        .not_found => {
                            give 2
                        }
                    }
                }
                return other
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(proc) = &result.module.items[1] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::Binding(first) = &proc.body.statements[0] else {
            panic!("expected binding");
        };
        assert!(matches!(first.value, super::ExprSyntax::Try(_, _)));
        let super::StmtSyntax::Binding(second) = &proc.body.statements[1] else {
            panic!("expected binding");
        };
        let super::ExprSyntax::Catch { block, .. } = &second.value else {
            panic!("expected catch");
        };
        assert!(matches!(block.statements[0], super::StmtSyntax::Match(_)));
    }

    #[test]
    fn parses_orelse() {
        let source = r#"
            main :: proc() i32 {
                maybe : ?i32 = None
                value := maybe orelse 2
                return value
            }
        "#;

        let result = parse(source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::Binding(binding) = &proc.body.statements[1] else {
            panic!("expected binding");
        };
        assert!(matches!(binding.value, super::ExprSyntax::OrElse(_, _, _)));
    }

    #[test]
    fn parses_indexed_assignment_targets() {
        let source = "main :: proc() { items[0] = 1 }";
        let parsed = parse(source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let super::ItemSyntax::Proc(proc) = &parsed.module.items[0] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::Assign(assign) = &proc.body.statements[0] else {
            panic!("expected assignment");
        };
        assert!(matches!(
            assign.target.projections.as_slice(),
            [super::PlaceProjectionSyntax::Index(
                super::ExprSyntax::Int(0, _),
                _
            )]
        ));
    }

    #[test]
    fn parses_not_and_rotate_operators() {
        let source = "main :: proc() { value := not false bRotL 1 }";
        let parsed = parse(source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    }

    #[test]
    fn parses_float_literals_and_ordered_comparisons() {
        let source = r#"
            main :: proc() {
                edge : bool = 1.0 <. 2.0
                sum : f32 = 0.5 +. 1.5 *. 2.0
            }
        "#;
        let parsed = parse(source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let ItemSyntax::Proc(proc) = &parsed.module.items[0] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::Binding(first) = &proc.body.statements[0] else {
            panic!("expected first binding");
        };
        assert!(matches!(
            first.value,
            super::ExprSyntax::Binary(_, super::BinaryOpSyntax::FloatLt, _, _)
        ));
        let super::StmtSyntax::Binding(second) = &proc.body.statements[1] else {
            panic!("expected second binding");
        };
        assert!(matches!(
            second.value,
            super::ExprSyntax::Binary(_, super::BinaryOpSyntax::FloatAdd, _, _)
        ));
    }

    #[test]
    fn parses_extern_proc_signature_type() {
        let source = r#"puts :: @extern(.c, "puts", proc(value: ^u8) i32)"#;
        let parsed = parse(source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let ItemSyntax::Const(item) = &parsed.module.items[0] else {
            panic!("expected const");
        };
        let super::ExprSyntax::Call(_, args) = &item.value else {
            panic!("expected call");
        };
        assert!(matches!(
            args[2],
            super::ExprSyntax::Type(super::TypeSyntax::Proc { .. })
        ));
    }

    #[test]
    fn parses_cast_builtin_type_argument() {
        let source = r#"value :: @ptrCast([*]mut i32, items)"#;
        let parsed = parse(source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let ItemSyntax::Const(item) = &parsed.module.items[0] else {
            panic!("expected const");
        };
        let super::ExprSyntax::Call(_, args) = &item.value else {
            panic!("expected call");
        };
        assert!(matches!(
            args[0],
            super::ExprSyntax::Type(super::TypeSyntax::UnknownArray { .. })
        ));
    }

    #[test]
    fn parses_top_level_builtin_directive_item() {
        let source = r#"@linkSystemLibrary(.linux, "m")"#;
        let parsed = parse(source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        assert!(matches!(
            parsed.module.items[0],
            super::ItemSyntax::Directive(super::DirectiveSyntax { .. })
        ));
    }
}
