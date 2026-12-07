use crate::{
    AbiKind, CanonicalPath, ContainerId, Decl, DeclHead, DeclId, DeclTable, ModuleId, ModuleKey,
    ModuleRoots, ProcHeadsById, ProtocolHeadsById, RecursionContract, StructTable,
};
use smallvec::SmallVec;
use std::{collections::HashMap, sync::Arc};
use ysa_diagnostics::Span;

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
    /// Explicit native symbols exported by this source module.
    pub exports: Vec<ExportDecl>,
    /// Module-level assembly lines emitted verbatim into the object file.
    pub global_asm: Vec<GlobalAsmLine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// One module-level assembly line with its source location.
pub struct GlobalAsmLine {
    /// The raw assembly text.
    pub text: String,
    /// Source range of the string literal.
    pub span: Span,
    /// Declared recursion contract shared by the directive's lines.
    pub contract: RecursionContract,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Validated source declaration of one native symbol export.
pub struct ExportDecl {
    /// Export calling convention.
    pub abi: AbiKind,
    /// Exact native symbol name.
    pub symbol: String,
    /// Additional native names for the same procedure.
    pub aliases: Vec<ExportAlias>,
    /// Whether the symbol can be replaced by a strong definition at link time.
    pub weak: bool,
    /// Whether the symbol is hidden outside the linked object or image.
    pub hidden: bool,
    /// Optional native object section for the procedure body.
    pub section: Option<String>,
    /// Procedure declaration identity.
    pub decl_id: DeclId,
    /// Canonical procedure identity.
    pub canonical_path: CanonicalPath,
    /// Span of the referenced procedure name in the export directive.
    pub reference_span: Span,
    /// Span of the complete export directive.
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// One validated native alias attached to an exported procedure.
pub struct ExportAlias {
    /// Exact native alias name.
    pub symbol: String,
    /// Source range of the alias string literal.
    pub span: Span,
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
    /// Represents a flags namespace.
    Flags,
    /// Represents an opaque handle namespace.
    Opaque,
    /// Represents the protocol semantic form.
    Protocol,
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

#[derive(Clone, Debug, PartialEq, Eq)]
/// The modules one analysis can reach, and the roots that name their files.
pub struct ModuleRegistry {
    entries: Vec<Option<Arc<ModuleInfo>>>,
    ids_by_key: HashMap<ModuleKey, ModuleId>,
    roots: Arc<ModuleRoots>,
}

impl ModuleRegistry {
    /// Creates an empty registry whose imports resolve through `roots`.
    #[must_use]
    pub fn new(roots: Arc<ModuleRoots>) -> Self {
        Self {
            entries: Vec::new(),
            ids_by_key: HashMap::new(),
            roots,
        }
    }

    /// Returns the roots that name the files of registered modules.
    #[must_use]
    pub fn roots(&self) -> &ModuleRoots {
        &self.roots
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
        self.insert_shared(Arc::new(info));
    }

    /// Inserts shared module information without cloning its declaration arenas.
    ///
    /// # Panics
    ///
    /// Panics when a module key or identifier is already registered.
    pub fn insert_shared(&mut self, info: Arc<ModuleInfo>) {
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
        self.entries.get(module_id.0 as usize)?.as_deref()
    }

    /// Performs the `get_by_module_key` operation for this semantic value.
    #[must_use]
    pub fn get_by_module_key(&self, module_key: &ModuleKey) -> Option<&ModuleInfo> {
        let module_id = *self.ids_by_key.get(module_key)?;
        self.get_by_module_id(module_id)
    }

    /// Performs the `values` operation for this semantic value.
    pub fn values(&self) -> impl Iterator<Item = &ModuleInfo> {
        self.entries.iter().filter_map(Option::as_deref)
    }
}
