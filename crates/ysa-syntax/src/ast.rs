use smallvec::SmallVec;
use ysa_diagnostics::{Diagnostic, Span};

/// note representation.
pub type Note = SmallVec<[String; 2]>;

#[derive(Clone, Debug, PartialEq, Eq)]
/// module syntax syntax node.
pub struct ModuleSyntax {
    /// Original text shared by source-preserving transformations and diagnostics.
    pub source: std::sync::Arc<str>,
    /// The `package` component of this syntax node.
    pub package: Option<String>,
    /// The `items` component of this syntax node.
    pub items: Vec<ItemSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// item syntax syntax alternatives.
pub enum ItemSyntax {
    /// Explicitly exported declaration.
    Public {
        /// Span of the `pub` keyword.
        span: Span,
        /// Exported declaration.
        item: Box<ItemSyntax>,
    },
    /// A declaration-level, non-callable test body.
    Test(TestSyntax),
    /// Represents directive syntax.
    Directive(DirectiveSyntax),
    /// Represents struct syntax.
    Struct(StructSyntax),
    /// Represents tag syntax.
    Tag(TagSyntax),
    /// Declares a nominal set of bit flags.
    Flags(FlagsSyntax),
    /// Declares an untagged union with overlapping plain-data members.
    Union(UnionSyntax),
    /// Represents error syntax.
    Error(ErrorSyntax),
    /// Represents protocol syntax.
    Protocol(ProtocolSyntax),
    /// Declares a module-owned opaque handle type.
    Opaque(OpaqueSyntax),
    /// Represents const syntax.
    Const(ConstSyntax),
    /// Represents proc syntax.
    Proc(ProcSyntax),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Declaration-level test syntax.
pub struct TestSyntax {
    /// User-facing package-unique test name.
    pub display_name: String,
    /// Span of the display-name string literal.
    pub name_span: Span,
    /// Complete span from `test` through the closing brace.
    pub span: Span,
    /// Zero-argument test body.
    pub body: BlockSyntax,
}

impl ItemSyntax {
    /// Returns the byte offset where the declaration's source text begins.
    #[must_use]
    pub fn start(&self) -> usize {
        match self {
            Self::Public { span, .. } => span.start,
            Self::Test(item) => item.span.start,
            Self::Directive(item) => crate::syntax_expr_span(&item.expr).start,
            Self::Struct(item) => item.name_span.start,
            Self::Tag(item) => item.name_span.start,
            Self::Flags(item) => item.name_span.start,
            Self::Union(item) => item.name_span.start,
            Self::Error(item) => item.name_span.start,
            Self::Protocol(item) => item.name_span.start,
            Self::Opaque(item) => item.name_span.start,
            Self::Const(item) => item.name_span.start,
            Self::Proc(item) => item.name_span.start,
        }
    }

