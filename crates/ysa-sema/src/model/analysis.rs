use crate::{
    CanonicalPath, ConstHead, Container, ContainerId, DeclHead, DeclId, LinkDirective, ModuleId,
    ModuleKey, ProcHead, SemanticModule, StructDecl, Type,
};
use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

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
/// A source constant whose initializer calls a `comptime proc` for a value,
/// evaluated during elaboration.
pub struct EvaluatedConst {
    /// The source constant's declaration.
    pub decl_id: DeclId,
    /// The constant with its initializer replaced by the evaluated value, or
    /// `None` when evaluation failed and reported why.
    pub syntax: Option<syntax::ConstSyntax>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic registration request alternatives.
pub enum RegistrationRequest {
    /// A source constant's compile-time value.
    EvaluatedConst(EvaluatedConst),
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
    /// Source constants whose initializers were evaluated at compile time.
    pub evaluated_consts: Vec<EvaluatedConst>,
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
