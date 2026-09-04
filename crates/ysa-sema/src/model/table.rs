use crate::{
    AggregateKey, AggregateKind, AggregateType, CanonicalPath, ContainerId, Decl, DeclId, DeclInfo,
    FieldDecl, InternedName, ModuleKey, ModuleRegistry, ProcHead, ProtocolDecl, Type, Value,
};
use std::collections::HashMap;
use ysa_diagnostics::Span;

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

impl StructTable {
    /// Performs the `insert` operation for this semantic value.
    pub fn insert(&mut self, info: StructInfo) {
        let key = AggregateKey {
            module: info.canonical_path.module.clone(),
            decl_id: info.decl_id,
            generated_identity: info.generated_identity.clone(),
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
            generated_identity: None,
        })
    }

    /// Performs the `get_aggregate` operation for this semantic value.
    #[must_use]
    pub fn get_aggregate(&self, aggregate: &AggregateType) -> Option<&StructInfo> {
        self.infos.get(&aggregate.resolved_key()?)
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

impl DeclInfoById {
    fn with_capacity(capacity: usize) -> Self {
        let mut entries = Vec::with_capacity(capacity);
        entries.resize_with(capacity, || None);
        Self { entries }
    }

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
    fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: vec![None; capacity],
        }
    }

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
    fn with_capacity(capacity: usize) -> Self {
        let mut entries = Vec::with_capacity(capacity);
        entries.resize_with(capacity, HashMap::new);
        Self { entries }
    }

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
    /// Creates a declaration table sized for dense module-local identities.
    #[must_use]
    pub fn with_id_capacities(declaration_capacity: usize, container_capacity: usize) -> Self {
        Self {
            by_name: HashMap::with_capacity(declaration_capacity),
            by_id: DeclInfoById::with_capacity(declaration_capacity),
            by_owner_container: ContainerMembersById::with_capacity(container_capacity),
            container_parents: ContainerParentsById::with_capacity(container_capacity),
        }
    }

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
