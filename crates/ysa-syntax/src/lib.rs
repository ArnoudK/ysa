use smallvec::SmallVec;
use ysa_diagnostics::{Diagnostic, Span};

pub type Note = SmallVec<[String; 2]>;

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
    pub kind: BuiltinKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BuiltinKind {
    WithGc,
    CreateGc,
    GcAllocator,
    GcCollect,
    CreateAlloc,
    Null,
    CompileError,
    IntCast,
    Truncate,
    PtrCast,
    MemCopy,
    MemCopyN,
    MemSet,
    AllocatorCreate,
    AllocatorAlloc,
    AllocatorRealloc,
    AllocatorFree,
    Extern,
    Target,
    SystemLibrary,
    JsModule,
    LinkSet,
    This,
    Import,
    Conforms,
    InternalTypeExpr,
    InternalTypeArg,
    Unknown(String),
}

impl BuiltinKind {
    pub fn from_name(name: &str) -> Self {
        match name {
            "withGC" => Self::WithGc,
            "createGC" => Self::CreateGc,
            "$gc.allocator" => Self::GcAllocator,
            "$gc.collect" => Self::GcCollect,
            "createAlloc" => Self::CreateAlloc,
            "null" => Self::Null,
            "compileError" => Self::CompileError,
            "intCast" => Self::IntCast,
            "truncate" => Self::Truncate,
            "ptrCast" => Self::PtrCast,
            "memCopy" => Self::MemCopy,
            "memCopyN" => Self::MemCopyN,
            "memSet" => Self::MemSet,
            "$allocator.create" => Self::AllocatorCreate,
            "$allocator.alloc" => Self::AllocatorAlloc,
            "$allocator.realloc" => Self::AllocatorRealloc,
            "$allocator.free" => Self::AllocatorFree,
            "extern" => Self::Extern,
            "target" => Self::Target,
            "systemLibrary" => Self::SystemLibrary,
            "jsModule" => Self::JsModule,
            "linkSet" => Self::LinkSet,
            "This" => Self::This,
            "import" => Self::Import,
            "conforms" => Self::Conforms,
            "__type_expr" => Self::InternalTypeExpr,
            "__type_arg" => Self::InternalTypeArg,
            _ => Self::Unknown(name.to_string()),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::WithGc => "withGC",
            Self::CreateGc => "createGC",
            Self::GcAllocator => "$gc.allocator",
            Self::GcCollect => "$gc.collect",
            Self::CreateAlloc => "createAlloc",
            Self::Null => "null",
            Self::CompileError => "compileError",
            Self::IntCast => "intCast",
            Self::Truncate => "truncate",
            Self::PtrCast => "ptrCast",
            Self::MemCopy => "memCopy",
            Self::MemCopyN => "memCopyN",
            Self::MemSet => "memSet",
            Self::AllocatorCreate => "$allocator.create",
            Self::AllocatorAlloc => "$allocator.alloc",
            Self::AllocatorRealloc => "$allocator.realloc",
            Self::AllocatorFree => "$allocator.free",
            Self::Extern => "extern",
            Self::Target => "target",
            Self::SystemLibrary => "systemLibrary",
            Self::JsModule => "jsModule",
            Self::LinkSet => "linkSet",
            Self::This => "This",
            Self::Import => "import",
            Self::Conforms => "conforms",
            Self::InternalTypeExpr => "__type_expr",
            Self::InternalTypeArg => "__type_arg",
            Self::Unknown(name) => name,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuiltinTypeSyntax {
    Type,
    Allocator,
    Gc,
    Abi,
    Target,
    TargetKind,
    TargetArch,
    TargetOs,
    Link,
    LinkSet,
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    String,
    Unit,
}

impl BuiltinTypeSyntax {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Type => "type",
            Self::Allocator => "Allocator",
            Self::Gc => "GC",
            Self::Abi => "Abi",
            Self::Target => "Target",
            Self::TargetKind => "TargetKind",
            Self::TargetArch => "TargetArch",
            Self::TargetOs => "TargetOs",
            Self::Link => "Link",
            Self::LinkSet => "LinkSet",
            Self::Bool => "bool",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::String => "string",
            Self::Unit => "void",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeSyntax {
    Builtin {
        kind: BuiltinTypeSyntax,
        span: Span,
    },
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

#[derive(Clone, Copy)]
enum BinaryPrecedence {
    Compare,
    Bitwise,
    Add,
    Mul,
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
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_bitwise_expr,
            BinaryPrecedence::Compare,
            true,
        )
    }

    fn parse_bitwise_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_add_expr,
            BinaryPrecedence::Bitwise,
            false,
        )
    }

    fn parse_add_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_mul_expr,
            BinaryPrecedence::Add,
            false,
        )
    }

    fn parse_mul_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_unary_expr,
            BinaryPrecedence::Mul,
            false,
        )
    }

    fn parse_binary_expr(
        &mut self,
        allow_tag_value: bool,
        parse_operand: fn(&mut Self, bool) -> Option<ExprSyntax>,
        precedence: BinaryPrecedence,
        whole_expr_span: bool,
    ) -> Option<ExprSyntax> {
        let mut expr = parse_operand(self, allow_tag_value)?;
        while let Some(op) = self.current_binary_op(precedence) {
            let operator_span = self.current_span();
            self.bump();
            let rhs = parse_operand(self, allow_tag_value)?;
            let span = if whole_expr_span {
                Span::new(syntax_expr_span(&expr).start, syntax_expr_span(&rhs).end)
            } else {
                operator_span
            };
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
                let kind = BuiltinKind::from_name(&name);
                let span = self.current_span();
                self.bump();
                ExprSyntax::Builtin(BuiltinExprSyntax { name, kind, span })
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
                        && matches!(
                            &expr,
                            ExprSyntax::Builtin(BuiltinExprSyntax {
                                kind: BuiltinKind::IntCast
                                    | BuiltinKind::Truncate
                                    | BuiltinKind::PtrCast
                                    | BuiltinKind::Null,
                                ..
                            })
                        )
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

    fn current_binary_op(&self, precedence: BinaryPrecedence) -> Option<BinaryOpSyntax> {
        match (precedence, self.current_kind()) {
            (BinaryPrecedence::Compare, TokenKind::EqualEqual) => Some(BinaryOpSyntax::Eq),
            (BinaryPrecedence::Compare, TokenKind::Less) => Some(BinaryOpSyntax::Lt),
            (BinaryPrecedence::Compare, TokenKind::LessEqual) => Some(BinaryOpSyntax::Le),
            (BinaryPrecedence::Compare, TokenKind::Greater) => Some(BinaryOpSyntax::Gt),
            (BinaryPrecedence::Compare, TokenKind::GreaterEqual) => Some(BinaryOpSyntax::Ge),
            (BinaryPrecedence::Compare, TokenKind::EqualEqualDot) => Some(BinaryOpSyntax::FloatEq),
            (BinaryPrecedence::Compare, TokenKind::LessDot) => Some(BinaryOpSyntax::FloatLt),
            (BinaryPrecedence::Compare, TokenKind::LessEqualDot) => Some(BinaryOpSyntax::FloatLe),
            (BinaryPrecedence::Compare, TokenKind::GreaterDot) => Some(BinaryOpSyntax::FloatGt),
            (BinaryPrecedence::Compare, TokenKind::GreaterEqualDot) => {
                Some(BinaryOpSyntax::FloatGe)
            }
            (BinaryPrecedence::Bitwise, TokenKind::BAnd) => Some(BinaryOpSyntax::BitAnd),
            (BinaryPrecedence::Bitwise, TokenKind::BOr) => Some(BinaryOpSyntax::BitOr),
            (BinaryPrecedence::Bitwise, TokenKind::BXor) => Some(BinaryOpSyntax::BitXor),
            (BinaryPrecedence::Bitwise, TokenKind::BShl) => Some(BinaryOpSyntax::BitShl),
            (BinaryPrecedence::Bitwise, TokenKind::BShr) => Some(BinaryOpSyntax::BitShr),
            (BinaryPrecedence::Bitwise, TokenKind::BRotL) => Some(BinaryOpSyntax::BitRotL),
            (BinaryPrecedence::Bitwise, TokenKind::BRotR) => Some(BinaryOpSyntax::BitRotR),
            (BinaryPrecedence::Add, TokenKind::Plus) => Some(BinaryOpSyntax::Add),
            (BinaryPrecedence::Add, TokenKind::Minus) => Some(BinaryOpSyntax::Sub),
            (BinaryPrecedence::Add, TokenKind::PlusDot) => Some(BinaryOpSyntax::FloatAdd),
            (BinaryPrecedence::Add, TokenKind::MinusDot) => Some(BinaryOpSyntax::FloatSub),
            (BinaryPrecedence::Add, TokenKind::PlusWrap) => Some(BinaryOpSyntax::AddWrap),
            (BinaryPrecedence::Add, TokenKind::MinusWrap) => Some(BinaryOpSyntax::SubWrap),
            (BinaryPrecedence::Mul, TokenKind::Star) => Some(BinaryOpSyntax::Mul),
            (BinaryPrecedence::Mul, TokenKind::Slash) => Some(BinaryOpSyntax::Div),
            (BinaryPrecedence::Mul, TokenKind::Percent) => Some(BinaryOpSyntax::Rem),
            (BinaryPrecedence::Mul, TokenKind::StarDot) => Some(BinaryOpSyntax::FloatMul),
            (BinaryPrecedence::Mul, TokenKind::SlashDot) => Some(BinaryOpSyntax::FloatDiv),
            (BinaryPrecedence::Mul, TokenKind::PercentDot) => Some(BinaryOpSyntax::FloatRem),
            (BinaryPrecedence::Mul, TokenKind::StarWrap) => Some(BinaryOpSyntax::MulWrap),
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
            let kind = BuiltinKind::from_name(&name);
            let builtin = BuiltinExprSyntax {
                name,
                kind,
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
                if builtin.kind == BuiltinKind::Conforms && self.at_type_start() {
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
    let mut note = Note::new();
    let line_start = source[..span.start.min(source.len())]
        .rfind('\n')
        .map(|offset| offset + 1)
        .unwrap_or(0);
    let previous_lines = &source[..line_start.saturating_sub(1)];

    for line in previous_lines.lines().rev() {
        let trimmed = line.trim_start();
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
        TypeSyntax::Builtin { span, .. } => *span,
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
mod tests;
