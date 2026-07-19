use std::{collections::HashMap, sync::Arc};

use smallvec::SmallVec;
use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Semantic binary op alternatives.
pub enum BinaryOp {
    /// Represents the add semantic form.
    Add,
    /// Represents the sub semantic form.
    Sub,
    /// Represents the mul semantic form.
    Mul,
    /// Represents the div semantic form.
    Div,
    /// Represents the rem semantic form.
    Rem,
    /// Represents the float add semantic form.
    FloatAdd,
    /// Represents the float sub semantic form.
    FloatSub,
    /// Represents the float mul semantic form.
    FloatMul,
    /// Represents the float div semantic form.
    FloatDiv,
    /// Represents the float rem semantic form.
    FloatRem,
    /// Represents the add wrap semantic form.
    AddWrap,
    /// Represents the sub wrap semantic form.
    SubWrap,
    /// Represents the mul wrap semantic form.
    MulWrap,
    /// Represents the bit and semantic form.
    BitAnd,
    /// Represents the bit or semantic form.
    BitOr,
    /// Represents the bit xor semantic form.
    BitXor,
    /// Represents the bit shl semantic form.
    BitShl,
    /// Represents the bit shr semantic form.
    BitShr,
    /// Represents the bit rot l semantic form.
    BitRotL,
    /// Represents the bit rot r semantic form.
    BitRotR,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Semantic compare op alternatives.
pub enum CompareOp {
    /// Represents the lt semantic form.
    Lt,
    /// Represents the le semantic form.
    Le,
    /// Represents the eq semantic form.
    Eq,
    /// Represents the float lt semantic form.
    FloatLt,
    /// Represents the float le semantic form.
    FloatLe,
    /// Represents the float eq semantic form.
    FloatEq,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic allocator kind alternatives.
pub enum AllocatorKind {
    /// Represents the c semantic form.
    C,
    /// Represents the arena semantic form.
    Arena,
    /// Represents the gc semantic form.
    Gc,
    /// Represents the stack semantic form.
    Stack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic abi kind alternatives.
pub enum AbiKind {
    /// Represents the c semantic form.
    C,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// GC interaction policy for a native extern declaration.
pub enum ExternGcMode {
    /// GC-managed values may not cross the native boundary.
    Safe,
    /// GC-managed values are borrowed for the dynamic duration of the call.
    UnsafeBorrow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic target kind value alternatives.
pub enum TargetKindValue {
    /// Represents the native semantic form.
    Native,
    /// Represents the java script semantic form.
    JavaScript,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic target arch value alternatives.
pub enum TargetArchValue {
    /// Represents the none semantic form.
    None,
    /// Represents the x86 64 semantic form.
    X86_64,
    /// Represents the aarch64 semantic form.
    Aarch64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic target os value alternatives.
pub enum TargetOsValue {
    /// Represents the none semantic form.
    None,
    /// Represents the linux semantic form.
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic module id representation.
pub struct ModuleId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic container id representation.
pub struct ContainerId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic decl id representation.
pub struct DeclId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic expr id representation.
pub struct ExprId(pub u32);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
/// Semantic aggregate key representation.
pub struct AggregateKey {
    /// The `module` component of this semantic value.
    pub module: ModuleKey,
    /// The `decl_id` component of this semantic value.
    pub decl_id: DeclId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic symbol representation.
pub struct Symbol(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Semantic name representation.
pub struct Name {
    /// The `symbol` component of this semantic value.
    pub symbol: Symbol,
    /// The `span` component of this semantic value.
    pub span: Span,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
/// Semantic symbol interner representation.
pub struct SymbolInterner {
    symbols: HashMap<Arc<str>, Symbol>,
    strings: Vec<Arc<str>>,
}

impl SymbolInterner {
    /// Performs the `new` operation for this semantic value.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Interns text and returns its stable symbol.
    ///
    /// # Panics
    ///
    /// Panics with a clear message if more than [`u32::MAX`] symbols are interned.
    pub fn intern(&mut self, text: &str) -> Symbol {
        if let Some(symbol) = self.symbols.get(text) {
            return *symbol;
        }

        let symbol_index = u32::try_from(self.strings.len()).unwrap_or_else(|_| {
            panic!(
                "symbol interner exhausted while interning `{text}`; maximum supported symbols is {}",
                u32::MAX
            )
        });
        let text: Arc<str> = Arc::from(text);
        let symbol = Symbol(symbol_index);
        self.strings.push(Arc::clone(&text));
        self.symbols.insert(text, symbol);
        symbol
    }

    /// Performs the `name` operation for this semantic value.
    pub fn name(&mut self, text: &str, span: Span) -> Name {
        Name {
            symbol: self.intern(text),
            span,
        }
    }

    /// Performs the `get` operation for this semantic value.
    #[must_use]
    pub fn get(&self, text: &str) -> Option<Symbol> {
        self.symbols.get(text).copied()
    }

    /// Performs the `resolve` operation for this semantic value.
    pub fn resolve(&self, symbol: Symbol) -> Option<&str> {
        self.strings.get(symbol.0 as usize).map(AsRef::as_ref)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
/// Semantic module key alternatives.
pub enum ModuleKey {
    /// Represents the source path semantic form.
    SourcePath(Arc<str>),
    /// Represents the builtin semantic form.
    Builtin(Arc<str>),
    /// Represents the synthetic semantic form.
    Synthetic(Arc<str>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
/// Semantic canonical path representation.
pub struct CanonicalPath {
    /// The `module` component of this semantic value.
    pub module: ModuleKey,
    /// The `segments` component of this semantic value.
    pub segments: CanonicalPathSegments,
    /// The `instantiation` component of this semantic value.
    pub instantiation: Option<Arc<str>>,
}

/// Semantic canonical path segments alias.
pub type CanonicalPathSegments = SmallVec<[Arc<str>; 4]>;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
/// Immutable shared declaration name. Text is materialized only at external boundaries.
pub struct InternedName(Arc<str>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
/// Declaration visibility across module and package boundaries.
pub enum Visibility {
    /// Visible only within the defining module.
    #[default]
    Private,
    /// Explicitly exported from the defining module.
    Public,
}

impl InternedName {
    /// Returns the declaration name text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for InternedName {
    fn from(value: String) -> Self {
        Self(value.into())
    }
}

impl From<&str> for InternedName {
    fn from(value: &str) -> Self {
        Self(value.into())
    }
}

impl AsRef<str> for InternedName {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::borrow::Borrow<str> for InternedName {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl std::ops::Deref for InternedName {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.as_str()
    }
}

impl PartialEq<str> for InternedName {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for InternedName {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for InternedName {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other
    }
}

impl From<InternedName> for Arc<str> {
    fn from(value: InternedName) -> Self {
        value.0
    }
}

impl From<InternedName> for String {
    fn from(value: InternedName) -> Self {
        value.0.to_string()
    }
}

impl std::fmt::Display for InternedName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic semantic module representation.
pub struct SemanticModule {
    /// The `module_id` component of this semantic value.
    pub module_id: ModuleId,
    /// The `module_key` component of this semantic value.
    pub module_key: ModuleKey,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: CanonicalPath,
    /// The `root_container` component of this semantic value.
    pub root_container: ContainerId,
    /// The `package` component of this semantic value.
    pub package: Option<String>,
    /// The `containers` component of this semantic value.
    pub containers: Vec<Container>,
    /// The `decls` component of this semantic value.
    pub decls: Vec<Decl>,
}

impl SemanticModule {
    /// Performs the `decl_heads` operation for this semantic value.
    pub fn decl_heads(&self) -> Vec<DeclHead> {
        self.decls.iter().map(DeclHead::from).collect()
    }

    /// Performs the `proc_heads` operation for this semantic value.
    #[must_use]
    pub fn proc_heads(&self) -> ProcHeadsById {
        ProcHeadsById::from_decls(self.decls.iter())
    }

    /// Performs the `protocol_heads` operation for this semantic value.
    #[must_use]
    pub fn protocol_heads(&self) -> ProtocolHeadsById {
        let mut heads = ProtocolHeadsById::default();
        for decl in &self.decls {
            if let Decl::Protocol(item) = decl {
                heads.insert(item.decl_id, item.as_ref().clone());
            }
        }
        heads
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic container representation.
pub struct Container {
    /// The `container_id` component of this semantic value.
    pub container_id: ContainerId,
    /// The `kind` component of this semantic value.
    pub kind: ContainerKind,
    /// The `name` component of this semantic value.
    pub name: Option<String>,
    /// The `decl_id` component of this semantic value.
    pub decl_id: Option<DeclId>,
    /// The `parent_container_id` component of this semantic value.
    pub parent_container_id: Option<ContainerId>,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: CanonicalPath,
    /// The `members` component of this semantic value.
    pub members: ContainerMembers,
}

/// Semantic container members alias.
pub type ContainerMembers = SmallVec<[DeclId; 8]>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Semantic container kind alternatives.
pub enum ContainerKind {
    /// Represents the module semantic form.
    Module,
    /// Represents the struct semantic form.
    Struct,
    /// Represents the tag semantic form.
    Tag,
    /// Represents the protocol semantic form.
    Protocol,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic decl alternatives.
pub enum Decl {
    /// Represents the struct semantic form.
    Struct(Arc<StructDecl>),
    /// Represents the protocol semantic form.
    Protocol(Arc<ProtocolDecl>),
    /// Represents the const semantic form.
    Const(Arc<ConstDecl>),
    /// Represents the proc semantic form.
    Proc(Arc<ProcDecl>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic decl head alternatives.
pub enum DeclHead {
    /// Represents the struct semantic form.
    Struct(Arc<StructDecl>),
    /// Represents the protocol semantic form.
    Protocol(Arc<ProtocolDecl>),
    /// Represents the const semantic form.
    Const(Arc<ConstHead>),
    /// Represents the proc semantic form.
    Proc(Arc<ProcHead>),
}

impl From<&Decl> for DeclHead {
    fn from(decl: &Decl) -> Self {
        match decl {
            Decl::Struct(item) => Self::Struct(Arc::clone(item)),
            Decl::Protocol(item) => Self::Protocol(Arc::clone(item)),
            Decl::Const(item) => Self::Const(Arc::new(ConstHead::from(item.as_ref()))),
            Decl::Proc(item) => Self::Proc(Arc::new(ProcHead::from(item.as_ref()))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic struct decl representation.
pub struct StructDecl {
    /// The `decl_id` component of this semantic value.
    pub decl_id: DeclId,
    /// The `container_id` component of this semantic value.
    pub container_id: ContainerId,
    /// The `parent_container_id` component of this semantic value.
    pub parent_container_id: ContainerId,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: CanonicalPath,
    /// Stable identity of a compile-time generated type across elaboration modules.
    pub generated_identity: Option<CanonicalPath>,
    /// The `source_name` component of this semantic value.
    pub source_name: Name,
    /// The `name` component of this semantic value.
    pub name: InternedName,
    /// Module-boundary visibility.
    pub visibility: Visibility,
    /// The `kind` component of this semantic value.
    pub kind: AggregateKind,
    /// The `note` component of this semantic value.
    pub note: Option<syntax::Note>,
    /// The `fields` component of this semantic value.
    pub fields: StructFields,
}

/// Semantic struct fields alias.
pub type StructFields = SmallVec<[FieldDecl; 4]>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Semantic aggregate kind alternatives.
pub enum AggregateKind {
    /// Represents the struct semantic form.
    Struct,
    /// Represents the tag semantic form.
    Tag,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic proc head representation.
pub struct ProcHead {
    /// The `decl_id` component of this semantic value.
    pub decl_id: DeclId,
    /// The `origin_decl_id` component of this semantic value.
    pub origin_decl_id: Option<DeclId>,
    /// The `container_id` component of this semantic value.
    pub container_id: ContainerId,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: CanonicalPath,
    /// The `source_name` component of this semantic value.
    pub source_name: Name,
    /// The `name` component of this semantic value.
    pub name: InternedName,
    /// Module-boundary visibility.
    pub visibility: Visibility,
    /// The `note` component of this semantic value.
    pub note: Option<syntax::Note>,
    /// The `comptime` component of this semantic value.
    pub comptime: bool,
    /// The `params` component of this semantic value.
    pub params: ProcParams,
    /// The `return_type` component of this semantic value.
    pub return_type: Type,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic proc decl representation.
pub struct ProcDecl {
    /// The `decl_id` component of this semantic value.
    pub decl_id: DeclId,
    /// The `origin_decl_id` component of this semantic value.
    pub origin_decl_id: Option<DeclId>,
    /// The `container_id` component of this semantic value.
    pub container_id: ContainerId,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: CanonicalPath,
    /// The `source_name` component of this semantic value.
    pub source_name: Name,
    /// The `name` component of this semantic value.
    pub name: InternedName,
    /// Module-boundary visibility.
    pub visibility: Visibility,
    /// The `note` component of this semantic value.
    pub note: Option<syntax::Note>,
    /// The `comptime` component of this semantic value.
    pub comptime: bool,
    /// The `params` component of this semantic value.
    pub params: ProcParams,
    /// The `return_type` component of this semantic value.
    pub return_type: Type,
    /// The `body` component of this semantic value.
    pub body: Block,
}

impl ProcDecl {
    /// Performs the `from_head_with_body` operation for this semantic value.
    #[must_use]
    pub fn from_head_with_body(head: &ProcHead, body: Block) -> Self {
        Self {
            decl_id: head.decl_id,
            origin_decl_id: head.origin_decl_id,
            container_id: head.container_id,
            canonical_path: head.canonical_path.clone(),
            source_name: head.source_name,
            name: head.name.clone(),
            visibility: head.visibility,
            note: head.note.clone(),
            comptime: head.comptime,
            params: head.params.clone(),
            return_type: head.return_type.clone(),
            body,
        }
    }
}

impl From<&ProcDecl> for ProcHead {
    fn from(proc: &ProcDecl) -> Self {
        Self {
            decl_id: proc.decl_id,
            origin_decl_id: proc.origin_decl_id,
            container_id: proc.container_id,
            canonical_path: proc.canonical_path.clone(),
            source_name: proc.source_name,
            name: proc.name.clone(),
            visibility: proc.visibility,
            note: proc.note.clone(),
            comptime: proc.comptime,
            params: proc.params.clone(),
            return_type: proc.return_type.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic const head representation.
pub struct ConstHead {
    /// The `decl_id` component of this semantic value.
    pub decl_id: DeclId,
    /// The `container_id` component of this semantic value.
    pub container_id: ContainerId,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: CanonicalPath,
    /// The `source_name` component of this semantic value.
    pub source_name: Name,
    /// The `name` component of this semantic value.
    pub name: InternedName,
    /// Module-boundary visibility.
    pub visibility: Visibility,
    /// The `note` component of this semantic value.
    pub note: Option<syntax::Note>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic protocol decl representation.
pub struct ProtocolDecl {
    /// The `decl_id` component of this semantic value.
    pub decl_id: DeclId,
    /// The `container_id` component of this semantic value.
    pub container_id: ContainerId,
    /// The `parent_container_id` component of this semantic value.
    pub parent_container_id: ContainerId,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: CanonicalPath,
    /// The `source_name` component of this semantic value.
    pub source_name: Name,
    /// The `name` component of this semantic value.
    pub name: InternedName,
    /// Module-boundary visibility.
    pub visibility: Visibility,
    /// The `note` component of this semantic value.
    pub note: Option<syntax::Note>,
    /// The `methods` component of this semantic value.
    pub methods: Vec<ProcHead>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic const decl representation.
pub struct ConstDecl {
    /// The `decl_id` component of this semantic value.
    pub decl_id: DeclId,
    /// The `container_id` component of this semantic value.
    pub container_id: ContainerId,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: CanonicalPath,
    /// The `source_name` component of this semantic value.
    pub source_name: Name,
    /// The `name` component of this semantic value.
    pub name: InternedName,
    /// Module-boundary visibility.
    pub visibility: Visibility,
    /// The `note` component of this semantic value.
    pub note: Option<syntax::Note>,
    /// The `ty` component of this semantic value.
    pub ty: Type,
    /// The `value` component of this semantic value.
    pub value: Expr,
}

impl From<&ConstDecl> for ConstHead {
    fn from(item: &ConstDecl) -> Self {
        Self {
            decl_id: item.decl_id,
            container_id: item.container_id,
            canonical_path: item.canonical_path.clone(),
            source_name: item.source_name,
            name: item.name.clone(),
            visibility: item.visibility,
            note: item.note.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic proc param representation.
pub struct ProcParam {
    /// The `name` component of this semantic value.
    pub name: Name,
    /// The `binding` component of this semantic value.
    pub binding: Binding,
    /// The `mode` component of this semantic value.
    pub mode: ParamMode,
    /// The `constraints` component of this semantic value.
    pub constraints: ProtocolConstraints,
}

/// Semantic proc params alias.
pub type ProcParams = SmallVec<[ProcParam; 4]>;
/// Semantic protocol constraints alias.
pub type ProtocolConstraints = SmallVec<[ProtocolConstraint; 1]>;

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic protocol constraint representation.
pub struct ProtocolConstraint {
    /// The `name` component of this semantic value.
    pub name: Name,
    /// The `protocol_name` component of this semantic value.
    pub protocol_name: String,
    /// The `protocol_decl_id` component of this semantic value.
    pub protocol_decl_id: Option<DeclId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Semantic param mode alternatives.
pub enum ParamMode {
    /// Represents the comptime semantic form.
    Comptime,
    /// Represents the runtime semantic form.
    Runtime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic proc body result representation.
pub struct ProcBodyResult {
    /// The `proc` component of this semantic value.
    pub proc: ProcDecl,
    /// The `expr_facts` component of this semantic value.
    pub expr_facts: Vec<ExprFact>,
    /// The `specialization_uses` component of this semantic value.
    pub specialization_uses: Vec<SpecializationUse>,
    /// The `diagnostics` component of this semantic value.
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic specialization use representation.
pub struct SpecializationUse {
    /// The `source` component of this semantic value.
    pub source: CanonicalPath,
    /// The `source_module_id` component of this semantic value.
    pub source_module_id: ModuleId,
    /// The `source_decl_id` component of this semantic value.
    pub source_decl_id: DeclId,
    /// The `instantiated` component of this semantic value.
    pub instantiated: CanonicalPath,
    /// The `type_args` component of this semantic value.
    pub type_args: Vec<(String, Type)>,
    /// The `call_span` component of this semantic value.
    pub call_span: Span,
}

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
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic type reference representation.
pub struct TypeReference {
    /// The `span` component of this semantic value.
    pub span: Span,
    /// The `name` component of this semantic value.
    pub name: String,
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
    /// Represents the defer semantic form.
    Defer(Block),
    /// Represents the break semantic form.
    Break {
        /// The `span` component of this semantic form.
        span: Span,
    },
    /// Represents the continue semantic form.
    Continue {
        /// The `span` component of this semantic form.
        span: Span,
    },
    /// Represents the give semantic form.
    Give {
        /// The `span` component of this semantic form.
        span: Span,
        /// The `value` component of this semantic form.
        value: Expr,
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
    /// Represents the address of semantic form.
    AddressOf(Box<Expr>),
    /// Represents the not semantic form.
    Not(Box<Expr>),
    /// Represents the deref semantic form.
    Deref(Box<Expr>),
    /// Represents the field semantic form.
    Field(Box<Expr>, String),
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
    /// Represents the compare semantic form.
    Compare(Box<Expr>, CompareOp, Box<Expr>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic type alternatives.
pub enum Type {
    /// Represents the type semantic form.
    Type,
    /// Represents the allocator semantic form.
    Allocator,
    /// Represents the gc semantic form.
    Gc,
    /// Represents the abi semantic form.
    Abi,
    /// Represents the target semantic form.
    Target,
    /// Represents the target kind semantic form.
    TargetKind,
    /// Represents the target arch semantic form.
    TargetArch,
    /// Represents the target os semantic form.
    TargetOs,
    /// Represents the link semantic form.
    Link,
    /// Represents the link set semantic form.
    LinkSet,
    /// Atomic memory ordering values.
    MemoryOrder,
    /// Represents the bool semantic form.
    Bool,
    /// Represents the i8 semantic form.
    I8,
    /// Represents the i16 semantic form.
    I16,
    /// Represents the i32 semantic form.
    I32,
    /// Represents the i64 semantic form.
    I64,
    /// Represents the u8 semantic form.
    U8,
    /// Represents the u16 semantic form.
    U16,
    /// Represents the u32 semantic form.
    U32,
    /// Represents the u64 semantic form.
    U64,
    /// Represents the f32 semantic form.
    F32,
    /// Represents the f64 semantic form.
    F64,
    /// Represents the string semantic form.
    String,
    /// Represents the slice semantic form.
    Slice {
        /// The `element` component of this semantic form.
        element: Arc<Type>,
        /// The `zero_terminated` component of this semantic form.
        zero_terminated: bool,
        /// The `mutable` component of this semantic form.
        mutable: bool,
        /// The `gc_managed` component of this semantic form.
        gc_managed: bool,
        /// The `allocator` component of this semantic form.
        allocator: Option<AllocatorKind>,
    },
    /// Represents the unknown array semantic form.
    UnknownArray {
        /// The `element` component of this semantic form.
        element: Arc<Type>,
        /// The `zero_terminated` component of this semantic form.
        zero_terminated: bool,
        /// The `mutable` component of this semantic form.
        mutable: bool,
        /// The `gc_managed` component of this semantic form.
        gc_managed: bool,
        /// The `allocator` component of this semantic form.
        allocator: Option<AllocatorKind>,
    },
    /// Represents the fixed array semantic form.
    FixedArray {
        /// The `element` component of this semantic form.
        element: Arc<Type>,
        /// The `len` component of this semantic form.
        len: u64,
    },
    /// Represents the option semantic form.
    Option(Arc<Type>),
    /// Represents the error union semantic form.
    ErrorUnion {
        /// The `error` component of this semantic form.
        error: Arc<Type>,
        /// The `payload` component of this semantic form.
        payload: Arc<Type>,
    },
    /// A shared value accessed only through explicit atomic operations.
    Atomic(Arc<Type>),
    /// Represents the pointer semantic form.
    Pointer {
        /// The `pointee` component of this semantic form.
        pointee: Arc<Type>,
        /// The `mutable` component of this semantic form.
        mutable: bool,
        /// The `gc_managed` component of this semantic form.
        gc_managed: bool,
        /// The `allocator` component of this semantic form.
        allocator: Option<AllocatorKind>,
    },
    /// Represents the proc semantic form.
    Proc {
        /// The `params` component of this semantic form.
        params: ProcTypeParams,
        /// The `return_type` component of this semantic form.
        return_type: Arc<Type>,
    },
    /// Represents the aggregate semantic form.
    Aggregate(AggregateType),
    /// Represents the module semantic form.
    Module(CanonicalPath),
    /// Represents the const int semantic form.
    ConstInt,
    /// Represents the const float semantic form.
    ConstFloat,
    /// Represents the unit semantic form.
    Unit,
    /// Represents the unknown semantic form.
    Unknown,
}

#[derive(Clone, Debug)]
/// Semantic aggregate type representation.
pub struct AggregateType {
    /// The `decl_id` component of this semantic value.
    pub decl_id: DeclId,
    /// The `module_key` component of this semantic value.
    pub module_key: Option<ModuleKey>,
    /// Stable identity of a compile-time generated type across elaboration modules.
    pub generated_identity: Option<CanonicalPath>,
    /// The `name` component of this semantic value.
    pub name: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic proc type param representation.
pub struct ProcTypeParam {
    /// The `name` component of this semantic value.
    pub name: String,
    /// The `ty` component of this semantic value.
    pub ty: Type,
}

/// Semantic proc type params alias.
pub type ProcTypeParams = Arc<[ProcTypeParam]>;

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic value alternatives.
pub enum Value {
    /// Represents the int semantic form.
    Int(i64),
    /// Represents the float semantic form.
    Float(u64),
    /// Represents the bool semantic form.
    Bool(bool),
    /// Represents the string semantic form.
    String(String),
    /// Represents the struct semantic form.
    Struct(Vec<(String, Value)>),
    /// Represents the array semantic form.
    Array(Vec<Value>),
    /// Represents the allocator semantic form.
    Allocator(AllocatorKind),
    /// Represents the null semantic form.
    Null(Type),
    /// Represents the abi semantic form.
    Abi(AbiKind),
    /// Represents an extern GC policy marker.
    ExternGcMode(ExternGcMode),
    /// Represents the target kind semantic form.
    TargetKind(TargetKindValue),
    /// Represents the target arch semantic form.
    TargetArch(TargetArchValue),
    /// Represents the target os semantic form.
    TargetOs(TargetOsValue),
    /// Represents an atomic memory ordering.
    MemoryOrder(MemoryOrder),
    /// Represents the option none semantic form.
    OptionNone,
    /// Represents the option some semantic form.
    OptionSome(Box<Value>),
    /// Represents the builtin semantic form.
    Builtin(syntax::BuiltinKind),
    /// Represents the extern proc semantic form.
    ExternProc {
        /// The `abi` component of this semantic form.
        abi: AbiKind,
        /// GC interaction policy for this extern.
        gc_mode: ExternGcMode,
        /// The `symbol` component of this semantic form.
        symbol: String,
        /// The `ty` component of this semantic form.
        ty: Type,
    },
    /// Represents the proc ref semantic form.
    ProcRef {
        /// The `canonical_path` component of this semantic form.
        canonical_path: CanonicalPath,
        /// The `module_id` component of this semantic form.
        module_id: ModuleId,
        /// The `decl_id` component of this semantic form.
        decl_id: DeclId,
        /// The `ty` component of this semantic form.
        ty: Type,
    },
    /// Represents the type semantic form.
    Type(Type),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Ordering constraints for explicit atomic operations.
pub enum MemoryOrder {
    /// No inter-thread ordering beyond atomic modification order.
    Relaxed,
    /// Subsequent operations observe writes released by another thread.
    Acquire,
    /// Prior operations become visible to an acquiring thread.
    Release,
    /// Both acquire and release semantics.
    AcqRel,
    /// Participates in the single sequentially consistent order.
    SeqCst,
}

impl MemoryOrder {
    /// Stable source spelling for this ordering.
    #[must_use]
    pub fn display(self) -> &'static str {
        match self {
            Self::Relaxed => ".relaxed",
            Self::Acquire => ".acquire",
            Self::Release => ".release",
            Self::AcqRel => ".acq_rel",
            Self::SeqCst => ".seq_cst",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Semantic link directive kind alternatives.
pub enum LinkDirectiveKind {
    /// Represents the system library semantic form.
    SystemLibrary,
    /// Represents the js module semantic form.
    JsModule,
    /// Represents an exact native object file.
    ObjectFile,
    /// Represents an exact native static or shared library file.
    LibraryFile,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic link directive representation.
pub struct LinkDirective {
    /// The `span` component of this semantic value.
    pub span: Span,
    /// The `kind` component of this semantic value.
    pub kind: LinkDirectiveKind,
    /// The `name` component of this semantic value.
    pub name: String,
    /// Module whose directory relative paths are resolved against.
    pub module_key: ModuleKey,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic analysis result representation.
pub struct AnalysisResult {
    /// The `module` component of this semantic value.
    pub module: SemanticModule,
    /// The `diagnostics` component of this semantic value.
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic declared module representation.
pub struct DeclaredModule {
    /// The `module_id` component of this semantic value.
    pub module_id: ModuleId,
    /// The `module_key` component of this semantic value.
    pub module_key: ModuleKey,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: CanonicalPath,
    /// The `root_container` component of this semantic value.
    pub root_container: ContainerId,
    /// The `package` component of this semantic value.
    pub package: Option<String>,
    /// The `containers` component of this semantic value.
    pub containers: Vec<Container>,
    /// The `source_heads` component of this semantic value.
    pub source_heads: Vec<DeclHead>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
/// Semantic instantiation key representation.
pub struct InstantiationKey(pub String);

impl InstantiationKey {
    /// Performs the `new` operation for this semantic value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Performs the `from_arg_displays` operation for this semantic value.
    #[must_use]
    pub fn from_arg_displays(arg_displays: &[String]) -> Self {
        Self(arg_displays.join(","))
    }

    /// Performs the `as_str` operation for this semantic value.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic provenance representation.
pub struct Provenance {
    /// The `origin_module_key` component of this semantic value.
    pub origin_module_key: ModuleKey,
    /// The `origin_module_id` component of this semantic value.
    pub origin_module_id: ModuleId,
    /// The `origin_span` component of this semantic value.
    pub origin_span: Span,
    /// The `origin_decl_id` component of this semantic value.
    pub origin_decl_id: Option<DeclId>,
    /// The `origin_container_id` component of this semantic value.
    pub origin_container_id: Option<ContainerId>,
    /// The `instantiation_key` component of this semantic value.
    pub instantiation_key: Option<InstantiationKey>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic generated decl representation.
pub struct GeneratedDecl {
    /// The `decl_id` component of this semantic value.
    pub decl_id: DeclId,
    /// The `head` component of this semantic value.
    pub head: DeclHead,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: CanonicalPath,
    /// The `syntax` component of this semantic value.
    pub syntax: Option<GeneratedDeclSyntax>,
    /// The `provenance` component of this semantic value.
    pub provenance: Provenance,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic generated container representation.
pub struct GeneratedContainer {
    /// The `container_id` component of this semantic value.
    pub container_id: ContainerId,
    /// The `container` component of this semantic value.
    pub container: Container,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: CanonicalPath,
    /// The `provenance` component of this semantic value.
    pub provenance: Provenance,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic registration request alternatives.
pub enum RegistrationRequest {
    /// Represents the struct semantic form.
    Struct {
        /// The `head` component of this semantic form.
        head: StructDecl,
        /// The `container` component of this semantic form.
        container: Container,
        /// The `provenance` component of this semantic form.
        provenance: Provenance,
    },
    /// Represents the const semantic form.
    Const {
        /// The `head` component of this semantic form.
        head: ConstHead,
        /// The `syntax` component of this semantic form.
        syntax: Option<syntax::ConstSyntax>,
        /// The `provenance` component of this semantic form.
        provenance: Provenance,
    },
    /// Represents the proc semantic form.
    Proc {
        /// The `head` component of this semantic form.
        head: ProcHead,
        /// The `syntax` component of this semantic form.
        syntax: Option<syntax::ProcSyntax>,
        /// The `provenance` component of this semantic form.
        provenance: Provenance,
    },
    /// Represents the specialization semantic form.
    Specialization {
        /// The `source` component of this semantic form.
        source: CanonicalPath,
        /// The `head` component of this semantic form.
        head: ProcHead,
        /// The `syntax` component of this semantic form.
        syntax: syntax::ProcSyntax,
        /// The `type_args` component of this semantic form.
        type_args: Vec<(String, Type)>,
        /// The `provenance` component of this semantic form.
        provenance: Provenance,
    },
    /// Represents the container member semantic form.
    ContainerMember {
        /// The `container_id` component of this semantic form.
        container_id: ContainerId,
        /// The `member_decl_id` component of this semantic form.
        member_decl_id: DeclId,
        /// The `provenance` component of this semantic form.
        provenance: Provenance,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic elaborated module representation.
pub struct ElaboratedModule {
    /// The `module_id` component of this semantic value.
    pub module_id: ModuleId,
    /// The `module_key` component of this semantic value.
    pub module_key: ModuleKey,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: CanonicalPath,
    /// The `root_container` component of this semantic value.
    pub root_container: ContainerId,
    /// The `package` component of this semantic value.
    pub package: Option<String>,
    /// The `containers` component of this semantic value.
    pub containers: Vec<Container>,
    /// The `source_heads` component of this semantic value.
    pub source_heads: Vec<DeclHead>,
    /// The `generated_decls` component of this semantic value.
    pub generated_decls: Vec<GeneratedDecl>,
    /// The `generated_containers` component of this semantic value.
    pub generated_containers: Vec<GeneratedContainer>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic generated decl syntax alternatives.
pub enum GeneratedDeclSyntax {
    /// Represents the const semantic form.
    Const(syntax::ConstSyntax),
    /// Represents the proc semantic form.
    Proc(syntax::ProcSyntax),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic elaboration result representation.
pub struct ElaborationResult {
    /// The `module` component of this semantic value.
    pub module: ElaboratedModule,
    /// The `diagnostics` component of this semantic value.
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic request collection result representation.
pub struct RequestCollectionResult {
    /// The `requests` component of this semantic value.
    pub requests: Vec<RegistrationRequest>,
    /// The `diagnostics` component of this semantic value.
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic link collection result representation.
pub struct LinkCollectionResult {
    /// The `directives` component of this semantic value.
    pub directives: Vec<LinkDirective>,
    /// The `diagnostics` component of this semantic value.
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic typed module representation.
pub struct TypedModule {
    /// The `module` component of this semantic value.
    pub module: SemanticModule,
    /// The `diagnostics` component of this semantic value.
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
/// Semantic struct table representation.
pub struct StructTable {
    by_name: HashMap<String, AggregateKey>,
    infos: HashMap<AggregateKey, StructInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
/// Semantic decl table representation.
pub struct DeclTable {
    by_name: HashMap<InternedName, DeclId>,
    by_id: DeclInfoById,
    by_owner_container: ContainerMembersById,
    container_parents: ContainerParentsById,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
struct DeclInfoById {
    entries: Vec<Option<DeclInfo>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) struct ContainerMembersById {
    entries: Vec<HashMap<InternedName, DeclId>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) struct ContainerParentsById {
    entries: Vec<Option<ContainerId>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic struct info representation.
pub struct StructInfo {
    /// The `name` component of this semantic value.
    pub name: String,
    /// The `decl_id` component of this semantic value.
    pub decl_id: DeclId,
    /// The `container_id` component of this semantic value.
    pub container_id: ContainerId,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: CanonicalPath,
    /// Stable identity of a compile-time generated type across elaboration modules.
    pub generated_identity: Option<CanonicalPath>,
    /// The `definition_span` component of this semantic value.
    pub definition_span: Span,
    /// The `kind` component of this semantic value.
    pub kind: AggregateKind,
    /// The `fields` component of this semantic value.
    pub fields: HashMap<String, FieldDecl>,
    /// The `layout` component of this semantic value.
    pub layout: StructLayout,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic struct layout representation.
pub struct StructLayout {
    /// The `size` component of this semantic value.
    pub size: u64,
    /// The `align` component of this semantic value.
    pub align: u64,
    /// The `fields` component of this semantic value.
    pub fields: Vec<FieldLayout>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic field layout representation.
pub struct FieldLayout {
    /// The `name` component of this semantic value.
    pub name: String,
    /// The `offset` component of this semantic value.
    pub offset: u64,
    /// The `size` component of this semantic value.
    pub size: u64,
    /// The `align` component of this semantic value.
    pub align: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Semantic target layout representation.
pub struct TargetLayout {
    /// The `pointer_size` component of this semantic value.
    pub pointer_size: u64,
    /// The `pointer_align` component of this semantic value.
    pub pointer_align: u64,
    /// The `isize_size` component of this semantic value.
    pub isize_size: u64,
    /// The `isize_align` component of this semantic value.
    pub isize_align: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Semantic type layout representation.
pub struct TypeLayout {
    /// The `size` component of this semantic value.
    pub size: u64,
    /// The `align` component of this semantic value.
    pub align: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic module info representation.
pub struct ModuleInfo {
    /// The `module_id` component of this semantic value.
    pub module_id: ModuleId,
    /// The `module_key` component of this semantic value.
    pub module_key: ModuleKey,
    /// The `decls` component of this semantic value.
    pub decls: DeclTable,
    /// The `structs` component of this semantic value.
    pub structs: StructTable,
    /// The `proc_heads` component of this semantic value.
    pub proc_heads: ProcHeadsById,
    /// The `protocol_heads` component of this semantic value.
    pub protocol_heads: ProtocolHeadsById,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
/// Semantic module registry representation.
pub struct ModuleRegistry {
    entries: Vec<Option<ModuleInfo>>,
    ids_by_key: HashMap<ModuleKey, ModuleId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
/// Semantic protocol heads by id representation.
pub struct ProtocolHeadsById {
    entries: Vec<Option<ProtocolDecl>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
/// Semantic proc heads by id representation.
pub struct ProcHeadsById {
    entries: Vec<Option<ProcHead>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic decl info representation.
pub struct DeclInfo {
    /// The `decl_id` component of this semantic value.
    pub decl_id: DeclId,
    /// The `module_id` component of this semantic value.
    pub module_id: ModuleId,
    /// The `name` component of this semantic value.
    pub name: InternedName,
    /// Module-boundary visibility.
    pub visibility: Visibility,
    /// The `owner_container_id` component of this semantic value.
    pub owner_container_id: ContainerId,
    /// The `container_id` component of this semantic value.
    pub container_id: ContainerId,
    /// The `definition_span` component of this semantic value.
    pub definition_span: Span,
    /// The `canonical_path` component of this semantic value.
    pub canonical_path: CanonicalPath,
    /// The `ty` component of this semantic value.
    pub ty: Type,
    /// The `const_value` component of this semantic value.
    pub const_value: Option<Value>,
}

impl DeclHead {
    /// Performs the `decl_id` operation for this semantic value.
    #[must_use]
    pub fn decl_id(&self) -> DeclId {
        match self {
            DeclHead::Struct(item) => item.decl_id,
            DeclHead::Protocol(item) => item.decl_id,
            DeclHead::Const(item) => item.decl_id,
            DeclHead::Proc(item) => item.decl_id,
        }
    }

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
    /// Performs the `display` operation for this semantic value.
    #[must_use]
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
            Type::MemoryOrder => "MemoryOrder".to_string(),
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
            Type::Atomic(inner) => format!("@atomic({})", inner.display()),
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
            } => display_proc_type(params, return_type),
            Type::Aggregate(aggregate) => aggregate.name.to_string(),
            Type::Module(_) => "module".to_string(),
            Type::ConstInt => "untyped int".to_string(),
            Type::ConstFloat => "untyped float".to_string(),
            Type::Unit => "void".to_string(),
            Type::Unknown => "_".to_string(),
        }
    }
}

fn display_proc_type(params: &[ProcTypeParam], return_type: &Type) -> String {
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

/// Performs the `substitute_type_args` semantic operation.
#[must_use]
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
        Type::Atomic(inner) => Type::Atomic(Arc::new(substitute_type_args(inner, type_args))),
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
                generated_identity: aggregate.generated_identity.clone(),
                name: name.into(),
            })
        }
        _ => ty.clone(),
    }
}

/// Performs the `specialization_key_for_type` semantic operation.
#[must_use]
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
        Type::Atomic(inner) => format!("@atomic({})", specialization_key_for_type(inner)),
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
    /// Performs the `display` operation for this semantic value.
    #[must_use]
    pub fn display(&self) -> &str {
        match self {
            ModuleKey::SourcePath(path) => path,
            ModuleKey::Builtin(name) | ModuleKey::Synthetic(name) => name,
        }
    }
}

impl AggregateType {
    /// Sentinel declaration identity used until aggregate resolution assigns a real declaration.
    pub const UNRESOLVED_DECL_ID: DeclId = DeclId(u32::MAX);

    /// Performs the `unresolved` operation for this semantic value.
    pub fn unresolved(name: impl Into<Arc<str>>) -> Self {
        Self {
            decl_id: Self::UNRESOLVED_DECL_ID,
            module_key: None,
            generated_identity: None,
            name: name.into(),
        }
    }

    /// Performs the `is_resolved` operation for this semantic value.
    #[must_use]
    pub fn is_resolved(&self) -> bool {
        self.decl_id != Self::UNRESOLVED_DECL_ID && self.module_key.is_some()
    }

    /// Returns the stable key when this aggregate has complete semantic identity.
    #[must_use]
    pub fn resolved_key(&self) -> Option<AggregateKey> {
        if self.decl_id == Self::UNRESOLVED_DECL_ID {
            return None;
        }
        Some(AggregateKey {
            module: self.module_key.clone()?,
            decl_id: self.decl_id,
        })
    }
}

impl Type {
    /// Returns whether this type can be stored directly in `@atomic(T)`.
    #[must_use]
    pub fn supports_atomic_storage(&self) -> bool {
        matches!(
            self,
            Type::Bool
                | Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
                | Type::Pointer {
                    gc_managed: false,
                    ..
                }
        )
    }

    /// Returns whether this type contains an invalid atomic storage declaration.
    #[must_use]
    pub fn contains_invalid_atomic_storage(&self) -> bool {
        match self {
            Type::Atomic(inner) => !inner.supports_atomic_storage(),
            Type::Slice { element, .. }
            | Type::UnknownArray { element, .. }
            | Type::FixedArray { element, .. }
            | Type::Option(element) => element.contains_invalid_atomic_storage(),
            Type::ErrorUnion { error, payload } => {
                error.contains_invalid_atomic_storage() || payload.contains_invalid_atomic_storage()
            }
            Type::Pointer { pointee, .. } => pointee.contains_invalid_atomic_storage(),
            Type::Proc {
                params,
                return_type,
            } => {
                params
                    .iter()
                    .any(|param| param.ty.contains_invalid_atomic_storage())
                    || return_type.contains_invalid_atomic_storage()
            }
            _ => false,
        }
    }

    /// Performs the `uses_gc_managed_refs` operation for this semantic value.
    #[must_use]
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
            Type::Option(inner) | Type::Atomic(inner) => inner.uses_gc_managed_refs(),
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

    /// Performs the `allocator_kind` operation for this semantic value.
    #[must_use]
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
    /// Performs the `display` operation for this semantic value.
    #[must_use]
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
    /// Performs the `display` operation for this semantic value.
    #[must_use]
    pub fn display(self) -> &'static str {
        match self {
            Self::C => ".c",
        }
    }
}

impl TargetKindValue {
    /// Performs the `display` operation for this semantic value.
    #[must_use]
    pub fn display(self) -> &'static str {
        match self {
            Self::Native => ".native",
            Self::JavaScript => ".javascript",
        }
    }
}

impl TargetArchValue {
    /// Performs the `display` operation for this semantic value.
    #[must_use]
    pub fn display(self) -> &'static str {
        match self {
            Self::None => ".none",
            Self::X86_64 => ".x86_64",
            Self::Aarch64 => ".aarch64",
        }
    }
}

impl TargetOsValue {
    /// Performs the `display` operation for this semantic value.
    #[must_use]
    pub fn display(self) -> &'static str {
        match self {
            Self::None => ".none",
            Self::Linux => ".linux",
        }
    }
}

impl PartialEq for AggregateType {
    fn eq(&self, other: &Self) -> bool {
        if let (Some(lhs), Some(rhs)) = (&self.generated_identity, &other.generated_identity) {
            return lhs == rhs;
        }
        if self.is_resolved() && other.is_resolved() {
            return self.module_key == other.module_key && self.decl_id == other.decl_id;
        }
        self.name == other.name && (!self.is_resolved() || !other.is_resolved())
    }
}

impl Eq for AggregateType {}

impl StructTable {
    /// Performs the `insert` operation for this semantic value.
    pub fn insert(&mut self, info: StructInfo) {
        let key = AggregateKey {
            module: info.canonical_path.module.clone(),
            decl_id: info.decl_id,
        };
        self.by_name.insert(info.name.clone(), key.clone());
        self.infos.insert(key, info);
    }

    /// Extends this table with declarations and container ancestry from another table.
    ///
    /// # Panics
    ///
    /// Panics with a clear message if the container identifier space exceeds [`u32::MAX`].
    pub fn extend_from(&mut self, other: &StructTable) {
        for info in other.iter() {
            self.insert(info.clone());
        }
    }

    /// Performs the `extend_from_module_registry` operation for this semantic value.
    pub fn extend_from_module_registry(&mut self, module_registry: &ModuleRegistry) {
        for module in module_registry.values() {
            self.extend_from(&module.structs);
        }
    }

    /// Performs the `get` operation for this semantic value.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&StructInfo> {
        let key = self.by_name.get(name)?;
        self.infos.get(key)
    }

    /// Performs the `get_by_id` operation for this semantic value.
    #[must_use]
    pub fn get_by_id(&self, module_key: &ModuleKey, decl_id: DeclId) -> Option<&StructInfo> {
        self.infos.get(&AggregateKey {
            module: module_key.clone(),
            decl_id,
        })
    }

    /// Performs the `get_aggregate` operation for this semantic value.
    #[must_use]
    pub fn get_aggregate(&self, aggregate: &AggregateType) -> Option<&StructInfo> {
        aggregate
            .module_key
            .as_ref()
            .and_then(|module_key| self.get_by_id(module_key, aggregate.decl_id))
    }

    /// Performs the `aggregate_type` operation for this semantic value.
    #[must_use]
    pub fn aggregate_type(&self, name: &str) -> Option<AggregateType> {
        let info = self.get(name)?;
        Some(AggregateType {
            decl_id: info.decl_id,
            module_key: Some(info.canonical_path.module.clone()),
            generated_identity: info.generated_identity.clone(),
            name: info.name.clone().into(),
        })
    }

    /// Performs the `iter` operation for this semantic value.
    pub fn iter(&self) -> impl Iterator<Item = &StructInfo> {
        self.infos.values()
    }
}

impl ModuleRegistry {
    /// Performs the `new` operation for this semantic value.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the next available module identifier.
    ///
    /// # Panics
    ///
    /// Panics with a clear message if the module identifier space is exhausted.
    #[must_use]
    pub fn next_module_id(&self) -> ModuleId {
        let len = self.entries.len();
        let next = u32::try_from(len)
            .unwrap_or_else(|_| panic!("module registry exhausted after {len} modules"));
        ModuleId(next)
    }

    /// Inserts a module while enforcing unique module keys and identifiers.
    ///
    /// # Panics
    ///
    /// Panics when a module key or identifier is already registered.
    pub fn insert(&mut self, info: ModuleInfo) {
        let index = info.module_id.0 as usize;
        if self.entries.len() <= index {
            self.entries.resize_with(index + 1, || None);
        }
        let module_key = info.module_key.clone();
        let module_id = info.module_id;
        if self
            .ids_by_key
            .insert(module_key.clone(), module_id)
            .is_some()
        {
            panic!("module registry invariant violation: duplicate module key {module_key:?}");
        }
        assert!(
            self.entries[index].replace(info).is_none(),
            "module registry invariant violation: duplicate module id {module_id:?}"
        );
    }

    /// Performs the `get` operation for this semantic value.
    #[must_use]
    pub fn get(&self, path: &CanonicalPath) -> Option<&ModuleInfo> {
        if !path.segments.is_empty() || path.instantiation.is_some() {
            return None;
        }
        self.get_by_module_key(&path.module)
    }

    /// Performs the `get_by_module_id` operation for this semantic value.
    #[must_use]
    pub fn get_by_module_id(&self, module_id: ModuleId) -> Option<&ModuleInfo> {
        self.entries.get(module_id.0 as usize)?.as_ref()
    }

    /// Performs the `get_by_module_key` operation for this semantic value.
    #[must_use]
    pub fn get_by_module_key(&self, module_key: &ModuleKey) -> Option<&ModuleInfo> {
        let module_id = *self.ids_by_key.get(module_key)?;
        self.get_by_module_id(module_id)
    }

    /// Performs the `values` operation for this semantic value.
    pub fn values(&self) -> impl Iterator<Item = &ModuleInfo> {
        self.entries.iter().filter_map(Option::as_ref)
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

impl ContainerParentsById {
    pub(crate) fn insert(
        &mut self,
        container_id: ContainerId,
        parent_container_id: Option<ContainerId>,
    ) {
        let index = container_id.0 as usize;
        if self.entries.len() <= index {
            self.entries.resize(index + 1, None);
        }
        self.entries[index] = parent_container_id;
    }

    pub(crate) fn parent(&self, container_id: ContainerId) -> Option<ContainerId> {
        self.entries.get(container_id.0 as usize).copied().flatten()
    }
}

impl ContainerMembersById {
    pub(crate) fn insert(
        &mut self,
        container_id: ContainerId,
        name: InternedName,
        decl_id: DeclId,
    ) {
        let index = container_id.0 as usize;
        if self.entries.len() <= index {
            self.entries.resize_with(index + 1, HashMap::new);
        }
        self.entries[index].insert(name, decl_id);
    }

    pub(crate) fn get(&self, container_id: ContainerId, name: &str) -> Option<DeclId> {
        self.entries
            .get(container_id.0 as usize)
            .and_then(|members| members.get(name))
            .copied()
    }
}

impl ProtocolHeadsById {
    /// Inserts a protocol head for its declaration identifier.
    ///
    /// # Panics
    ///
    /// Panics when the declaration identifier is already occupied.
    pub fn insert(&mut self, decl_id: DeclId, head: ProtocolDecl) {
        let index = decl_id.0 as usize;
        if self.entries.len() <= index {
            self.entries.resize_with(index + 1, || None);
        }
        assert!(
            self.entries[index].replace(head).is_none(),
            "sema invariant violation: duplicate protocol head for declaration id {decl_id:?}"
        );
    }

    /// Performs the `get` operation for this semantic value.
    #[must_use]
    pub fn get(&self, decl_id: DeclId) -> Option<&ProtocolDecl> {
        self.entries.get(decl_id.0 as usize)?.as_ref()
    }
}

impl ProcHeadsById {
    /// Performs the `from_decls` operation for this semantic value.
    pub fn from_decls<'a>(decls: impl IntoIterator<Item = &'a Decl>) -> Self {
        let mut heads = Self::default();
        for decl in decls {
            if let Decl::Proc(item) = decl {
                heads.insert(ProcHead::from(item.as_ref()));
            }
        }
        heads
    }

    /// Inserts a procedure head for its declaration identifier.
    ///
    /// # Panics
    ///
    /// Panics when the declaration identifier is already occupied.
    pub fn insert(&mut self, head: ProcHead) {
        let index = head.decl_id.0 as usize;
        if self.entries.len() <= index {
            self.entries.resize_with(index + 1, || None);
        }
        let decl_id = head.decl_id;
        assert!(
            self.entries[index].replace(head).is_none(),
            "sema invariant violation: duplicate proc head for declaration id {decl_id:?}"
        );
    }

    /// Performs the `get` operation for this semantic value.
    #[must_use]
    pub fn get(&self, decl_id: DeclId) -> Option<&ProcHead> {
        self.entries.get(decl_id.0 as usize)?.as_ref()
    }
}

impl DeclTable {
    /// Performs the `insert` operation for this semantic value.
    pub fn insert(&mut self, info: DeclInfo) {
        self.by_name.insert(info.name.clone(), info.decl_id);
        self.by_owner_container
            .insert(info.owner_container_id, info.name.clone(), info.decl_id);
        self.by_id.insert(info.decl_id, info);
    }

    /// Extends this table with declarations and container ancestry from another table.
    ///
    /// # Panics
    ///
    /// Panics with a clear message if the container identifier space exceeds [`u32::MAX`].
    pub fn extend_from(&mut self, other: &DeclTable) {
        for info in other.iter() {
            self.insert(info.clone());
        }
        for (index, parent_container_id) in other.container_parents.entries.iter().enumerate() {
            let Some(parent_container_id) = parent_container_id else {
                continue;
            };
            let index = u32::try_from(index).unwrap_or_else(|_| {
                panic!("container parent table exceeds the supported u32 identifier space")
            });
            self.register_container_parent(ContainerId(index), Some(*parent_container_id));
        }
    }

    /// Performs the `register_container_parent` operation for this semantic value.
    pub fn register_container_parent(
        &mut self,
        container_id: ContainerId,
        parent_container_id: Option<ContainerId>,
    ) {
        self.container_parents
            .insert(container_id, parent_container_id);
    }

    /// Performs the `contains_key` operation for this semantic value.
    #[must_use]
    pub fn contains_key(&self, name: &str) -> bool {
        self.by_name.contains_key(name)
    }

    /// Performs the `get` operation for this semantic value.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&DeclInfo> {
        let decl_id = *self.by_name.get(name)?;
        self.by_id.get(decl_id)
    }

    /// Performs the `get_by_id` operation for this semantic value.
    #[must_use]
    pub fn get_by_id(&self, decl_id: DeclId) -> Option<&DeclInfo> {
        self.by_id.get(decl_id)
    }

    /// Performs the `iter` operation for this semantic value.
    pub fn iter(&self) -> impl Iterator<Item = &DeclInfo> {
        self.by_id.values()
    }

    /// Performs the `update_value` operation for this semantic value.
    pub fn update_value(&mut self, decl_id: DeclId, ty: Type, const_value: Option<Value>) {
        let Some(info) = self.by_id.get_mut(decl_id) else {
            return;
        };
        info.ty = ty;
        info.const_value = const_value;
    }

    /// Performs the `resolve_in_scope` operation for this semantic value.
    #[must_use]
    pub fn resolve_in_scope(&self, container_id: ContainerId, name: &str) -> Option<&DeclInfo> {
        let mut current = Some(container_id);
        while let Some(scope) = current {
            if let Some(decl_id) = self.by_owner_container.get(scope, name) {
                return self.by_id.get(decl_id);
            }
            current = self.container_parents.parent(scope);
        }
        None
    }

    /// Performs the `resolve_member` operation for this semantic value.
    #[must_use]
    pub fn resolve_member(&self, container_id: ContainerId, name: &str) -> Option<&DeclInfo> {
        let decl_id = self.by_owner_container.get(container_id, name)?;
        self.by_id.get(decl_id)
    }

    /// Performs the `iter_with_name_prefix` operation for this semantic value.
    pub fn iter_with_name_prefix<'a>(
        &'a self,
        prefix: &'a str,
    ) -> impl Iterator<Item = &'a DeclInfo> + 'a {
        self.by_id
            .values()
            .filter(move |info| info.name.starts_with(prefix))
    }
}

impl CanonicalPath {
    /// Performs the `new` operation for this semantic value.
    #[must_use]
    pub fn new(module: ModuleKey) -> Self {
        Self {
            module,
            segments: CanonicalPathSegments::new(),
            instantiation: None,
        }
    }

    /// Performs the `child` operation for this semantic value.
    #[must_use]
    pub fn child(&self, name: impl AsRef<str>) -> Self {
        let mut segments = self.segments.clone();
        segments.push(Arc::from(name.as_ref()));
        Self {
            module: self.module.clone(),
            segments,
            instantiation: self.instantiation.clone(),
        }
    }

    /// Extends this path while sharing the declaration name allocation.
    #[must_use]
    pub fn child_interned(&self, name: &InternedName) -> Self {
        let mut segments = self.segments.clone();
        segments.push(Arc::clone(&name.0));
        Self {
            module: self.module.clone(),
            segments,
            instantiation: self.instantiation.clone(),
        }
    }

    /// Performs the `with_instantiation` operation for this semantic value.
    #[must_use]
    pub fn with_instantiation(&self, instantiation: impl Into<String>) -> Self {
        let mut path = self.clone();
        path.instantiation = Some(Arc::from(instantiation.into()));
        path
    }

    /// Performs the `mangle` operation for this semantic value.
    #[must_use]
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

/// Performs the `display_path_segments` semantic operation.
#[must_use]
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
