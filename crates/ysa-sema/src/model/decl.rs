use crate::{
    Binding, Block, CanonicalPath, ContainerId, DeclId, Expr, ExprFact, FieldDecl, InternedName,
    ModuleId, ModuleKey, Name, Type, Value, Visibility,
};
use smallvec::SmallVec;
use std::sync::Arc;
use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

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
    /// A closed set of variants. `Some` is an explicit unsigned
    /// representation, `tag(u32)`: the variants are payloadless and numbered
    /// from zero in declaration order, and the tag crosses the C ABI as that
    /// integer. `None` lets the compiler pick the discriminant.
    Tag(Option<UnsignedRepr>),
    /// A nominal fixed-width set of independent bits.
    Flags(UnsignedRepr),
    /// An untagged union with overlapping plain-data members.
    Union,
    /// A module-owned handle whose representation is intentionally unavailable.
    Opaque,
}

impl AggregateKind {
    /// The discriminant of a tag with `variant_count` variants: its explicit
    /// representation, or the smallest that numbers them. `None` when this is
    /// not a tag. An invalid explicit representation, already reported at the
    /// declaration, lays out like an implicit one.
    #[must_use]
    pub fn tag_discriminant(self, variant_count: usize) -> Option<UnsignedRepr> {
        match self {
            Self::Tag(Some(repr)) if repr != UnsignedRepr::Invalid => Some(repr),
            Self::Tag(_) => Some(UnsignedRepr::for_variant_count(variant_count)),
            Self::Struct | Self::Flags(_) | Self::Union | Self::Opaque => None,
        }
    }

    /// Whether this is a tag with a valid explicit representation, which
    /// crosses the C ABI as its integer.
    #[must_use]
    pub fn has_tag_repr(self) -> bool {
        matches!(self, Self::Tag(Some(repr)) if repr != UnsignedRepr::Invalid)
    }
}

/// The type `@tagRepr(ty)` names: the integer a tag that declares its
/// representation is stored as. `kind` is the declaration kind of `ty` when it
/// is an aggregate.
pub(crate) fn tag_repr_type(ty: &Type, kind: Option<AggregateKind>) -> Result<Type, String> {
    match kind {
        Some(AggregateKind::Tag(Some(repr))) if repr != UnsignedRepr::Invalid => {
            Ok(repr.storage_type())
        }
        _ => Err(format!(
            "`{}` is not a tag that declares its representation, as in `tag(u32) {{ ... }}`",
            ty.display()
        )),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Unsigned storage representation of a flags declaration or of a tag that
/// declares one.
pub enum UnsignedRepr {
    /// Eight-bit storage.
    U8,
    /// Sixteen-bit storage.
    U16,
    /// Thirty-two-bit storage.
    U32,
    /// Sixty-four-bit storage.
    U64,
    /// Invalid source representation retained until diagnostics are emitted.
    Invalid,
}

impl UnsignedRepr {
    /// The representation that `ty` names, or `Invalid` when it is not an
    /// unsigned fixed-width integer.
    #[must_use]
    pub fn from_type(ty: &Type) -> Self {
        match ty {
            Type::U8 => Self::U8,
            Type::U16 => Self::U16,
            Type::U32 => Self::U32,
            Type::U64 => Self::U64,
            _ => Self::Invalid,
        }
    }

    /// The smallest representation that numbers `count` variants from zero.
    #[must_use]
    pub fn for_variant_count(count: usize) -> Self {
        let last = count.saturating_sub(1);
        if u8::try_from(last).is_ok() {
            Self::U8
        } else if u16::try_from(last).is_ok() {
            Self::U16
        } else if u32::try_from(last).is_ok() {
            Self::U32
        } else {
            Self::U64
        }
    }

    /// Whether `count` variants numbered from zero fit this representation.
    #[must_use]
    pub fn holds_variant_count(self, count: usize) -> bool {
        let Ok(last) = u64::try_from(count.saturating_sub(1)) else {
            return false;
        };
        match self {
            Self::U8 => u8::try_from(last).is_ok(),
            Self::U16 => u16::try_from(last).is_ok(),
            Self::U32 => u32::try_from(last).is_ok(),
            Self::U64 => true,
            Self::Invalid => false,
        }
    }

    /// Returns the semantic integer type used for runtime storage.
    #[must_use]
    pub fn storage_type(self) -> Type {
        match self {
            Self::U8 => Type::U8,
            Self::U16 => Type::U16,
            Self::U32 => Type::U32,
            Self::U64 => Type::U64,
            Self::Invalid => Type::Unknown,
        }
    }

    /// Returns the number of representable bits.
    #[must_use]
    pub fn bit_width(self) -> u32 {
        match self {
            Self::U8 => 8,
            Self::U16 => 16,
            Self::U32 => 32,
            Self::U64 => 64,
            Self::Invalid => 0,
        }
    }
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
    /// Module containing the protocol declaration.
    pub protocol_module_key: Option<ModuleKey>,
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
    pub proc: Arc<ProcDecl>,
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
