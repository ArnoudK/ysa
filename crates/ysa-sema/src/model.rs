use std::{collections::HashMap, sync::Arc};

use smallvec::SmallVec;
use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareOp {
    Lt,
    Le,
    Eq,
    FloatLt,
    FloatLe,
    FloatEq,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AllocatorKind {
    C,
    Arena,
    Gc,
    Stack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AbiKind {
    C,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetKindValue {
    Native,
    JavaScript,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetArchValue {
    None,
    X86_64,
    Aarch64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetOsValue {
    None,
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ModuleId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ContainerId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DeclId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExprId(pub u32);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ModuleKey {
    SourcePath(Arc<str>),
    Builtin(Arc<str>),
    Synthetic(Arc<str>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CanonicalPath {
    pub module: ModuleKey,
    pub segments: CanonicalPathSegments,
    pub instantiation: Option<Arc<str>>,
}

pub type CanonicalPathSegments = SmallVec<[Arc<str>; 4]>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemanticModule {
    pub module_id: ModuleId,
    pub module_key: ModuleKey,
    pub canonical_path: CanonicalPath,
    pub root_container: ContainerId,
    pub package: Option<String>,
    pub containers: Vec<Container>,
    pub decls: Vec<Decl>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    pub container_id: ContainerId,
    pub kind: ContainerKind,
    pub name: Option<String>,
    pub decl_id: Option<DeclId>,
    pub parent_container_id: Option<ContainerId>,
    pub canonical_path: CanonicalPath,
    pub members: ContainerMembers,
}

pub type ContainerMembers = SmallVec<[DeclId; 8]>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerKind {
    Module,
    Struct,
    Tag,
    Protocol,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decl {
    Struct(StructDecl),
    Protocol(ProtocolDecl),
    Const(ConstDecl),
    Proc(ProcDecl),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeclHead {
    Struct(StructDecl),
    Protocol(ProtocolDecl),
    Const(ConstHead),
    Proc(ProcHead),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructDecl {
    pub decl_id: DeclId,
    pub container_id: ContainerId,
    pub parent_container_id: ContainerId,
    pub canonical_path: CanonicalPath,
    pub name: String,
    pub kind: AggregateKind,
    pub definition_span: Span,
    pub note: Option<syntax::Note>,
    pub fields: StructFields,
}

pub type StructFields = SmallVec<[FieldDecl; 4]>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AggregateKind {
    Struct,
    Tag,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcHead {
    pub decl_id: DeclId,
    pub container_id: ContainerId,
    pub canonical_path: CanonicalPath,
    pub name: String,
    pub definition_span: Span,
    pub note: Option<syntax::Note>,
    pub comptime: bool,
    pub params: ProcParams,
    pub return_type: Type,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcDecl {
    pub decl_id: DeclId,
    pub container_id: ContainerId,
    pub canonical_path: CanonicalPath,
    pub name: String,
    pub definition_span: Span,
    pub note: Option<syntax::Note>,
    pub comptime: bool,
    pub params: ProcParams,
    pub return_type: Type,
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstHead {
    pub decl_id: DeclId,
    pub container_id: ContainerId,
    pub canonical_path: CanonicalPath,
    pub name: String,
    pub definition_span: Span,
    pub note: Option<syntax::Note>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtocolDecl {
    pub decl_id: DeclId,
    pub container_id: ContainerId,
    pub parent_container_id: ContainerId,
    pub canonical_path: CanonicalPath,
    pub name: String,
    pub definition_span: Span,
    pub note: Option<syntax::Note>,
    pub methods: Vec<ProcHead>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstDecl {
    pub decl_id: DeclId,
    pub container_id: ContainerId,
    pub canonical_path: CanonicalPath,
    pub name: String,
    pub definition_span: Span,
    pub note: Option<syntax::Note>,
    pub ty: Type,
    pub value: Expr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcParam {
    pub binding: Binding,
    pub mode: ParamMode,
    pub constraints: ProtocolConstraints,
}

pub type ProcParams = SmallVec<[ProcParam; 4]>;
pub type ProtocolConstraints = SmallVec<[ProtocolConstraint; 1]>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtocolConstraint {
    pub protocol_name: String,
    pub protocol_span: Span,
    pub protocol_decl_id: Option<DeclId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamMode {
    Comptime,
    Runtime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcBodyResult {
    pub proc: ProcDecl,
    pub expr_facts: Vec<ExprFact>,
    pub specialization_uses: Vec<SpecializationUse>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecializationUse {
    pub source: CanonicalPath,
    pub instantiated: CanonicalPath,
    pub type_args: Vec<(String, Type)>,
    pub call_span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExprFact {
    pub expr_id: ExprId,
    pub span: Span,
    pub ty: Type,
    pub const_value: Option<Value>,
    pub resolved_to: Option<Arc<ResolvedName>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedName {
    pub name: String,
    pub definition_module: ModuleKey,
    pub definition_span: Span,
    pub kind: ResolvedKind,
    pub canonical_path: Option<CanonicalPath>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedKind {
    Local,
    Decl,
    ContainerMember,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeReference {
    pub span: Span,
    pub name: String,
    pub definition_span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldDecl {
    pub name: String,
    pub definition_span: Span,
    pub mutable: bool,
    pub ty: Type,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldValueExpr {
    pub name: String,
    pub definition_span: Span,
    pub value: Expr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub name: String,
    pub definition_span: Span,
    pub note: Option<syntax::Note>,
    pub ty: Type,
    pub reassignable: bool,
    pub mutable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub statements: Vec<Stmt>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchArm {
    pub pattern: MatchPattern,
    pub block: Block,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhileStmt {
    pub span: Span,
    pub condition: Expr,
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForStmt {
    pub span: Span,
    pub source: ForSource,
    pub bindings: Vec<Binding>,
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForSource {
    Slice {
        value: Expr,
        element_ty: Type,
    },
    Range {
        start: Expr,
        end: Expr,
        inclusive: bool,
        ty: Type,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatchPattern {
    Wildcard(Span),
    Int(i64, Span),
    Bool(bool, Span),
    String(String, Span),
    TagVariant {
        name: String,
        binding: Option<Binding>,
        span: Span,
    },
    OptionNone(Span),
    OptionSome {
        binding: Option<Binding>,
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stmt {
    Bind {
        span: Span,
        binding: Binding,
        value: Expr,
    },
    Assign {
        span: Span,
        target: Place,
        value: Expr,
    },
    Match {
        span: Span,
        value: Expr,
        arms: Vec<MatchArm>,
    },
    For(ForStmt),
    While(WhileStmt),
    Defer(Block),
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
    Give {
        span: Span,
        value: Expr,
    },
    Return {
        span: Option<Span>,
        value: Option<Expr>,
    },
    Expr(Expr),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub root: String,
    pub projections: PlaceProjections,
    pub ty: Type,
}

pub type PlaceProjections = SmallVec<[PlaceProjection; 2]>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceProjection {
    Deref,
    Field(String),
    Index(Expr),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expr {
    pub expr_id: ExprId,
    pub span: Span,
    pub kind: ExprKind,
    pub ty: Type,
    pub const_value: Option<Value>,
    pub resolved_to: Option<Arc<ResolvedName>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExprKind {
    Int(i64),
    Float(u64),
    Bool(bool),
    String(String),
    ArrayValueLiteral(Vec<Expr>),
    StructTypeLiteral(Vec<FieldDecl>),
    StructValueLiteral(Vec<FieldValueExpr>),
    TagValueLiteral {
        tag_name: String,
        variant_name: String,
        value: Option<Box<Expr>>,
    },
    ErrorUnionOk(Box<Expr>),
    ErrorUnionErr(Box<Expr>),
    OptionNone,
    OptionSome(Box<Expr>),
    Name(String),
    InferredMember(String),
    Builtin(syntax::BuiltinKind),
    AddressOf(Box<Expr>),
    Not(Box<Expr>),
    Deref(Box<Expr>),
    Field(Box<Expr>, String),
    SliceIndex(Box<Expr>, Box<Expr>),
    SliceRange {
        base: Box<Expr>,
        start: Box<Expr>,
        end: Option<Box<Expr>>,
    },
    Call(Box<Expr>, Vec<Expr>),
    Try(Box<Expr>),
    OrElse(Box<Expr>, Box<Expr>),
    Catch {
        expr: Box<Expr>,
        binding: Option<Binding>,
        block: Block,
    },
    Binary(Box<Expr>, BinaryOp, Box<Expr>),
    Compare(Box<Expr>, CompareOp, Box<Expr>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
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
    Slice {
        element: Arc<Type>,
        zero_terminated: bool,
        mutable: bool,
        gc_managed: bool,
        allocator: Option<AllocatorKind>,
    },
    UnknownArray {
        element: Arc<Type>,
        zero_terminated: bool,
        mutable: bool,
        gc_managed: bool,
        allocator: Option<AllocatorKind>,
    },
    FixedArray {
        element: Arc<Type>,
        len: u64,
    },
    Option(Arc<Type>),
    ErrorUnion {
        error: Arc<Type>,
        payload: Arc<Type>,
    },
    Pointer {
        pointee: Arc<Type>,
        mutable: bool,
        gc_managed: bool,
        allocator: Option<AllocatorKind>,
    },
    Proc {
        params: ProcTypeParams,
        return_type: Arc<Type>,
    },
    Aggregate(AggregateType),
    Module(CanonicalPath),
    ConstInt,
    ConstFloat,
    Unit,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct AggregateType {
    pub decl_id: DeclId,
    pub module_key: Option<ModuleKey>,
    pub name: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcTypeParam {
    pub name: String,
    pub ty: Type,
}

pub type ProcTypeParams = Arc<[ProcTypeParam]>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Int(i64),
    Float(u64),
    Bool(bool),
    String(String),
    Struct(Vec<(String, Value)>),
    Array(Vec<Value>),
    Allocator(AllocatorKind),
    Null(Type),
    Abi(AbiKind),
    TargetKind(TargetKindValue),
    TargetArch(TargetArchValue),
    TargetOs(TargetOsValue),
    OptionNone,
    OptionSome(Box<Value>),
    Builtin(syntax::BuiltinKind),
    ExternProc {
        abi: AbiKind,
        symbol: String,
        ty: Type,
    },
    ProcRef {
        canonical_path: CanonicalPath,
        ty: Type,
    },
    Type(Type),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkDirectiveKind {
    SystemLibrary,
    JsModule,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkDirective {
    pub span: Span,
    pub kind: LinkDirectiveKind,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnalysisResult {
    pub module: SemanticModule,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclaredModule {
    pub module_id: ModuleId,
    pub module_key: ModuleKey,
    pub canonical_path: CanonicalPath,
    pub root_container: ContainerId,
    pub package: Option<String>,
    pub containers: Vec<Container>,
    pub source_heads: Vec<DeclHead>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct InstantiationKey(pub String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provenance {
    pub origin_module_key: ModuleKey,
    pub origin_span: Span,
    pub origin_decl_id: Option<DeclId>,
    pub origin_container_id: Option<ContainerId>,
    pub instantiation_key: Option<InstantiationKey>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedDecl {
    pub decl_id: DeclId,
    pub head: DeclHead,
    pub canonical_path: CanonicalPath,
    pub syntax: Option<GeneratedDeclSyntax>,
    pub provenance: Provenance,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedContainer {
    pub container_id: ContainerId,
    pub container: Container,
    pub canonical_path: CanonicalPath,
    pub provenance: Provenance,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistrationRequest {
    Struct {
        head: StructDecl,
        container: Container,
        provenance: Provenance,
    },
    Const {
        head: ConstHead,
        syntax: Option<syntax::ConstSyntax>,
        provenance: Provenance,
    },
    Proc {
        head: ProcHead,
        syntax: Option<syntax::ProcSyntax>,
        provenance: Provenance,
    },
    Specialization {
        source: CanonicalPath,
        head: ProcHead,
        syntax: syntax::ProcSyntax,
        type_args: Vec<(String, Type)>,
        provenance: Provenance,
    },
    ContainerMember {
        container_id: ContainerId,
        member_decl_id: DeclId,
        provenance: Provenance,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElaboratedModule {
    pub module_id: ModuleId,
    pub module_key: ModuleKey,
    pub canonical_path: CanonicalPath,
    pub root_container: ContainerId,
    pub package: Option<String>,
    pub containers: Vec<Container>,
    pub source_heads: Vec<DeclHead>,
    pub generated_decls: Vec<GeneratedDecl>,
    pub generated_containers: Vec<GeneratedContainer>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GeneratedDeclSyntax {
    Const(syntax::ConstSyntax),
    Proc(syntax::ProcSyntax),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElaborationResult {
    pub module: ElaboratedModule,
    pub requests: Vec<RegistrationRequest>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestCollectionResult {
    pub requests: Vec<RegistrationRequest>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkCollectionResult {
    pub directives: Vec<LinkDirective>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypedModule {
    pub module: SemanticModule,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct StructTable {
    by_name: HashMap<String, (ModuleKey, DeclId)>,
    infos: HashMap<(ModuleKey, DeclId), StructInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct DeclTable {
    by_name: HashMap<String, DeclId>,
    by_id: DeclInfoById,
    by_owner_container: HashMap<ContainerId, HashMap<String, DeclId>>,
    container_parents: HashMap<ContainerId, Option<ContainerId>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
struct DeclInfoById {
    entries: Vec<Option<DeclInfo>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructInfo {
    pub name: String,
    pub decl_id: DeclId,
    pub container_id: ContainerId,
    pub canonical_path: CanonicalPath,
    pub definition_span: Span,
    pub kind: AggregateKind,
    pub fields: HashMap<String, FieldDecl>,
    pub layout: StructLayout,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructLayout {
    pub size: u64,
    pub align: u64,
    pub fields: Vec<FieldLayout>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldLayout {
    pub name: String,
    pub offset: u64,
    pub size: u64,
    pub align: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetLayout {
    pub pointer_size: u64,
    pub pointer_align: u64,
    pub isize_size: u64,
    pub isize_align: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypeLayout {
    pub size: u64,
    pub align: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleInfo {
    pub decls: DeclTable,
    pub structs: StructTable,
    pub proc_heads: HashMap<CanonicalPath, ProcHead>,
    pub protocol_heads: HashMap<DeclId, ProtocolDecl>,
}

pub type ModuleRegistry = HashMap<CanonicalPath, ModuleInfo>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclInfo {
    pub decl_id: DeclId,
    pub name: String,
    pub owner_container_id: ContainerId,
    pub container_id: ContainerId,
    pub definition_span: Span,
    pub canonical_path: CanonicalPath,
    pub ty: Type,
    pub const_value: Option<Value>,
}

impl DeclHead {
    pub(crate) fn canonical_module_key(&self) -> ModuleKey {
        match self {
            DeclHead::Struct(item) => item.canonical_path.module.clone(),
            DeclHead::Protocol(item) => item.canonical_path.module.clone(),
            DeclHead::Const(item) => item.canonical_path.module.clone(),
            DeclHead::Proc(item) => item.canonical_path.module.clone(),
        }
    }
}

impl Type {
    pub fn display(&self) -> String {
        match self {
            Type::Type => "type".to_string(),
            Type::Allocator => "Allocator".to_string(),
            Type::Gc => "GC".to_string(),
            Type::Abi => "Abi".to_string(),
            Type::Target => "Target".to_string(),
            Type::TargetKind => "TargetKind".to_string(),
            Type::TargetArch => "TargetArch".to_string(),
            Type::TargetOs => "TargetOs".to_string(),
            Type::Link => "Link".to_string(),
            Type::LinkSet => "LinkSet".to_string(),
            Type::Bool => "bool".to_string(),
            Type::I8 => "i8".to_string(),
            Type::I16 => "i16".to_string(),
            Type::I32 => "i32".to_string(),
            Type::I64 => "i64".to_string(),
            Type::U8 => "u8".to_string(),
            Type::U16 => "u16".to_string(),
            Type::U32 => "u32".to_string(),
            Type::U64 => "u64".to_string(),
            Type::F32 => "f32".to_string(),
            Type::F64 => "f64".to_string(),
            Type::String => "string".to_string(),
            Type::Slice {
                element,
                zero_terminated,
                mutable,
                allocator: Some(allocator),
                ..
            } => {
                let prefix = if *zero_terminated { "[:0]" } else { "[]" };
                let mutability = if *mutable { "mut " } else { "" };
                format!(
                    "{prefix}({}){mutability}{}",
                    allocator.display(),
                    element.display()
                )
            }
            Type::Slice {
                element,
                zero_terminated,
                mutable,
                ..
            } => {
                let prefix = if *zero_terminated { "[:0]" } else { "[]" };
                let mutability = if *mutable { "mut " } else { "" };
                format!("{prefix}{mutability}{}", element.display())
            }
            Type::UnknownArray {
                element,
                zero_terminated,
                mutable,
                ..
            } => {
                let prefix = if *zero_terminated { "[*:0]" } else { "[*]" };
                let mutability = if *mutable { "mut " } else { "" };
                format!("{prefix}{mutability}{}", element.display())
            }
            Type::FixedArray { element, len } => {
                format!("[{len}]{}", element.display())
            }
            Type::Option(inner) => format!("?{}", inner.display()),
            Type::ErrorUnion { error, payload } => {
                format!("{}!{}", error.display(), payload.display())
            }
            Type::Pointer {
                pointee,
                mutable,
                allocator: Some(allocator),
                ..
            } => {
                if *mutable {
                    format!("^mut ({}){}", allocator.display(), pointee.display())
                } else {
                    format!("^({}){}", allocator.display(), pointee.display())
                }
            }
            Type::Pointer {
                pointee, mutable, ..
            } => {
                if *mutable {
                    format!("^mut {}", pointee.display())
                } else {
                    format!("^{}", pointee.display())
                }
            }
            Type::Proc {
                params,
                return_type,
            } => {
                let mut display = String::from("proc(");
                for (index, param) in params.iter().enumerate() {
                    if index > 0 {
                        display.push_str(", ");
                    }
                    display.push_str(&param.name);
                    display.push_str(": ");
                    display.push_str(&param.ty.display());
                }
                display.push_str(") ");
                display.push_str(&return_type.display());
                display
            }
            Type::Aggregate(aggregate) => aggregate.name.to_string(),
            Type::Module(_) => "module".to_string(),
            Type::ConstInt => "untyped int".to_string(),
            Type::ConstFloat => "untyped float".to_string(),
            Type::Unit => "void".to_string(),
            Type::Unknown => "_".to_string(),
        }
    }
}

pub fn substitute_type_args(ty: &Type, type_args: &[(String, Type)]) -> Type {
    if let Type::Aggregate(aggregate) = ty
        && aggregate.module_key.is_none()
        && let Some((_, replacement)) = type_args
            .iter()
            .find(|(name, _)| name.as_str() == aggregate.name.as_ref())
    {
        return replacement.clone();
    }
    match ty {
        Type::Slice {
            element,
            zero_terminated,
            mutable,
            gc_managed,
            allocator,
        } => Type::Slice {
            element: Arc::new(substitute_type_args(element, type_args)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            gc_managed: *gc_managed,
            allocator: *allocator,
        },
        Type::UnknownArray {
            element,
            zero_terminated,
            mutable,
            gc_managed,
            allocator,
        } => Type::UnknownArray {
            element: Arc::new(substitute_type_args(element, type_args)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            gc_managed: *gc_managed,
            allocator: *allocator,
        },
        Type::FixedArray { element, len } => Type::FixedArray {
            element: Arc::new(substitute_type_args(element, type_args)),
            len: *len,
        },
        Type::Pointer {
            pointee,
            mutable,
            gc_managed,
            allocator,
        } => Type::Pointer {
            pointee: Arc::new(substitute_type_args(pointee, type_args)),
            mutable: *mutable,
            gc_managed: *gc_managed,
            allocator: *allocator,
        },
        Type::Option(inner) => Type::Option(Arc::new(substitute_type_args(inner, type_args))),
        Type::ErrorUnion { error, payload } => Type::ErrorUnion {
            error: Arc::new(substitute_type_args(error, type_args)),
            payload: Arc::new(substitute_type_args(payload, type_args)),
        },
        Type::Proc {
            params,
            return_type,
        } => Type::Proc {
            params: params
                .iter()
                .map(|param| ProcTypeParam {
                    name: param.name.clone(),
                    ty: substitute_type_args(&param.ty, type_args),
                })
                .collect(),
            return_type: Arc::new(substitute_type_args(return_type, type_args)),
        },
        Type::Aggregate(aggregate) if aggregate.module_key.is_none() => {
            let mut name = aggregate.name.to_string();
            for (arg_name, replacement) in type_args {
                name = name.replace(
                    &format!("({arg_name})"),
                    &format!("({})", replacement.display()),
                );
                name = name.replace(
                    &format!(", {arg_name}"),
                    &format!(", {}", replacement.display()),
                );
            }
            Type::Aggregate(AggregateType {
                decl_id: aggregate.decl_id,
                module_key: None,
                name: name.into(),
            })
        }
        _ => ty.clone(),
    }
}

pub fn specialization_key_for_type(ty: &Type) -> String {
    match ty {
        Type::Slice {
            element,
            zero_terminated,
            mutable,
            gc_managed,
            allocator,
        } => format!(
            "{}{}{}{}{}",
            if *zero_terminated { "[:0]" } else { "[]" },
            allocator
                .map(|allocator| format!("({})", allocator.display()))
                .unwrap_or_default(),
            if *mutable { "mut " } else { "" },
            if *gc_managed { "gc " } else { "" },
            specialization_key_for_type(element)
        ),
        Type::UnknownArray {
            element,
            zero_terminated,
            mutable,
            gc_managed,
            allocator,
        } => format!(
            "{}{}{}{}{}",
            if *zero_terminated { "[*:0]" } else { "[*]" },
            allocator
                .map(|allocator| format!("({})", allocator.display()))
                .unwrap_or_default(),
            if *mutable { "mut " } else { "" },
            if *gc_managed { "gc " } else { "" },
            specialization_key_for_type(element)
        ),
        Type::FixedArray { element, len } => {
            format!("[{len}]{}", specialization_key_for_type(element))
        }
        Type::Pointer {
            pointee,
            mutable,
            gc_managed,
            allocator,
        } => format!(
            "^{}{}{}{}",
            if *mutable { "mut " } else { "" },
            allocator
                .map(|allocator| format!("({})", allocator.display()))
                .unwrap_or_default(),
            if *gc_managed { "gc " } else { "" },
            specialization_key_for_type(pointee)
        ),
        Type::Option(inner) => format!("?{}", specialization_key_for_type(inner)),
        Type::ErrorUnion { error, payload } => format!(
            "{}!{}",
            specialization_key_for_type(error),
            specialization_key_for_type(payload)
        ),
        Type::Proc {
            params,
            return_type,
        } => {
            let mut key = String::from("proc(");
            for (index, param) in params.iter().enumerate() {
                if index > 0 {
                    key.push(',');
                }
                key.push_str(&param.name);
                key.push(':');
                key.push_str(&specialization_key_for_type(&param.ty));
            }
            key.push(')');
            key.push_str(&specialization_key_for_type(return_type));
            key
        }
        Type::Aggregate(aggregate) => match &aggregate.module_key {
            Some(module_key) => format!(
                "aggregate({:?},decl:{},name:{})",
                module_key, aggregate.decl_id.0, aggregate.name
            ),
            None => format!("aggregate(unresolved:{})", aggregate.name),
        },
        Type::Module(path) => format!("module({})", path.mangle()),
        _ => ty.display(),
    }
}

impl ModuleKey {
    pub fn display(&self) -> &str {
        match self {
            ModuleKey::SourcePath(path) => path,
            ModuleKey::Builtin(name) => name,
            ModuleKey::Synthetic(name) => name,
        }
    }
}

impl AggregateType {
    pub const UNRESOLVED_DECL_ID: DeclId = DeclId(u32::MAX);

    pub fn unresolved(name: impl Into<Arc<str>>) -> Self {
        Self {
            decl_id: Self::UNRESOLVED_DECL_ID,
            module_key: None,
            name: name.into(),
        }
    }

    pub fn is_resolved(&self) -> bool {
        self.decl_id != Self::UNRESOLVED_DECL_ID && self.module_key.is_some()
    }
}

impl Type {
    pub fn uses_gc_managed_refs(&self) -> bool {
        match self {
            Type::Slice {
                element,
                gc_managed,
                ..
            }
            | Type::UnknownArray {
                element,
                gc_managed,
                ..
            } => *gc_managed || element.uses_gc_managed_refs(),
            Type::FixedArray { element, .. } => element.uses_gc_managed_refs(),
            Type::Option(inner) => inner.uses_gc_managed_refs(),
            Type::ErrorUnion { error, payload } => {
                error.uses_gc_managed_refs() || payload.uses_gc_managed_refs()
            }
            Type::Pointer {
                pointee,
                gc_managed,
                ..
            } => *gc_managed || pointee.uses_gc_managed_refs(),
            Type::Proc {
                params,
                return_type,
            } => {
                params.iter().any(|param| param.ty.uses_gc_managed_refs())
                    || return_type.uses_gc_managed_refs()
            }
            _ => false,
        }
    }

    pub fn allocator_kind(&self) -> Option<AllocatorKind> {
        match self {
            Type::Slice { allocator, .. }
            | Type::UnknownArray { allocator, .. }
            | Type::Pointer { allocator, .. } => *allocator,
            _ => None,
        }
    }
}

impl AllocatorKind {
    pub fn display(self) -> &'static str {
        match self {
            Self::C => ".c_alloc",
            Self::Arena => ".arena_alloc",
            Self::Gc => "GC allocator",
            Self::Stack => ".stack",
        }
    }
}

impl AbiKind {
    pub fn display(self) -> &'static str {
        match self {
            Self::C => ".c",
        }
    }
}

impl TargetKindValue {
    pub fn display(self) -> &'static str {
        match self {
            Self::Native => ".native",
            Self::JavaScript => ".javascript",
        }
    }
}

impl TargetArchValue {
    pub fn display(self) -> &'static str {
        match self {
            Self::None => ".none",
            Self::X86_64 => ".x86_64",
            Self::Aarch64 => ".aarch64",
        }
    }
}

impl TargetOsValue {
    pub fn display(self) -> &'static str {
        match self {
            Self::None => ".none",
            Self::Linux => ".linux",
        }
    }
}

impl PartialEq for AggregateType {
    fn eq(&self, other: &Self) -> bool {
        if self.is_resolved() && other.is_resolved() {
            return self.module_key == other.module_key && self.decl_id == other.decl_id;
        }
        self.name == other.name && (!self.is_resolved() || !other.is_resolved())
    }
}

impl Eq for AggregateType {}

impl StructTable {
    pub fn insert(&mut self, info: StructInfo) {
        let key = (info.canonical_path.module.clone(), info.decl_id);
        self.by_name.insert(info.name.clone(), key.clone());
        self.infos.insert(key, info);
    }

    pub fn get(&self, name: &str) -> Option<&StructInfo> {
        let key = self.by_name.get(name)?;
        self.infos.get(key)
    }

    pub fn get_by_id(&self, module_key: &ModuleKey, decl_id: DeclId) -> Option<&StructInfo> {
        self.infos.get(&(module_key.clone(), decl_id))
    }

    pub fn get_aggregate(&self, aggregate: &AggregateType) -> Option<&StructInfo> {
        aggregate
            .module_key
            .as_ref()
            .and_then(|module_key| self.get_by_id(module_key, aggregate.decl_id))
            .or_else(|| self.get(&aggregate.name))
    }

    pub fn aggregate_type(&self, name: &str) -> Option<AggregateType> {
        let info = self.get(name)?;
        Some(AggregateType {
            decl_id: info.decl_id,
            module_key: Some(info.canonical_path.module.clone()),
            name: info.name.clone().into(),
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = &StructInfo> {
        self.infos.values()
    }
}

impl DeclInfoById {
    fn insert(&mut self, decl_id: DeclId, info: DeclInfo) {
        let index = decl_id.0 as usize;
        if self.entries.len() <= index {
            self.entries.resize_with(index + 1, || None);
        }
        self.entries[index] = Some(info);
    }

    fn get(&self, decl_id: DeclId) -> Option<&DeclInfo> {
        self.entries.get(decl_id.0 as usize)?.as_ref()
    }

    fn get_mut(&mut self, decl_id: DeclId) -> Option<&mut DeclInfo> {
        self.entries.get_mut(decl_id.0 as usize)?.as_mut()
    }

    fn values(&self) -> impl Iterator<Item = &DeclInfo> {
        self.entries.iter().filter_map(Option::as_ref)
    }
}

impl DeclTable {
    pub fn insert(&mut self, info: DeclInfo) {
        self.by_name.insert(info.name.clone(), info.decl_id);
        self.by_owner_container
            .entry(info.owner_container_id)
            .or_default()
            .insert(info.name.clone(), info.decl_id);
        self.by_id.insert(info.decl_id, info);
    }

    pub fn register_container_parent(
        &mut self,
        container_id: ContainerId,
        parent_container_id: Option<ContainerId>,
    ) {
        self.container_parents
            .insert(container_id, parent_container_id);
    }

    pub fn contains_key(&self, name: &str) -> bool {
        self.by_name.contains_key(name)
    }

    pub fn get(&self, name: &str) -> Option<&DeclInfo> {
        let decl_id = *self.by_name.get(name)?;
        self.by_id.get(decl_id)
    }

    pub fn get_by_id(&self, decl_id: DeclId) -> Option<&DeclInfo> {
        self.by_id.get(decl_id)
    }

    pub fn update_value(&mut self, decl_id: DeclId, ty: Type, const_value: Option<Value>) {
        let Some(info) = self.by_id.get_mut(decl_id) else {
            return;
        };
        info.ty = ty;
        info.const_value = const_value;
    }

    pub fn resolve_in_scope(&self, container_id: ContainerId, name: &str) -> Option<&DeclInfo> {
        let mut current = Some(container_id);
        while let Some(scope) = current {
            if let Some(decl_id) = self
                .by_owner_container
                .get(&scope)
                .and_then(|members| members.get(name))
            {
                return self.by_id.get(*decl_id);
            }
            current = self.container_parents.get(&scope).copied().flatten();
        }
        None
    }

    pub fn resolve_member(&self, container_id: ContainerId, name: &str) -> Option<&DeclInfo> {
        let decl_id = self
            .by_owner_container
            .get(&container_id)
            .and_then(|members| members.get(name))?;
        self.by_id.get(*decl_id)
    }

    pub fn all(&self) -> Vec<&DeclInfo> {
        let mut infos = self.by_id.values().collect::<Vec<_>>();
        infos.sort_by(|left, right| left.name.cmp(&right.name));
        infos
    }
}

impl CanonicalPath {
    pub fn new(module: ModuleKey) -> Self {
        Self {
            module,
            segments: CanonicalPathSegments::new(),
            instantiation: None,
        }
    }

    pub fn child(&self, name: impl AsRef<str>) -> Self {
        let mut segments = self.segments.clone();
        segments.push(Arc::from(name.as_ref()));
        Self {
            module: self.module.clone(),
            segments,
            instantiation: self.instantiation.clone(),
        }
    }

    pub fn with_instantiation(&self, instantiation: impl Into<String>) -> Self {
        let mut path = self.clone();
        path.instantiation = Some(Arc::from(instantiation.into()));
        path
    }

    pub fn mangle(&self) -> String {
        let mut out = self.module.display().replace("::", "_");
        if !self.segments.is_empty() {
            out.push_str("::");
            push_path_segments(&mut out, &self.segments, "::");
        }
        if let Some(instantiation) = &self.instantiation {
            out.push_str("::");
            out.push_str(instantiation);
        }
        out
    }
}

pub fn display_path_segments(segments: &[Arc<str>], separator: &str) -> String {
    let mut out = String::new();
    push_path_segments(&mut out, segments, separator);
    out
}

fn push_path_segments(out: &mut String, segments: &[Arc<str>], separator: &str) {
    for (index, segment) in segments.iter().enumerate() {
        if index > 0 {
            out.push_str(separator);
        }
        out.push_str(segment);
    }
}
