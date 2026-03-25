use ysa_diagnostics::{Diagnostic, Span};

pub type Note = Vec<String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleSyntax {
    pub package: Option<String>,
    pub items: Vec<ItemSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemSyntax {
    Struct(StructSyntax),
    Proc(ProcSyntax),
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
pub struct FieldSyntax {
    pub name: String,
    pub name_span: Span,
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
    Return(Option<ExprSyntax>),
    Expr(ExprSyntax),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingSyntax {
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructValueFieldSyntax {
    pub name: String,
    pub name_span: Span,
    pub value: ExprSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExprSyntax {
    Int(i64),
    Bool(bool),
    String(String, Span),
    StructType(Vec<FieldSyntax>, Span),
    StructValue(TypeSyntax, Vec<StructValueFieldSyntax>, Span),
    Name(NameExprSyntax),
    Builtin(BuiltinExprSyntax),
    AddressOf(Box<ExprSyntax>, Span),
    Deref(Box<ExprSyntax>, Span),
    Field(Box<ExprSyntax>, NameExprSyntax),
    Call(Box<ExprSyntax>, Vec<ExprSyntax>),
    Neg(Box<ExprSyntax>, Span),
    Binary(Box<ExprSyntax>, BinaryOpSyntax, Box<ExprSyntax>, Span),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOpSyntax {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    AddWrap,
    SubWrap,
    MulWrap,
    BitAnd,
    BitOr,
    BitXor,
    BitShl,
    BitShr,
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
    Call {
        callee: String,
        callee_span: Span,
        args: Vec<ExprSyntax>,
        span: Span,
    },
    Slice {
        span: Span,
        element: Box<TypeSyntax>,
    },
    Pointer {
        span: Span,
        mutable: bool,
        pointee: Box<TypeSyntax>,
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
    Proc,
    Struct,
    Return,
    Mut,
    True,
    False,
    Ident(String),
    Builtin(String),
    String(String),
    Int(i64),
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Colon,
    DoubleColon,
    ColonEqual,
    FatArrow,
    Pipe,
    DotDotLt,
    DotDotEqual,
    Plus,
    PlusWrap,
    Star,
    StarWrap,
    Slash,
    Percent,
    Minus,
    MinusWrap,
    Comma,
    Dot,
    Caret,
    Equal,
    BAnd,
    BOr,
    BXor,
    BShl,
    BShr,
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
                ',' => tokens.push(self.simple_token(TokenKind::Comma)),
                '+' if self.peek_next() == Some('%') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::PlusWrap,
                        span: Span::new(start, self.pos),
                    });
                }
                '+' => tokens.push(self.simple_token(TokenKind::Plus)),
                '*' if self.peek_next() == Some('%') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::StarWrap,
                        span: Span::new(start, self.pos),
                    });
                }
                '*' => tokens.push(self.simple_token(TokenKind::Star)),
                '/' => tokens.push(self.simple_token(TokenKind::Slash)),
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
                '.' => tokens.push(self.simple_token(TokenKind::Dot)),
                '-' if self.peek_next() == Some('%') => {
                    let start = self.pos;
                    self.pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::MinusWrap,
                        span: Span::new(start, self.pos),
                    });
                }
                '-' => tokens.push(self.simple_token(TokenKind::Minus)),
                '^' => tokens.push(self.simple_token(TokenKind::Caret)),
                '|' => tokens.push(self.simple_token(TokenKind::Pipe)),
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
            "struct" => TokenKind::Struct,
            "return" => TokenKind::Return,
            "mut" => TokenKind::Mut,
            "true" => TokenKind::True,
            "false" => TokenKind::False,
            "bAnd" => TokenKind::BAnd,
            "bOr" => TokenKind::BOr,
            "bXor" => TokenKind::BXor,
            "bShl" => TokenKind::BShl,
            "bShr" => TokenKind::BShr,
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
            TokenKind::Struct => {
                self.error_here("`comptime` is only allowed before `proc`");
                None
            }
            TokenKind::Proc => Some(ItemSyntax::Proc(self.parse_proc(name, name_span, comptime))),
            _ => {
                self.error_here("expected `struct`, `proc`, or `comptime proc` after `::`");
                None
            }
        }
    }

    fn parse_struct(&mut self, name: String, name_span: Span) -> StructSyntax {
        self.bump();
        self.expect(TokenKind::LBrace, "expected `{` after `struct`");
        self.skip_newlines();

        let mut members = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let Some((member_name, member_name_span)) =
                self.expect_ident_with_span("expected member name")
            else {
                self.synchronize_brace();
                break;
            };

            match self.current_kind() {
                TokenKind::Colon => {
                    self.bump();
                    let ty = self.parse_type();
                    members.push(StructMemberSyntax::Field(FieldSyntax {
                        name: member_name,
                        name_span: member_name_span,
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
                        TokenKind::Struct => {
                            self.error_here("`comptime` is only allowed before `proc`");
                            self.synchronize_brace();
                            break;
                        }
                        TokenKind::Proc => {
                            members.push(StructMemberSyntax::Item(ItemSyntax::Proc(
                                self.parse_proc(member_name, member_name_span, comptime),
                            )))
                        }
                        _ => {
                            self.error_here(
                                "expected `struct`, `proc`, or `comptime proc` after `::`",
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

    fn parse_proc(&mut self, name: String, name_span: Span, comptime: bool) -> ProcSyntax {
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

        let body = self.parse_block();
        ProcSyntax {
            name,
            name_span,
            note: None,
            comptime,
            params,
            params_trailing_comma,
            return_type,
            body,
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
        let value = self.parse_expr()?;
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
        let condition = self.parse_expr()?;
        self.skip_newlines();
        let body = self.parse_block();
        Some(WhileSyntax { condition, body })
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
                    "expected `true`, `false`, integer, string, or `_` in match pattern",
                );
                None
            }
        }
    }

    fn parse_binding(&mut self) -> Option<BindingSyntax> {
        let (name, name_span) = self.expect_ident_with_span("expected binding name")?;
        let (mutable, ty) = match self.current_kind() {
            TokenKind::DoubleColon => {
                self.bump();
                (false, None)
            }
            TokenKind::ColonEqual => {
                self.bump();
                (true, None)
            }
            TokenKind::Colon => {
                self.bump();
                let ty = self.parse_type();
                let mutable = match self.current_kind() {
                    TokenKind::Colon => {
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
                (mutable, Some(ty))
            }
            _ => {
                self.error_here("expected `::`, `:=`, or `: type :`/`: type =` binding syntax");
                return None;
            }
        };

        let value = self.parse_expr()?;
        Some(BindingSyntax {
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
            break;
        }
        Some(PlaceSyntax {
            root,
            root_span,
            projections,
        })
    }

    fn parse_expr(&mut self) -> Option<ExprSyntax> {
        self.parse_bitwise_expr()
    }

    fn parse_bitwise_expr(&mut self) -> Option<ExprSyntax> {
        let mut expr = self.parse_add_expr()?;
        while let Some(op) = self.current_bitwise_op() {
            let span = self.current_span();
            self.bump();
            let rhs = self.parse_add_expr()?;
            expr = ExprSyntax::Binary(Box::new(expr), op, Box::new(rhs), span);
        }
        Some(expr)
    }

    fn parse_add_expr(&mut self) -> Option<ExprSyntax> {
        let mut expr = self.parse_mul_expr()?;
        while let Some(op) = self.current_add_op() {
            let span = self.current_span();
            self.bump();
            let rhs = self.parse_mul_expr()?;
            expr = ExprSyntax::Binary(Box::new(expr), op, Box::new(rhs), span);
        }
        Some(expr)
    }

    fn parse_mul_expr(&mut self) -> Option<ExprSyntax> {
        let mut expr = self.parse_unary_expr()?;
        while let Some(op) = self.current_mul_op() {
            let span = self.current_span();
            self.bump();
            let rhs = self.parse_unary_expr()?;
            expr = ExprSyntax::Binary(Box::new(expr), op, Box::new(rhs), span);
        }
        Some(expr)
    }

    fn parse_unary_expr(&mut self) -> Option<ExprSyntax> {
        if self.at(&TokenKind::Minus) {
            let span = self.current_span();
            self.bump();
            let expr = self.parse_unary_expr()?;
            return Some(ExprSyntax::Neg(Box::new(expr), span));
        }

        if self.at(&TokenKind::Caret) {
            let span = self.current_span();
            self.bump();
            let expr = self.parse_unary_expr()?;
            return Some(ExprSyntax::AddressOf(Box::new(expr), span));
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
                self.bump();
                ExprSyntax::Int(value)
            }
            TokenKind::True => {
                self.bump();
                ExprSyntax::Bool(true)
            }
            TokenKind::False => {
                self.bump();
                ExprSyntax::Bool(false)
            }
            TokenKind::String(value) => {
                let value = value.clone();
                let span = self.current_span();
                self.bump();
                ExprSyntax::String(value, span)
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
            TokenKind::Struct => {
                let start = self.current_span().start;
                self.bump();
                self.expect(TokenKind::LBrace, "expected `{` after `struct`");
                self.skip_newlines();
                let mut fields = Vec::new();
                while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                    let Some((name, name_span)) =
                        self.expect_ident_with_span("expected field name in anonymous struct")
                    else {
                        break;
                    };
                    self.expect(TokenKind::Colon, "expected `:` after field name");
                    let ty = self.parse_type();
                    fields.push(FieldSyntax {
                        name,
                        name_span,
                        ty,
                    });
                    if self.at(&TokenKind::Comma) {
                        self.bump();
                        self.skip_newlines();
                    } else {
                        break;
                    }
                }
                let end = self.current_span().end;
                self.expect(
                    TokenKind::RBrace,
                    "expected `}` after anonymous struct fields",
                );
                ExprSyntax::StructType(fields, Span::new(start, end))
            }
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
            if self.at(&TokenKind::LParen) {
                self.bump();
                let mut args = Vec::new();
                self.skip_newlines();
                while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                    args.push(self.parse_expr()?);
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
            break;
        }

        Some(expr)
    }

    fn try_parse_struct_value_expr(&mut self) -> Option<ExprSyntax> {
        let start = self.index;
        let ty = self.parse_type();
        if !self.at(&TokenKind::Dot) || self.peek_kind_n(1) != Some(&TokenKind::LBrace) {
            self.index = start;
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
            TokenKind::PlusWrap => Some(BinaryOpSyntax::AddWrap),
            TokenKind::MinusWrap => Some(BinaryOpSyntax::SubWrap),
            _ => None,
        }
    }

    fn current_mul_op(&self) -> Option<BinaryOpSyntax> {
        match self.current_kind() {
            TokenKind::Star => Some(BinaryOpSyntax::Mul),
            TokenKind::Slash => Some(BinaryOpSyntax::Div),
            TokenKind::Percent => Some(BinaryOpSyntax::Rem),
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
            _ => None,
        }
    }

    fn parse_type(&mut self) -> TypeSyntax {
        if self.at(&TokenKind::LBracket) {
            let start = self.current_span().start;
            self.bump();
            self.expect(TokenKind::RBracket, "expected `]` in slice type");
            let element = self.parse_type();
            let end = type_span(&element).end;
            return TypeSyntax::Slice {
                span: Span::new(start, end),
                element: Box::new(element),
            };
        }
        if self.at(&TokenKind::Caret) {
            let start = self.current_span().start;
            self.bump();
            let mutable = if self.at(&TokenKind::Mut) {
                self.bump();
                true
            } else {
                false
            };
            let pointee = self.parse_type();
            let end = type_span(&pointee).end;
            return TypeSyntax::Pointer {
                span: Span::new(start, end),
                mutable,
                pointee: Box::new(pointee),
            };
        }
        let (name, span) = self
            .expect_ident_with_span("expected type name")
            .unwrap_or_else(|| ("_".to_string(), Span::new(0, 0)));
        if self.at(&TokenKind::LParen) {
            let start = span.start;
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
                callee: name,
                callee_span: span,
                args,
                span: Span::new(start, end),
            }
        } else {
            TypeSyntax::Named { name, span }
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
            TokenKind::Ident(_) | TokenKind::LBracket | TokenKind::Caret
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

    fn expect_ident(&mut self, message: &str) -> Option<String> {
        self.expect_ident_with_span(message).map(|(name, _)| name)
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
            ItemSyntax::Struct(item) => {
                item.note = extract_note_before(source, item.name_span);
                annotate_struct_member_notes(source, &mut item.members);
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
                ItemSyntax::Struct(item) => {
                    item.note = extract_note_before(source, item.name_span);
                    annotate_struct_member_notes(source, &mut item.members);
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
        TypeSyntax::Call { span, .. } => *span,
        TypeSyntax::Slice { span, .. } => *span,
        TypeSyntax::Pointer { span, .. } => *span,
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
                x : isize,
                y : isize,
            }

            main :: proc (input: mut Vec2,) isize {
                point : Vec2 = input
                value :: 1
                typed : isize : value
                counter := 1
                counter = 2
                self_ty :: @Self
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
                    }
                    _ => panic!("expected binding"),
                }
            }
            _ => panic!("expected proc"),
        }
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
                x : isize,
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
                head : ^i32,
            }

            main :: proc(
                input: []i64,
                ptr: ^f32,
            ) string {
                view : []u8 : input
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
                    len: usize,
                }
            }

            main :: proc(list: ArrayList(i32)) usize {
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
        let super::StmtSyntax::Return(Some(super::ExprSyntax::StructType(fields, _))) =
            &type_proc.body.statements[0]
        else {
            panic!("expected anonymous struct return");
        };
        assert_eq!(fields.len(), 2);

        let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
            panic!("expected proc");
        };
        assert!(matches!(
            main_proc.params[0].ty,
            super::TypeSyntax::Call { ref callee, ref args, .. }
                if callee == "ArrayList" && args.len() == 1
        ));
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
            main :: proc(list: Array(i32, 4)) usize {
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
        assert_eq!(callee, "Array");
        assert_eq!(args.len(), 2);
        assert!(matches!(args[0], super::ExprSyntax::Name(_)));
        assert!(matches!(args[1], super::ExprSyntax::Int(4)));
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
    fn rejects_old_typed_mutable_binding_syntax() {
        let source = r#"
            main :: proc() {
                count : mut i32 : 0
            }
        "#;

        let result = parse(source);
        assert!(!result.diagnostics.is_empty());
    }
}