    /// Returns the declaration and whether it is explicitly exported.
    #[must_use]
    pub fn declaration(&self) -> (&Self, bool) {
        match self {
            Self::Public { item, .. } => {
                let (item, _) = item.declaration();
                (item, true)
            }
            item => (item, false),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Direction of one inline-assembly operand.
pub enum AsmOperandDirection {
    /// Register is read by the assembly.
    In,
    /// Register is written by the assembly into an lvalue.
    Out,
    /// Register is read and rewritten back into the lvalue.
    InOut,
}

impl AsmOperandDirection {
    /// Returns the source-level keyword for this direction.
    #[must_use]
    pub fn direction_name(self) -> &'static str {
        match self {
            Self::In => "in",
            Self::Out => "out",
            Self::InOut => "inout",
        }
    }
}

/// One typed operand binding of an inline-assembly statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsmOperandSyntax {
    /// Read, written, or updated direction.
    pub direction: AsmOperandDirection,
    /// Architecture register name, validated against the target.
    pub register: String,
    /// Span of the register name.
    pub register_span: Span,
    /// Value expression for `in`; target lvalue for `out`/`inout`.
    pub value: ExprSyntax,
}

/// Trust in an external or assembly boundary for recursion analysis.
///
/// A contract is a declaration by the author. The compiler cannot verify it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RecursionContract {
    /// The compiler cannot prove the boundary avoids recursion.
    #[default]
    Unknown,
    /// Native code does not recurse or re-enter YSA except through declared callbacks.
    NonRecursive,
}

impl RecursionContract {
    /// Returns the declaration that makes the boundary non-recursive.
    #[must_use]
    pub const fn trusted(self) -> bool {
        matches!(self, Self::NonRecursive)
    }
}

/// A typed inline-assembly statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsmStatementSyntax {
    /// Assembly template lines; joined with newlines into the final template.
    pub template_lines: Vec<String>,
    /// Span of the template line array.
    pub template_span: Span,
    /// Typed operand bindings in declaration order.
    pub operands: Vec<AsmOperandSyntax>,
    /// Extra clobbered registers plus the `memory` pseudo-clobber.
    pub clobbers: Vec<(String, Span)>,
    /// Whether control never returns from this assembly.
    pub noreturn: bool,
    /// Declared recursion contract for this assembly boundary.
    pub contract: RecursionContract,
    /// Full span of the statement.
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// directive syntax syntax node.
pub struct DirectiveSyntax {
    /// The `expr` component of this syntax node.
    pub expr: ExprSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// struct member syntax syntax alternatives.
pub enum StructMemberSyntax {
    /// Represents field syntax.
    Field(FieldSyntax),
    /// Represents item syntax.
    Item(ItemSyntax),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// struct syntax syntax node.
pub struct StructSyntax {
    /// The `name` component of this syntax node.
    pub name: String,
    /// The `name_span` component of this syntax node.
    pub name_span: Span,
    /// The `note` component of this syntax node.
    pub note: Option<Note>,
    /// The `members` component of this syntax node.
    pub members: Vec<StructMemberSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Untagged union declaration syntax.
pub struct UnionSyntax {
    /// The `name` component of this syntax node.
    pub name: String,
    /// The `name_span` component of this syntax node.
    pub name_span: Span,
    /// The `note` component of this syntax node.
    pub note: Option<Note>,
    /// Overlapping members in declaration order.
    pub fields: Vec<FieldSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// tag syntax syntax node.
pub struct TagSyntax {
    /// The `name` component of this syntax node.
    pub name: String,
    /// The `name_span` component of this syntax node.
    pub name_span: Span,
    /// The `note` component of this syntax node.
    pub note: Option<Note>,
    /// The explicit unsigned representation in `tag(u32) { ... }`.
    pub repr: Option<TypeSyntax>,
    /// The `variants` component of this syntax node.
    pub variants: Vec<FieldSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Nominal bit-flags declaration.
pub struct FlagsSyntax {
    /// Declared type name.
    pub name: String,
    /// Source span of the declared name.
    pub name_span: Span,
    /// Documentation attached to the declaration.
    pub note: Option<Note>,
    /// Explicit unsigned integer storage type.
    pub backing: TypeSyntax,
    /// Single-bit members in ascending bit order.
    pub members: Vec<NameExprSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// error syntax syntax node.
pub struct ErrorSyntax {
    /// The `name` component of this syntax node.
    pub name: String,
    /// The `name_span` component of this syntax node.
    pub name_span: Span,
    /// The `note` component of this syntax node.
    pub note: Option<Note>,
    /// The `variants` component of this syntax node.
    pub variants: Vec<NameExprSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// protocol syntax syntax node.
pub struct ProtocolSyntax {
    /// The `name` component of this syntax node.
    pub name: String,
    /// The `name_span` component of this syntax node.
    pub name_span: Span,
    /// The `note` component of this syntax node.
    pub note: Option<Note>,
    /// The `methods` component of this syntax node.
    pub methods: Vec<ProcSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Module-owned opaque handle declaration.
pub struct OpaqueSyntax {
    /// Declared type name.
    pub name: String,
    /// Source span of the declared name.
    pub name_span: Span,
    /// Documentation note attached to the declaration.
    pub note: Option<Note>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// field syntax syntax node.
pub struct FieldSyntax {
    /// The `name` component of this syntax node.
    pub name: String,
    /// The `name_span` component of this syntax node.
    pub name_span: Span,
    /// The `mutable` component of this syntax node.
    pub mutable: bool,
    /// The `ty` component of this syntax node.
    pub ty: TypeSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// proc syntax syntax node.
pub struct ProcSyntax {
    /// The `name` component of this syntax node.
    pub name: String,
    /// The `name_span` component of this syntax node.
    pub name_span: Span,
    /// The `note` component of this syntax node.
    pub note: Option<Note>,
    /// The `comptime` component of this syntax node.
    pub comptime: bool,
    /// The `params` component of this syntax node.
    pub params: Vec<ParamSyntax>,
    /// The `params_trailing_comma` component of this syntax node.
    pub params_trailing_comma: bool,
    /// The `return_type` component of this syntax node.
    pub return_type: Option<TypeSyntax>,
    /// Procedure body. A protocol method signature has an empty body whose
    /// span is the empty range at the end of the signature.
    pub body: BlockSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// const syntax syntax node.
pub struct ConstSyntax {
    /// The `name` component of this syntax node.
    pub name: String,
    /// The `name_span` component of this syntax node.
    pub name_span: Span,
    /// The `note` component of this syntax node.
    pub note: Option<Note>,
    /// The declared type of `name : T : value`; `None` for `name :: value`.
    pub ty: Option<TypeSyntax>,
    /// The `value` component of this syntax node.
    pub value: ExprSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// param syntax syntax node.
pub struct ParamSyntax {
    /// The `mutable` component of this syntax node.
    pub mutable: bool,
    /// The `name` component of this syntax node.
    pub name: String,
    /// The `name_span` component of this syntax node.
    pub name_span: Span,
    /// The `ty` component of this syntax node.
    pub ty: TypeSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Braced statement sequence.
pub struct BlockSyntax {
    /// Statements in source order.
    pub statements: Vec<StmtSyntax>,
    /// Source range from the opening through the closing brace.
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// stmt syntax syntax alternatives.
pub enum StmtSyntax {
    /// Represents binding syntax.
    Binding(BindingSyntax),
    /// Represents assign syntax.
    Assign(AssignSyntax),
    /// Represents match syntax.
    Match(MatchSyntax),
    /// Represents for syntax.
    For(ForSyntax),
    /// Represents while syntax.
    While(WhileSyntax),
    /// Represents typed inline-assembly syntax.
    Asm(AsmStatementSyntax),
    /// Represents defer syntax.
    Defer {
        /// Whether cleanup runs only when an error leaves the scope.
        error_only: bool,
        /// The `block` component of this syntax form.
        block: BlockSyntax,
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Represents break syntax.
    Break {
        /// Optional loop label targeted by this break.
        label: Option<(String, Span)>,
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Represents continue syntax.
    Continue {
        /// Optional loop label targeted by this continue.
        label: Option<(String, Span)>,
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Represents give syntax.
    Give {
        /// Value given to the enclosing block expression; absent for a block
        /// that produces `void`.
        value: Option<ExprSyntax>,
        /// Location of the `give` keyword.
        span: Span,
    },
    /// Represents return syntax.
    Return {
        /// The `value` component of this syntax form.
        value: Option<ExprSyntax>,
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Represents discard syntax.
    Discard {
        /// The `value` component of this syntax form.
        value: ExprSyntax,
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Represents expr syntax.
    Expr(ExprSyntax),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// binding syntax syntax node.
pub struct BindingSyntax {
    /// The `reassignable` component of this syntax node.
    pub reassignable: bool,
    /// The `mutable` component of this syntax node.
    pub mutable: bool,
    /// The `name` component of this syntax node.
    pub name: String,
    /// The `name_span` component of this syntax node.
    pub name_span: Span,
    /// The `note` component of this syntax node.
    pub note: Option<Note>,
    /// The `ty` component of this syntax node.
    pub ty: Option<TypeSyntax>,
    /// The `value` component of this syntax node.
    pub value: ExprSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// assign syntax syntax node.
pub struct AssignSyntax {
    /// The `target` component of this syntax node.
    pub target: PlaceSyntax,
    /// The `value` component of this syntax node.
    pub value: ExprSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// match syntax syntax node.
pub struct MatchSyntax {
    /// Location of the `match` keyword.
    pub keyword_span: Span,
    /// The `value` component of this syntax node.
    pub value: ExprSyntax,
    /// The `arms` component of this syntax node.
    pub arms: Vec<MatchArmSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// while syntax syntax node.
pub struct WhileSyntax {
    /// Location of the `while` keyword.
    pub keyword_span: Span,
    /// Optional loop label for labeled break and continue.
    pub label: Option<(String, Span)>,
    /// The `condition` component of this syntax node.
    pub condition: ExprSyntax,
    /// The `body` component of this syntax node.
    pub body: BlockSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// for syntax syntax node.
pub struct ForSyntax {
    /// Location of the `for` keyword.
    pub keyword_span: Span,
    /// Optional loop label for labeled break and continue.
    pub label: Option<(String, Span)>,
    /// The `source` component of this syntax node.
    pub source: ForSourceSyntax,
    /// The `bindings` component of this syntax node.
    pub bindings: Vec<ForBindingSyntax>,
    /// The `body` component of this syntax node.
    pub body: BlockSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// for source syntax syntax alternatives.
pub enum ForSourceSyntax {
    /// Represents expr syntax.
    Expr(ExprSyntax),
    /// Represents range syntax.
    Range {
        /// The `start` component of this syntax form.
        start: ExprSyntax,
        /// The `end` component of this syntax form.
        end: ExprSyntax,
        /// The `inclusive` component of this syntax form.
        inclusive: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// for binding syntax syntax node.
pub struct ForBindingSyntax {
    /// The `name` component of this syntax node.
    pub name: String,
    /// The `span` component of this syntax node.
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// match arm syntax syntax node.
pub struct MatchArmSyntax {
    /// The `pattern` component of this syntax node.
    pub pattern: MatchPatternSyntax,
    /// Optional boolean guard evaluated after the pattern binds.
    pub guard: Option<ExprSyntax>,
    /// The `block` component of this syntax node.
    pub block: BlockSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// match pattern syntax syntax alternatives.
pub enum MatchPatternSyntax {
    /// Represents wildcard syntax.
    Wildcard(Span),
    /// Binds the matched value to a new immutable name.
    Binding(String, Span),
    /// Represents int syntax.
    Int(i64, Span),
    /// Represents an integer range syntax.
    IntRange {
        /// First value included in the range.
        start: i64,
        /// Range boundary.
        end: i64,
        /// Whether the boundary is included.
        inclusive: bool,
        /// Full source span of the range.
        span: Span,
    },
    /// Represents bool syntax.
    Bool(bool, Span),
    /// Represents string syntax.
    String(String, Span),
    /// Represents tag variant syntax.
    TagVariant {
        /// The `name` component of this syntax form.
        name: String,
        /// Recursive payload pattern between capture bars.
        payload: Option<Box<MatchPatternSyntax>>,
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Represents option none syntax.
    OptionNone(Span),
    /// Represents option some syntax.
    OptionSome {
        /// Recursive option payload pattern.
        payload: Box<MatchPatternSyntax>,
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Recursively matches named fields of a struct payload.
    Struct {
        /// Field patterns in source order.
        fields: Vec<StructPatternFieldSyntax>,
        /// Full source span.
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// One named recursive struct field pattern.
pub struct StructPatternFieldSyntax {
    /// Field name.
    pub name: String,
    /// Field-name span.
    pub name_span: Span,
    /// Pattern applied to the field value.
    pub pattern: MatchPatternSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Simple wildcard-or-name capture used by non-pattern expression forms.
pub enum OptionPatternBindingSyntax {
    /// Ignores the captured value.
    Wildcard(Span),
    /// Binds the captured value.
    Name(String, Span),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// place syntax syntax node.
pub struct PlaceSyntax {
    /// The `root` component of this syntax node.
    pub root: String,
    /// The `root_span` component of this syntax node.
    pub root_span: Span,
    /// The `projections` component of this syntax node.
    pub projections: Vec<PlaceProjectionSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// place projection syntax syntax alternatives.
pub enum PlaceProjectionSyntax {
    /// Represents deref syntax.
    Deref(Span),
    /// Represents field syntax.
    Field(String, Span),
    /// Represents index syntax.
    Index(ExprSyntax, Span),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// struct value field syntax syntax node.
pub struct StructValueFieldSyntax {
    /// The `name` component of this syntax node.
    pub name: String,
    /// The `name_span` component of this syntax node.
    pub name_span: Span,
    /// The `value` component of this syntax node.
    pub value: ExprSyntax,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// expr syntax syntax alternatives.
pub enum ExprSyntax {
    /// Represents int syntax.
    Int(i64, Span),
    /// Represents float syntax.
    Float(u64, Span),
    /// Represents bool syntax.
    Bool(bool, Span),
    /// Represents string syntax.
    String(String, Span),
    /// Represents array value syntax.
    ArrayValue(Vec<ExprSyntax>, Span),
    /// Represents struct type syntax.
    StructType(Vec<StructMemberSyntax>, Span),
    /// Represents struct value syntax.
    StructValue(TypeSyntax, Vec<StructValueFieldSyntax>, Span),
    /// Represents a typed flags-set literal.
    FlagsValue(TypeSyntax, Vec<NameExprSyntax>, Span),
    /// Represents type syntax.
    Type(TypeSyntax),
    /// Represents name syntax.
    Name(NameExprSyntax),
    /// Represents inferred member syntax.
    InferredMember(NameExprSyntax),
    /// Represents builtin syntax.
    Builtin(BuiltinExprSyntax),
    /// Represents address of syntax.
    AddressOf(Box<ExprSyntax>, Span),
    /// Represents deref syntax.
    Deref(Box<ExprSyntax>, Span),
    /// Represents field syntax.
    Field(Box<ExprSyntax>, NameExprSyntax),
    /// Represents index syntax.
    Index(Box<ExprSyntax>, Box<ExprSyntax>, Span),
    /// Represents slice range syntax.
    SliceRange {
        /// The `base` component of this syntax form.
        base: Box<ExprSyntax>,
        /// The `start` component of this syntax form.
        start: Box<ExprSyntax>,
        /// The `end` component of this syntax form.
        end: Option<Box<ExprSyntax>>,
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Represents tag value syntax.
    TagValue(Box<ExprSyntax>, Option<Box<ExprSyntax>>, Span),
    /// Represents call syntax.
    Call(Box<ExprSyntax>, Vec<ExprSyntax>, Span),
    /// Represents not syntax.
    Not(Box<ExprSyntax>, Span),
    /// Represents try syntax.
    Try(Box<ExprSyntax>, Span),
    /// Represents or else syntax.
    OrElse(Box<ExprSyntax>, Box<ExprSyntax>, Span),
    /// Represents catch syntax.
    Catch {
        /// Location of the `catch` keyword.
        keyword_span: Span,
        /// The `expr` component of this syntax form.
        expr: Box<ExprSyntax>,
        /// The `binding` component of this syntax form.
        binding: Option<OptionPatternBindingSyntax>,
        /// The `block` component of this syntax form.
        block: BlockSyntax,
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Represents neg syntax.
    Neg(Box<ExprSyntax>, Span),
    /// Represents binary syntax.
    Binary(Box<ExprSyntax>, BinaryOpSyntax, Box<ExprSyntax>, Span),
    /// Short-circuiting boolean `and` / `or`. The span covers both operands.
    Logical(Box<ExprSyntax>, LogicalOpSyntax, Box<ExprSyntax>, Span),
    /// A parenthesized expression `(inner)`. The span covers both parentheses.
    ///
    /// Grouping only decides how operators associate. The value, type and
    /// evaluation of the group are exactly those of `inner`.
    Group(Box<ExprSyntax>, Span),
    /// An expression that failed to parse, covering the source it consumed.
    ///
    /// The parser or lexer has already reported a located diagnostic for it.
    /// The node keeps the enclosing binding, call or statement in the tree so
    /// later passes and the LSP still see them. Semantic analysis gives it an
    /// unknown type and reports nothing further about it.
    Invalid(Span),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Short-circuiting boolean operators.
///
/// Both operands must be `bool`. The left operand is evaluated first; the right
/// operand is evaluated only when the left operand does not already decide the
/// result (`false and _` is `false`, `true or _` is `true`). `and` binds tighter
/// than `or`, both bind looser than comparisons, and both associate left.
pub enum LogicalOpSyntax {
    /// `lhs and rhs`: `rhs` runs only when `lhs` is `true`.
    And,
    /// `lhs or rhs`: `rhs` runs only when `lhs` is `false`.
    Or,
}

impl LogicalOpSyntax {
    /// Source keyword for this operator.
    #[must_use]
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::And => "and",
            Self::Or => "or",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// binary op syntax syntax alternatives.
pub enum BinaryOpSyntax {
    /// Represents eq syntax.
    Eq,
    /// Represents `!=`, the negation of `==`.
    Ne,
    /// Represents lt syntax.
    Lt,
    /// Represents le syntax.
    Le,
    /// Represents gt syntax.
    Gt,
    /// Represents ge syntax.
    Ge,
    /// Represents add syntax.
    Add,
    /// Represents sub syntax.
    Sub,
    /// Represents mul syntax.
    Mul,
    /// Represents div syntax.
    Div,
    /// Represents rem syntax.
    Rem,
    /// Represents float add syntax.
    FloatAdd,
    /// Represents float sub syntax.
    FloatSub,
    /// Represents float mul syntax.
    FloatMul,
    /// Represents float div syntax.
    FloatDiv,
    /// Represents float rem syntax.
    FloatRem,
    /// Represents float eq syntax.
    FloatEq,
    /// Represents `!=.`, the negation of `==.`.
    FloatNe,
    /// Represents float lt syntax.
    FloatLt,
    /// Represents float le syntax.
    FloatLe,
    /// Represents float gt syntax.
    FloatGt,
    /// Represents float ge syntax.
    FloatGe,
    /// Represents add wrap syntax.
    AddWrap,
    /// Represents sub wrap syntax.
    SubWrap,
    /// Represents mul wrap syntax.
    MulWrap,
    /// Represents the add saturating semantic form.
    AddSat,
    /// Represents the sub saturating semantic form.
    SubSat,
    /// Represents the mul saturating semantic form.
    MulSat,
    /// Represents bit and syntax.
    BitAnd,
    /// Represents bit or syntax.
    BitOr,
    /// Represents bit xor syntax.
    BitXor,
    /// Represents bit shl syntax.
    BitShl,
    /// Represents bit shr syntax.
    BitShr,
    /// Represents bit rot l syntax.
    BitRotL,
    /// Represents bit rot r syntax.
    BitRotR,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// name expr syntax syntax node.
pub struct NameExprSyntax {
    /// The `name` component of this syntax node.
    pub name: String,
    /// The `span` component of this syntax node.
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// builtin expr syntax syntax node.
pub struct BuiltinExprSyntax {
    /// The `name` component of this syntax node.
    pub name: String,
    /// The `kind` component of this syntax node.
    pub kind: BuiltinKind,
    /// The `span` component of this syntax node.
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
/// builtin kind syntax alternatives.
pub enum BuiltinKind {
    /// Represents with gc syntax.
    WithGc,
    /// Represents create gc syntax.
    CreateGc,
    /// Spawns a native thread registered with this garbage collector.
    GcSpawn,
    /// Joins a native thread owned by this garbage collector.
    GcJoin,
    /// Represents null syntax.
    Null,
    /// Represents compile error syntax.
    CompileError,
    /// Checks a condition and reports its captured values on failure.
    Assert,
    /// Represents int cast syntax.
    IntCast,
    /// Represents truncate syntax.
    Truncate,
    /// Represents ptr cast syntax.
    PtrCast,
    /// Converts an integer to the nearest value of a float type.
    FloatFromInt,
    /// Converts a float to an integer type, rounding toward zero; traps when out of range.
    IntFromFloat,
    /// Converts between float types with IEEE rounding.
    FloatCast,
    /// Forms a slice from an externally valid pointer and length.
    SliceFromPtr,
    /// Represents mem copy syntax.
    MemCopy,
    /// Represents mem copy n syntax.
    MemCopyN,
    /// Represents mem set syntax.
    MemSet,
    /// Constructs a fixed array by copying one evaluated value into every element.
    Splat,
    /// Represents extern syntax.
    Extern,
    /// Declares a call-borrowed native callback parameter.
    CallbackBorrowed,
    /// Declares a retained native callback and optional userdata parameter.
    CallbackRetained,
    /// Declares an explicitly named native export.
    Export,
    /// Constructs a callable from an environment-taking procedure and raw environment pointer.
    Closure,
    /// Returns the byte size of a fully laid-out type at compile time.
    SizeOf,
    /// Produces the native entry point for a type's reference visitor.
    TypeTrace,
    /// Declares module-level assembly appended to the object file.
    GlobalAsm,
    /// Declares a typed inline-assembly statement.
    Asm,
    /// Returns the byte alignment of a fully laid-out type at compile time.
    AlignOf,
    /// Returns the integer type a represented tag is stored as.
    TagRepr,
    /// Constructs a dynamic protocol type or erases an object pointer to that type.
    Protocol,
    /// Represents system library syntax.
    SystemLibrary,
    /// Represents js module syntax.
    JsModule,
    /// Represents an exact native object file.
    ObjectFile,
    /// Represents an exact native library file.
    LibraryFile,
    /// Top-level directive that records link requirements.
    Link,
    /// Represents link set syntax.
    LinkSet,
    /// Represents this syntax.
    This,
    /// Represents import syntax.
    Import,
    /// Represents conforms syntax.
    Conforms,
    /// Represents the atomic type constructor.
    Atomic,
    /// Represents the field-offset layout query.
    OffsetOf,
    /// Constructs an atomic value before it becomes shared.
    AtomicInit,
    /// Performs an atomic load.
    AtomicLoad,
    /// Performs an atomic store.
    AtomicStore,
    /// Performs a non-mergeable volatile load through a pointer.
    VolatileLoad,
    /// Performs a non-mergeable volatile store through a pointer.
    VolatileStore,
    /// Performs an atomic exchange.
    AtomicExchange,
    /// Performs an atomic compare-exchange.
    AtomicCompareExchange,
    /// Performs an atomic fetch-add.
    AtomicFetchAdd,
    /// Performs an atomic fetch-subtract.
    AtomicFetchSub,
    /// Performs an atomic fetch-and.
    AtomicFetchAnd,
    /// Performs an atomic fetch-or.
    AtomicFetchOr,
    /// Performs an atomic fetch-xor.
    AtomicFetchXor,
    /// Represents internal type expr syntax.
    InternalTypeExpr,
    /// Represents internal type arg syntax.
    InternalTypeArg,
}

impl BuiltinKind {
    /// Returns whether the builtin argument is parsed and checked as a type.
    #[must_use]
    pub fn argument_is_type(&self, index: usize) -> bool {
        match self {
            Self::Conforms => true,
            Self::Extern => index == 2,
            Self::IntCast
            | Self::Truncate
            | Self::PtrCast
            | Self::FloatFromInt
            | Self::IntFromFloat
            | Self::FloatCast
            | Self::Null
            | Self::AtomicInit
            | Self::Splat
            | Self::SizeOf
            | Self::TypeTrace
            | Self::AlignOf
            | Self::TagRepr
            | Self::OffsetOf
            | Self::Atomic => index == 0,
            _ => false,
        }
    }

    /// Returns whether the builtin is a module-level directive: the only
    /// builtin calls allowed at the top level of a module.
    #[must_use]
    pub fn is_directive(&self) -> bool {
        matches!(self, Self::Export | Self::GlobalAsm | Self::Link)
    }

    /// Every builtin that source code may name. The `__type_*` kinds are
    /// created by semantic analysis only.
    pub const SOURCE: [Self; 53] = [
        Self::WithGc,
        Self::CreateGc,
        Self::GcSpawn,
        Self::GcJoin,
        Self::Null,
        Self::CompileError,
        Self::Assert,
        Self::IntCast,
        Self::Truncate,
        Self::PtrCast,
        Self::FloatFromInt,
        Self::IntFromFloat,
        Self::FloatCast,
        Self::SliceFromPtr,
        Self::MemCopy,
        Self::MemCopyN,
        Self::MemSet,
        Self::Splat,
        Self::Extern,
        Self::CallbackBorrowed,
        Self::CallbackRetained,
        Self::Export,
        Self::Closure,
        Self::SizeOf,
        Self::TypeTrace,
        Self::GlobalAsm,
        Self::Asm,
        Self::AlignOf,
        Self::TagRepr,
        Self::Protocol,
        Self::SystemLibrary,
        Self::JsModule,
        Self::ObjectFile,
        Self::LibraryFile,
        Self::Link,
        Self::LinkSet,
        Self::This,
        Self::Import,
        Self::Conforms,
        Self::OffsetOf,
        Self::Atomic,
        Self::AtomicInit,
        Self::AtomicLoad,
        Self::AtomicStore,
        Self::VolatileLoad,
        Self::VolatileStore,
        Self::AtomicExchange,
        Self::AtomicCompareExchange,
        Self::AtomicFetchAdd,
        Self::AtomicFetchSub,
        Self::AtomicFetchAnd,
        Self::AtomicFetchOr,
        Self::AtomicFetchXor,
    ];

    /// Returns the builtin that source code names `@name`, or `None` for a
    /// name that is not a builtin.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::SOURCE.into_iter().find(|kind| kind.name() == name)
    }

    /// Returns the name representation for this syntax value.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::WithGc => "withGC",
            Self::CreateGc => "createGC",
            Self::GcSpawn => "gcSpawn",
            Self::GcJoin => "gcJoin",
            Self::Null => "null",
            Self::CompileError => "compileError",
            Self::Assert => "assert",
            Self::IntCast => "intCast",
            Self::Truncate => "truncate",
            Self::PtrCast => "ptrCast",
            Self::FloatFromInt => "floatFromInt",
            Self::IntFromFloat => "intFromFloat",
            Self::FloatCast => "floatCast",
            Self::SliceFromPtr => "sliceFromPtr",
            Self::MemCopy => "memCopy",
            Self::MemCopyN => "memCopyN",
            Self::MemSet => "memSet",
            Self::Splat => "splat",
            Self::Extern => "extern",
            Self::CallbackBorrowed => "callbackBorrowed",
            Self::CallbackRetained => "callbackRetained",
            Self::Export => "export",
            Self::Closure => "closure",
            Self::SizeOf => "sizeOf",
            Self::TypeTrace => "typeTrace",
            Self::GlobalAsm => "globalAsm",
            Self::Asm => "asm",
            Self::AlignOf => "alignOf",
            Self::TagRepr => "tagRepr",
            Self::Protocol => "protocol",
            Self::SystemLibrary => "systemLibrary",
            Self::JsModule => "jsModule",
            Self::ObjectFile => "objectFile",
            Self::LibraryFile => "libraryFile",
            Self::Link => "link",
            Self::LinkSet => "linkSet",
            Self::This => "This",
            Self::Import => "import",
            Self::Conforms => "conforms",
            Self::OffsetOf => "offsetOf",
            Self::Atomic => "atomic",
            Self::AtomicInit => "atomicInit",
            Self::AtomicLoad => "atomicLoad",
            Self::AtomicStore => "atomicStore",
            Self::VolatileLoad => "volatileLoad",
            Self::VolatileStore => "volatileStore",
            Self::AtomicExchange => "atomicExchange",
            Self::AtomicCompareExchange => "atomicCompareExchange",
            Self::AtomicFetchAdd => "atomicFetchAdd",
            Self::AtomicFetchSub => "atomicFetchSub",
            Self::AtomicFetchAnd => "atomicFetchAnd",
            Self::AtomicFetchOr => "atomicFetchOr",
            Self::AtomicFetchXor => "atomicFetchXor",
            Self::InternalTypeExpr => "__type_expr",
            Self::InternalTypeArg => "__type_arg",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// builtin type syntax syntax alternatives.
pub enum BuiltinTypeSyntax {
    /// Represents type syntax.
    Type,
    /// Represents abi syntax.
    Abi,
    /// Represents link syntax.
    Link,
    /// Represents link set syntax.
    LinkSet,
    /// Represents bool syntax.
    Bool,
    /// Represents i8 syntax.
    I8,
    /// Represents i16 syntax.
    I16,
    /// Represents i32 syntax.
    I32,
    /// Represents i64 syntax.
    I64,
    /// Represents u8 syntax.
    U8,
    /// Represents u16 syntax.
    U16,
    /// Represents u32 syntax.
    U32,
    /// Represents u64 syntax.
    U64,
    /// Represents usize syntax.
    USize,
    /// Represents isize syntax.
    ISize,
    /// Represents f32 syntax.
    F32,
    /// Represents f64 syntax.
    F64,
    /// Represents string syntax.
    String,
    /// Represents unit syntax.
    Unit,
}

impl BuiltinTypeSyntax {
    /// Resolves an unqualified primitive type spelling.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "type" => Self::Type,
            "Abi" => Self::Abi,
            "Link" => Self::Link,
            "LinkSet" => Self::LinkSet,
            "bool" => Self::Bool,
            "i8" => Self::I8,
            "i16" => Self::I16,
            "i32" => Self::I32,
            "i64" => Self::I64,
            "u8" => Self::U8,
            "u16" => Self::U16,
            "u32" => Self::U32,
            "u64" => Self::U64,
            "usize" => Self::USize,
            "isize" => Self::ISize,
            "f32" => Self::F32,
            "f64" => Self::F64,
            "string" => Self::String,
            "void" => Self::Unit,
            _ => return None,
        })
    }

    /// Returns the name representation for this syntax value.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Type => "type",
            Self::Abi => "Abi",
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
            Self::USize => "usize",
            Self::ISize => "isize",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::String => "string",
            Self::Unit => "void",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// type syntax syntax alternatives.
pub enum TypeSyntax {
    /// A nominal type already resolved during specialization. Never produced by parsing.
    Resolved {
        /// Identity and display name retained from semantic analysis.
        binding: Box<ResolvedTypeSyntax>,
        /// Location of the substituted type use in the generic definition.
        span: Span,
    },
    /// Represents invalid syntax.
    Invalid {
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Represents builtin syntax.
    Builtin {
        /// The `kind` component of this syntax form.
        kind: BuiltinTypeSyntax,
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Represents named syntax.
    Named {
        /// The `name` component of this syntax form.
        name: String,
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Represents path syntax.
    Path {
        /// The `segments` component of this syntax form.
        segments: Vec<NameExprSyntax>,
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Represents call syntax.
    Call {
        /// The `callee` component of this syntax form.
        callee: Vec<NameExprSyntax>,
        /// The `callee_span` component of this syntax form.
        callee_span: Span,
        /// The `args` component of this syntax form.
        args: Vec<ExprSyntax>,
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Represents builtin call syntax.
    BuiltinCall {
        /// The `builtin` component of this syntax form.
        builtin: BuiltinExprSyntax,
        /// The `args` component of this syntax form.
        args: Vec<ExprSyntax>,
        /// The `span` component of this syntax form.
        span: Span,
    },
    /// Represents slice syntax.
    Slice {
        /// The `span` component of this syntax form.
        span: Span,
        /// The `zero_terminated` component of this syntax form.
        zero_terminated: bool,
        /// The `mutable` component of this syntax form.
        mutable: bool,
        /// The `element` component of this syntax form.
        element: Box<TypeSyntax>,
    },
    /// Represents unknown array syntax.
    UnknownArray {
        /// The `span` component of this syntax form.
        span: Span,
        /// The `zero_terminated` component of this syntax form.
        zero_terminated: bool,
        /// The `mutable` component of this syntax form.
        mutable: bool,
        /// The `element` component of this syntax form.
        element: Box<TypeSyntax>,
    },
    /// Represents fixed array syntax.
    FixedArray {
        /// The `span` component of this syntax form.
        span: Span,
        /// The `len` component of this syntax form.
        len: u64,
        /// The `element` component of this syntax form.
        element: Box<TypeSyntax>,
    },
    /// Represents option syntax.
    Option {
        /// The `span` component of this syntax form.
        span: Span,
        /// The `inner` component of this syntax form.
        inner: Box<TypeSyntax>,
    },
    /// Represents error union syntax.
    ErrorUnion {
        /// The `span` component of this syntax form.
        span: Span,
        /// The `error` component of this syntax form.
        error: Box<TypeSyntax>,
        /// The `payload` component of this syntax form.
        payload: Box<TypeSyntax>,
    },
    /// Represents pointer syntax.
    Pointer {
        /// The `span` component of this syntax form.
        span: Span,
        /// The `mutable` component of this syntax form.
        mutable: bool,
        /// The `pointee` component of this syntax form.
        pointee: Box<TypeSyntax>,
    },
    /// Represents proc syntax.
    Proc {
        /// The `span` component of this syntax form.
        span: Span,
        /// The `params` component of this syntax form.
        params: Vec<ParamSyntax>,
        /// The `params_trailing_comma` component of this syntax form.
        params_trailing_comma: bool,
        /// The `return_type` component of this syntax form.
        return_type: Option<Box<TypeSyntax>>,
    },
}

/// A resolved nominal type carried through generated syntax without name lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedTypeSyntax {
    /// Declaration index in the defining module.
    pub decl_id: u32,
    /// Defining module, when the type is not identified by an instantiation.
    pub module_key: Option<crate::ModuleKey>,
    /// Stable identity of a compile-time generated type.
    pub generated_identity: Option<crate::CanonicalPath>,
    /// Human-readable name, used only for display.
    pub name: std::sync::Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// parse result syntax node.
pub struct ParseResult {
    /// The `module` component of this syntax node.
    pub module: std::sync::Arc<ModuleSyntax>,
    /// The `diagnostics` component of this syntax node.
    pub diagnostics: Vec<Diagnostic>,
}

impl StructMemberSyntax {
    /// Returns the byte offset where the member's source text begins.
    #[must_use]
    pub fn start(&self) -> usize {
        match self {
            Self::Field(field) => field.name_span.start,
            Self::Item(item) => item.start(),
        }
    }
}

impl StmtSyntax {
    /// Returns the byte offset where the statement's source text begins.
    #[must_use]
    pub fn start(&self) -> usize {
        match self {
            Self::Binding(binding) => binding.name_span.start,
            Self::Assign(assign) => assign.target.root_span.start,
            Self::Match(statement) => statement.keyword_span.start,
            Self::For(statement) => statement.keyword_span.start,
            Self::While(statement) => statement.keyword_span.start,
            Self::Asm(asm) => asm.span.start,
            Self::Defer { span, .. }
            | Self::Break { span, .. }
            | Self::Continue { span, .. }
            | Self::Give { span, .. }
            | Self::Return { span, .. }
            | Self::Discard { span, .. } => span.start,
            Self::Expr(expr) => crate::syntax_expr_span(expr).start,
        }
    }
}

impl MatchPatternSyntax {
    /// Returns the complete source extent of the pattern.
    #[must_use]
    pub fn span(&self) -> Span {
        match self {
            Self::Wildcard(span)
            | Self::Binding(_, span)
            | Self::Int(_, span)
            | Self::IntRange { span, .. }
            | Self::Bool(_, span)
            | Self::String(_, span)
            | Self::TagVariant { span, .. }
            | Self::OptionNone(span)
            | Self::OptionSome { span, .. }
            | Self::Struct { span, .. } => *span,
        }
    }
}
