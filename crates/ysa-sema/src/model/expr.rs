use crate::{
    BinaryOp, CanonicalPath, CompareOp, DeclId, ExprId, ModuleId, ModuleKey, RecursionContract,
    Type, Value,
};
use smallvec::SmallVec;
use std::sync::Arc;
use ysa_diagnostics::Span;
use ysa_syntax as syntax;

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic expr fact representation.
pub struct ExprFact {
    /// The `expr_id` component of this semantic value.
    pub expr_id: ExprId,
    /// The `span` component of this semantic value.
    pub span: Span,
    /// The `ty` component of this semantic value.
    pub ty: Type,
    /// The `const_value` component of this semantic value.
    pub const_value: Option<Value>,
    /// The `resolved_to` component of this semantic value.
    pub resolved_to: Option<Arc<ResolvedName>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic resolved name representation.
pub struct ResolvedName {
    /// The `name` component of this semantic value.
    pub name: String,
    /// The `decl_id` component of this semantic value.
    pub decl_id: Option<DeclId>,
    /// The `definition_module` component of this semantic value.
    pub definition_module: ModuleKey,
    /// The `definition_module_id` component of this semantic value.
    pub definition_module_id: ModuleId,
    /// The `definition_span` component of this semantic value.
    pub definition_span: Span,
    /// The `kind` component of this semantic value.
    pub kind: ResolvedKind,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: Option<CanonicalPath>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Semantic resolved kind alternatives.
pub enum ResolvedKind {
    /// Represents the local semantic form.
    Local,
    /// Represents the decl semantic form.
    Decl,
    /// Represents the container member semantic form.
    ContainerMember,
    /// Represents a dynamically dispatched protocol method signature.
    ProtocolMethod,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic type reference representation.
pub struct TypeReference {
    /// The `span` component of this semantic value.
    pub span: Span,
    /// The `name` component of this semantic value.
    pub name: String,
    /// Module that declares the referenced type; `definition_span` is in its source.
    pub definition_module: ModuleKey,
    /// The `definition_span` component of this semantic value.
    pub definition_span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic field decl representation.
pub struct FieldDecl {
    /// The `name` component of this semantic value.
    pub name: String,
    /// The `definition_span` component of this semantic value.
    pub definition_span: Span,
    /// The `mutable` component of this semantic value.
    pub mutable: bool,
    /// The `ty` component of this semantic value.
    pub ty: Type,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic field value expr representation.
pub struct FieldValueExpr {
    /// The `name` component of this semantic value.
    pub name: String,
    /// The `definition_span` component of this semantic value.
    pub definition_span: Span,
    /// The `value` component of this semantic value.
    pub value: Expr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic binding representation.
pub struct Binding {
    /// The `name` component of this semantic value.
    pub name: String,
    /// The `definition_span` component of this semantic value.
    pub definition_span: Span,
    /// The `note` component of this semantic value.
    pub note: Option<syntax::Note>,
    /// The `ty` component of this semantic value.
    pub ty: Type,
    /// The `reassignable` component of this semantic value.
    pub reassignable: bool,
    /// The `mutable` component of this semantic value.
    pub mutable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic block representation.
pub struct Block {
    /// The `statements` component of this semantic value.
    pub statements: Vec<Stmt>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic match arm representation.
pub struct MatchArm {
    /// The `pattern` component of this semantic value.
    pub pattern: MatchPattern,
    /// Optional boolean guard evaluated after pattern bindings are initialized.
    pub guard: Option<Expr>,
    /// The `block` component of this semantic value.
    pub block: Block,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic while stmt representation.
pub struct WhileStmt {
    /// The `span` component of this semantic value.
    pub span: Span,
    /// Optional loop label for labeled break and continue.
    pub label: Option<(String, Span)>,
    /// The `condition` component of this semantic value.
    pub condition: Expr,
    /// The `body` component of this semantic value.
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic for stmt representation.
pub struct ForStmt {
    /// The `span` component of this semantic value.
    pub span: Span,
    /// Optional loop label for labeled break and continue.
    pub label: Option<(String, Span)>,
    /// The `source` component of this semantic value.
    pub source: ForSource,
    /// The `bindings` component of this semantic value.
    pub bindings: Vec<Binding>,
    /// The `body` component of this semantic value.
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic for source alternatives.
pub enum ForSource {
    /// Represents the slice semantic form.
    Slice {
        /// The `value` component of this semantic form.
        value: Box<Expr>,
        /// The `element_ty` component of this semantic form.
        element_ty: Type,
    },
    /// Represents the range semantic form.
    Range {
        /// The `start` component of this semantic form.
        start: Box<Expr>,
        /// The `end` component of this semantic form.
        end: Box<Expr>,
        /// The `inclusive` component of this semantic form.
        inclusive: bool,
        /// The `ty` component of this semantic form.
        ty: Type,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic match pattern alternatives.
pub enum MatchPattern {
    /// Represents the wildcard semantic form.
    Wildcard(Span),
    /// Binds the current matched value.
    Binding(Box<Binding>),
    /// Represents the int semantic form.
    Int(i64, Span),
    /// Represents an integer range semantic form.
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
    /// Represents the bool semantic form.
    Bool(bool, Span),
    /// Represents the string semantic form.
    String(String, Span),
    /// Represents the tag variant semantic form.
    TagVariant {
        /// The `name` component of this semantic form.
        name: String,
        /// Recursive payload pattern.
        payload: Option<Box<MatchPattern>>,
        /// The `span` component of this semantic form.
        span: Span,
    },
    /// Represents the option none semantic form.
    OptionNone(Span),
    /// Represents the option some semantic form.
    OptionSome {
        /// Recursive option payload pattern.
        payload: Box<MatchPattern>,
        /// The `span` component of this semantic form.
        span: Span,
    },
    /// Recursively matches named fields of a struct value.
    Struct {
        /// Field patterns in source order.
        fields: Vec<StructPatternField>,
        /// Full source span.
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Typed recursive pattern for one struct field.
pub struct StructPatternField {
    /// Field name.
    pub name: String,
    /// Field declaration at the pattern site.
    pub name_span: Span,
    /// Recursive field pattern.
    pub pattern: MatchPattern,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic stmt alternatives.
pub enum Stmt {
    /// Represents the bind semantic form.
    Bind {
        /// The `span` component of this semantic form.
        span: Span,
        /// The `binding` component of this semantic form.
        binding: Binding,
        /// The `value` component of this semantic form.
        value: Box<Expr>,
    },
    /// Represents the assign semantic form.
    Assign {
        /// The `span` component of this semantic form.
        span: Span,
        /// The `target` component of this semantic form.
        target: Box<Place>,
        /// The `value` component of this semantic form.
        value: Expr,
    },
    /// Represents the match semantic form.
    Match {
        /// The `span` component of this semantic form.
        span: Span,
        /// The `value` component of this semantic form.
        value: Expr,
        /// The `arms` component of this semantic form.
        arms: Vec<MatchArm>,
    },
    /// Represents the for semantic form.
    For(ForStmt),
    /// Represents the while semantic form.
    While(WhileStmt),
    /// Represents typed inline-assembly.
    Asm(Box<AsmStmt>),
    /// Represents the defer semantic form.
    Defer {
        /// Cleanup executed when leaving the scope.
        block: Block,
        /// Restricts cleanup to an error return.
        error_only: bool,
    },
    /// Represents the break semantic form.
    Break {
        /// Optional loop label targeted by this break.
        label: Option<(String, Span)>,
        /// The `span` component of this semantic form.
        span: Span,
    },
    /// Represents the continue semantic form.
    Continue {
        /// Optional loop label targeted by this continue.
        label: Option<(String, Span)>,
        /// The `span` component of this semantic form.
        span: Span,
    },
    /// Represents the give semantic form.
    Give {
        /// The `span` component of this semantic form.
        span: Span,
        /// Value given to the enclosing block; absent when it produces `void`.
        value: Option<Expr>,
    },
    /// Represents the return semantic form.
    Return {
        /// The `span` component of this semantic form.
        span: Option<Span>,
        /// The `value` component of this semantic form.
        value: Option<Expr>,
    },
    /// Represents the discard semantic form.
    Discard(Expr),
    /// Represents the expr semantic form.
    Expr(Expr),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Direction of one inline-assembly operand.
pub enum AsmDirection {
    /// Register is read by the assembly.
    In,
    /// Register is written by the assembly into an lvalue.
    Out,
    /// Register is read and rewritten back into the lvalue.
    InOut,
}

/// One analyzed inline-assembly operand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsmOperand {
    /// Read, written, or updated direction.
    pub direction: AsmDirection,
    /// Architecture register name.
    pub register: String,
    /// Span of the register name.
    pub register_span: Span,
    /// Analyzed value expression (`in`/`inout` input).
    pub value: Expr,
}

/// An analyzed inline-assembly statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsmStmt {
    /// Assembly template with `$0..$n` operand references.
    pub template: String,
    /// Span of the template literal.
    pub template_span: Span,
    /// Typed operand bindings in declaration order.
    pub operands: Vec<AsmOperand>,
    /// Extra clobbered registers plus `memory`.
    pub clobbers: Vec<String>,
    /// Whether control never returns from this assembly.
    pub noreturn: bool,
    /// Declared recursion contract for this assembly boundary.
    pub contract: RecursionContract,
    /// Full span of the statement.
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic place representation.
pub struct Place {
    /// The `root` component of this semantic value.
    pub root: String,
    /// The `projections` component of this semantic value.
    pub projections: PlaceProjections,
    /// The `ty` component of this semantic value.
    pub ty: Type,
}

/// Semantic place projections alias.
pub type PlaceProjections = SmallVec<[PlaceProjection; 2]>;

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic place projection alternatives.
pub enum PlaceProjection {
    /// Represents the deref semantic form.
    Deref,
    /// Represents the field semantic form.
    Field(String),
    /// Represents the index semantic form.
    Index(Box<Expr>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic expr representation.
pub struct Expr {
    /// The `expr_id` component of this semantic value.
    pub expr_id: ExprId,
    /// The `span` component of this semantic value.
    pub span: Span,
    /// The `kind` component of this semantic value.
    pub kind: ExprKind,
    /// The `ty` component of this semantic value.
    pub ty: Type,
    /// The `const_value` component of this semantic value.
    pub const_value: Option<Value>,
    /// The `resolved_to` component of this semantic value.
    pub resolved_to: Option<Arc<ResolvedName>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic expr kind alternatives.
pub enum ExprKind {
    /// Represents the int semantic form.
    Int(i64),
    /// Represents the float semantic form.
    Float(u64),
    /// Represents the bool semantic form.
    Bool(bool),
    /// Represents the string semantic form.
    String(String),
    /// Represents the array value literal semantic form.
    ArrayValueLiteral(Vec<Expr>),
    /// Represents the struct type literal semantic form.
    StructTypeLiteral(Vec<FieldDecl>),
    /// Represents the struct value literal semantic form.
    StructValueLiteral(Vec<FieldValueExpr>),
    /// Represents the tag value literal semantic form.
    TagValueLiteral {
        /// The `tag_name` component of this semantic form.
        tag_name: String,
        /// The `variant_name` component of this semantic form.
        variant_name: String,
        /// The `value` component of this semantic form.
        value: Option<Box<Expr>>,
    },
    /// Represents the error union ok semantic form.
    ErrorUnionOk(Box<Expr>),
    /// Represents the error union err semantic form.
    ErrorUnionErr(Box<Expr>),
    /// Represents the option none semantic form.
    OptionNone,
    /// Represents the option some semantic form.
    OptionSome(Box<Expr>),
    /// Represents the name semantic form.
    Name(String),
    /// Represents the inferred member semantic form.
    InferredMember(String),
    /// Represents the builtin semantic form.
    Builtin(syntax::BuiltinKind),
    /// Explicit protocol erasure with its compile-time-selected immutable method table.
    ProtocolObject {
        /// Concrete object pointer retained by the dynamic value.
        object: Box<Expr>,
        /// Concrete methods in protocol declaration order.
        methods: Vec<Arc<ResolvedName>>,
    },
    /// Represents the address of semantic form.
    AddressOf(Box<Expr>),
    /// Represents the not semantic form.
    Not(Box<Expr>),
    /// Represents the deref semantic form.
    Deref(Box<Expr>),
    /// Represents the field semantic form.
    Field(Box<Expr>, String),
    /// A method selected from a dynamic protocol table.
    ProtocolMethod {
        /// Dynamic protocol receiver.
        object: Box<Expr>,
        /// Method slot in declaration order.
        method_index: u32,
        /// Source method name.
        name: String,
    },
    /// Represents the slice index semantic form.
    SliceIndex(Box<Expr>, Box<Expr>),
    /// Represents the slice range semantic form.
    SliceRange {
        /// The `base` component of this semantic form.
        base: Box<Expr>,
        /// The `start` component of this semantic form.
        start: Box<Expr>,
        /// The `end` component of this semantic form.
        end: Option<Box<Expr>>,
    },
    /// Represents the call semantic form.
    Call(Box<Expr>, Vec<Expr>),
    /// Represents the try semantic form.
    Try(Box<Expr>),
    /// Represents the or else semantic form.
    OrElse(Box<Expr>, Box<Expr>),
    /// Represents the catch semantic form.
    Catch {
        /// The `expr` component of this semantic form.
        expr: Box<Expr>,
        /// The `binding` component of this semantic form.
        binding: Box<Option<Binding>>,
        /// The `block` component of this semantic form.
        block: Block,
    },
    /// Represents the binary semantic form.
    Binary(Box<Expr>, BinaryOp, Box<Expr>),
    /// Short-circuiting `and` / `or` over two `bool` operands. The right operand
    /// is evaluated only when the left operand does not decide the result.
    Logical(Box<Expr>, syntax::LogicalOpSyntax, Box<Expr>),
    /// Represents the compare semantic form.
    Compare(Box<Expr>, CompareOp, Box<Expr>),
}
