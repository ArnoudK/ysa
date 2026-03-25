use std::{collections::HashMap, sync::Arc};

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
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
    SourcePath(String),
    Builtin(String),
    Synthetic(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CanonicalPath {
    pub module: ModuleKey,
    pub segments: Vec<String>,
    pub instantiation: Option<String>,
}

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
    pub members: Vec<DeclId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerKind {
    Module,
    Struct,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decl {
    Struct(StructDecl),
    Proc(ProcDecl),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeclHead {
    Struct(StructDecl),
    Proc(ProcHead),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructDecl {
    pub decl_id: DeclId,
    pub container_id: ContainerId,
    pub parent_container_id: ContainerId,
    pub canonical_path: CanonicalPath,
    pub name: String,
    pub definition_span: Span,
    pub note: Option<syntax::Note>,
    pub fields: Vec<FieldDecl>,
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
    pub params: Vec<ProcParam>,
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
    pub params: Vec<ProcParam>,
    pub return_type: Type,
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcParam {
    pub binding: Binding,
    pub mode: ParamMode,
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
    pub diagnostics: Vec<Diagnostic>,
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
    Return {
        span: Option<Span>,
        value: Option<Expr>,
    },
    Expr(Expr),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub root: String,
    pub projections: Vec<PlaceProjection>,
    pub ty: Type,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceProjection {
    Deref,
    Field(String),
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
    Bool(bool),
    String(String),
    StructTypeLiteral(Vec<FieldDecl>),
    StructValueLiteral(Vec<FieldValueExpr>),
    Name(String),
    Builtin(String),
    AddressOf(Box<Expr>),
    Deref(Box<Expr>),
    Field(Box<Expr>, String),
    Call(Box<Expr>, Vec<Expr>),
    Binary(Box<Expr>, BinaryOp, Box<Expr>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Type,
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    Isize,
    Usize,
    F32,
    F64,
    String,
    Slice(Arc<Type>),
    Pointer { pointee: Arc<Type>, mutable: bool },
    Struct(String),
    Module(CanonicalPath),
    ConstInt,
    Unit,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Int(i64),
    Bool(bool),
    String(String),
    Builtin(String),
    Type(Type),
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
    Proc {
        head: ProcHead,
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
pub struct TypedModule {
    pub module: SemanticModule,
    pub diagnostics: Vec<Diagnostic>,
}

pub type StructTable = HashMap<String, StructInfo>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructInfo {
    pub decl_id: DeclId,
    pub container_id: ContainerId,
    pub definition_span: Span,
    pub fields: HashMap<String, Type>,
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

pub type DeclTable = HashMap<String, DeclInfo>;
pub type ModuleRegistry = HashMap<CanonicalPath, ModuleMembers>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleMembers {
    pub members: HashMap<String, ModuleMemberInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleMemberInfo {
    pub canonical_path: CanonicalPath,
    pub definition_span: Span,
    pub ty: Type,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclInfo {
    pub decl_id: DeclId,
    pub container_id: ContainerId,
    pub definition_span: Span,
    pub canonical_path: CanonicalPath,
    pub ty: Type,
}

impl DeclHead {
    pub(crate) fn canonical_module_key(&self) -> ModuleKey {
        match self {
            DeclHead::Struct(item) => item.canonical_path.module.clone(),
            DeclHead::Proc(item) => item.canonical_path.module.clone(),
        }
    }
}

impl Type {
    pub fn display(&self) -> String {
        match self {
            Type::Type => "type".to_string(),
            Type::Bool => "bool".to_string(),
            Type::I8 => "i8".to_string(),
            Type::I16 => "i16".to_string(),
            Type::I32 => "i32".to_string(),
            Type::I64 => "i64".to_string(),
            Type::U8 => "u8".to_string(),
            Type::U16 => "u16".to_string(),
            Type::U32 => "u32".to_string(),
            Type::U64 => "u64".to_string(),
            Type::Isize => "isize".to_string(),
            Type::Usize => "usize".to_string(),
            Type::F32 => "f32".to_string(),
            Type::F64 => "f64".to_string(),
            Type::String => "string".to_string(),
            Type::Slice(element) => format!("[]{}", element.display()),
            Type::Pointer { pointee, mutable } => {
                if *mutable {
                    format!("^mut {}", pointee.display())
                } else {
                    format!("^{}", pointee.display())
                }
            }
            Type::Struct(name) => name.clone(),
            Type::Module(_) => "module".to_string(),
            Type::ConstInt => "untyped int".to_string(),
            Type::Unit => "unit".to_string(),
            Type::Unknown => "_".to_string(),
        }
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

impl CanonicalPath {
    pub fn new(module: ModuleKey) -> Self {
        Self {
            module,
            segments: Vec::new(),
            instantiation: None,
        }
    }

    pub fn child(&self, name: impl Into<String>) -> Self {
        let mut segments = self.segments.clone();
        segments.push(name.into());
        Self {
            module: self.module.clone(),
            segments,
            instantiation: None,
        }
    }

    pub fn with_instantiation(&self, instantiation: impl Into<String>) -> Self {
        let mut path = self.clone();
        path.instantiation = Some(instantiation.into());
        path
    }

    pub fn mangle(&self) -> String {
        let mut out = self.module.display().replace("::", "_");
        if !self.segments.is_empty() {
            out.push_str("::");
            out.push_str(&self.segments.join("::"));
        }
        if let Some(instantiation) = &self.instantiation {
            out.push_str("::");
            out.push_str(instantiation);
        }
        out
    }
}
