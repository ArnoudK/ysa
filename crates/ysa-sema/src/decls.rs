use ysa_syntax as syntax;

use crate::{
    AggregateKind, AggregateType, Binding, CanonicalPath, ConstHead, Container, ContainerId,
    ContainerKind, ContainerMembers, ContainerParentsById, DeclHead, DeclId, DeclInfo, DeclTable,
    FieldDecl, FlagsRepr, InternedName, ModuleId, ModuleKey, ParamMode, ProcHead, ProcParam,
    ProcTypeParam, ProtocolConstraint, ProtocolConstraints, ProtocolDecl, StructDecl, StructFields,
    SymbolInterner, Type, Value, Visibility, typecheck::lower_type,
};

use std::{collections::HashMap, sync::Arc};

struct DeclCollector<'a> {
    module_key: &'a ModuleKey,
    interner: SymbolInterner,
    heads: Vec<DeclHead>,
    next_decl_id: u32,
    next_container_id: u32,
}

/// Public collect decl heads semantic operation.
#[must_use]
pub fn collect_decl_heads(module: &syntax::ModuleSyntax, module_key: &ModuleKey) -> Vec<DeclHead> {
    let mut heads = DeclCollector::new(module_key).collect_module(module);
    normalize_decl_heads(&mut heads);
    heads
}

/// Public normalize decl heads semantic operation.
pub fn normalize_decl_heads(heads: &mut [DeclHead]) {
    let resolver = AggregateResolver::from_heads(heads.iter());
    for head in heads {
        normalize_decl_head(head, &resolver);
    }
}

pub(crate) fn resolve_type_in_heads(ty: &mut Type, container_id: ContainerId, heads: &[DeclHead]) {
    let resolver = AggregateResolver::from_heads(heads.iter());
    normalize_type(ty, container_id, &resolver);
}

/// Public collect decl table semantic operation.
pub fn collect_decl_table<'a>(
    heads: impl IntoIterator<Item = &'a DeclHead>,
    module_id: ModuleId,
) -> DeclTable {
    let heads = heads.into_iter().collect::<Vec<_>>();
    let (declaration_capacity, container_capacity) = decl_table_capacities(&heads);
    let mut table = DeclTable::with_id_capacities(declaration_capacity, container_capacity);
    table.register_container_parent(ContainerId(0), None);
    for head in heads {
        insert_decl_head(&mut table, head, module_id);
    }
    table
}

fn decl_table_capacities(heads: &[&DeclHead]) -> (usize, usize) {
    let mut max_decl_id = 0_u32;
    let mut max_container_id = 0_u32;
    for head in heads {
        match head {
            DeclHead::Struct(item) => {
                max_decl_id = max_decl_id.max(item.decl_id.0);
                max_container_id = max_container_id
                    .max(item.container_id.0)
                    .max(item.parent_container_id.0);
            }
            DeclHead::Protocol(item) => {
                max_decl_id = item
                    .methods
                    .iter()
                    .fold(max_decl_id.max(item.decl_id.0), |current, method| {
                        current.max(method.decl_id.0)
                    });
                max_container_id = max_container_id
                    .max(item.container_id.0)
                    .max(item.parent_container_id.0);
            }
            DeclHead::Const(item) => {
                max_decl_id = max_decl_id.max(item.decl_id.0);
                max_container_id = max_container_id.max(item.container_id.0);
            }
            DeclHead::Proc(item) => {
                max_decl_id = max_decl_id.max(item.decl_id.0);
                max_container_id = max_container_id.max(item.container_id.0);
            }
        }
    }
    (max_decl_id as usize + 1, max_container_id as usize + 1)
}

fn insert_decl_head(table: &mut DeclTable, head: &DeclHead, module_id: ModuleId) {
    match head {
        DeclHead::Struct(item) => {
            let identity = AggregateType {
                decl_id: item.decl_id,
                module_key: Some(item.canonical_path.module.clone()),
                generated_identity: item.generated_identity.clone(),
                name: item.name.clone().into(),
            };
            let aggregate = match item.kind {
                AggregateKind::Flags(repr) => Type::Flags {
                    aggregate: identity,
                    repr,
                },
                _ => Type::Aggregate(identity),
            };
            table.register_container_parent(item.container_id, Some(item.parent_container_id));
            table.insert(DeclInfo {
                decl_id: item.decl_id,
                module_id,
                name: item.name.clone(),
                visibility: item.visibility,
                owner_container_id: item.parent_container_id,
                container_id: item.container_id,
                definition_span: item.source_name.span,
                canonical_path: item.canonical_path.clone(),
                ty: aggregate.clone(),
                const_value: Some(Value::Type(aggregate)),
            });
        }
        DeclHead::Protocol(item) => {
            table.register_container_parent(item.container_id, Some(item.parent_container_id));
            table.insert(DeclInfo {
                decl_id: item.decl_id,
                module_id,
                name: item.name.clone(),
                visibility: item.visibility,
                owner_container_id: item.parent_container_id,
                container_id: item.container_id,
                definition_span: item.source_name.span,
                canonical_path: item.canonical_path.clone(),
                ty: Type::Type,
                const_value: None,
            });
            for method in &item.methods {
                table.insert(DeclInfo {
                    decl_id: method.decl_id,
                    module_id,
                    name: method.name.clone(),
                    visibility: method.visibility,
                    owner_container_id: item.container_id,
                    container_id: item.container_id,
                    definition_span: method.source_name.span,
                    canonical_path: method.canonical_path.clone(),
                    ty: proc_head_type(method),
                    const_value: None,
                });
            }
        }
        DeclHead::Const(item) => {
            table.insert(DeclInfo {
                decl_id: item.decl_id,
                module_id,
                name: item.name.clone(),
                visibility: item.visibility,
                owner_container_id: item.container_id,
                container_id: item.container_id,
                definition_span: item.source_name.span,
                canonical_path: item.canonical_path.clone(),
                ty: Type::Unknown,
                const_value: None,
            });
        }
        DeclHead::Proc(item) => {
            let ty = proc_head_type(item);
            table.insert(DeclInfo {
                decl_id: item.decl_id,
                module_id,
                name: item.name.clone(),
                visibility: item.visibility,
                owner_container_id: item.container_id,
                container_id: item.container_id,
                definition_span: item.source_name.span,
                canonical_path: item.canonical_path.clone(),
                ty: ty.clone(),
                const_value: Some(Value::ProcRef {
                    canonical_path: item.canonical_path.clone(),
                    module_id,
                    decl_id: item.decl_id,
                    ty,
                }),
            });
        }
    }
}

fn proc_head_type(head: &ProcHead) -> Type {
    Type::Proc {
        c_variadic: false,
        params: head
            .params
            .iter()
            .map(|param| ProcTypeParam {
                name: param.binding.name.clone(),
                ty: param.binding.ty.clone(),
            })
            .collect(),
        return_type: Arc::new(head.return_type.clone()),
    }
}

/// Public collect containers semantic operation.
#[must_use]
pub fn collect_containers(heads: &[DeclHead], module_path: CanonicalPath) -> Vec<Container> {
    let mut containers = Vec::new();
    containers.push(Container {
        container_id: ContainerId(0),
        kind: ContainerKind::Module,
        name: None,
        decl_id: None,
        parent_container_id: None,
        canonical_path: module_path,
        members: ContainerMembers::new(),
    });

    for head in heads {
        match head {
            DeclHead::Struct(item) => {
                push_container_member(&mut containers, item.parent_container_id, item.decl_id);
                containers.push(Container {
                    container_id: item.container_id,
                    kind: match item.kind {
                        AggregateKind::Struct | AggregateKind::Union => ContainerKind::Struct,
                        AggregateKind::Tag => ContainerKind::Tag,
                        AggregateKind::Flags(_) => ContainerKind::Flags,
                        AggregateKind::Opaque => ContainerKind::Opaque,
                    },
                    name: Some(item.name.to_string()),
                    decl_id: Some(item.decl_id),
                    parent_container_id: Some(item.parent_container_id),
                    canonical_path: item.canonical_path.clone(),
                    members: ContainerMembers::new(),
                });
            }
            DeclHead::Protocol(item) => {
                push_container_member(&mut containers, item.parent_container_id, item.decl_id);
                containers.push(Container {
                    container_id: item.container_id,
                    kind: ContainerKind::Protocol,
                    name: Some(item.name.to_string()),
                    decl_id: Some(item.decl_id),
                    parent_container_id: Some(item.parent_container_id),
                    canonical_path: item.canonical_path.clone(),
                    members: item.methods.iter().map(|method| method.decl_id).collect(),
                });
            }
            DeclHead::Const(item) => {
                push_container_member(&mut containers, item.container_id, item.decl_id);
            }
            DeclHead::Proc(item) => {
                push_container_member(&mut containers, item.container_id, item.decl_id);
            }
        }
    }

    containers
}

fn push_container_member(
    containers: &mut Vec<Container>,
    container_id: ContainerId,
    decl_id: DeclId,
) {
    if let Some(container) = containers
        .iter_mut()
        .find(|container| container.container_id == container_id)
    {
        container.members.push(decl_id);
        return;
    }

    containers.push(Container {
        container_id,
        kind: ContainerKind::Module,
        name: None,
        decl_id: None,
        parent_container_id: None,
        canonical_path: CanonicalPath::new(ModuleKey::Synthetic(
            format!("pending-container-{}", container_id.0).into(),
        )),
        members: smallvec::smallvec![decl_id],
    });
}

fn classify_param_mode(proc_is_comptime: bool, ty: &Type) -> ParamMode {
    if proc_is_comptime {
        ParamMode::Comptime
    } else {
        match ty {
            Type::Type | Type::Abi => ParamMode::Comptime,
            _ => ParamMode::Runtime,
        }
    }
}

impl DeclCollector<'_> {
    fn new(module_key: &ModuleKey) -> DeclCollector<'_> {
        DeclCollector {
            module_key,
            interner: SymbolInterner::new(),
            heads: Vec::new(),
            next_decl_id: 0,
            next_container_id: 1,
        }
    }

    fn collect_module(mut self, module: &syntax::ModuleSyntax) -> Vec<DeclHead> {
        let root_path = CanonicalPath::new(self.module_key.clone());
        self.collect_items(&module.items, ContainerId(0), &root_path);
        self.heads
    }

    fn collect_items(
        &mut self,
        items: &[syntax::ItemSyntax],
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
    ) {
        for item in items {
            self.collect_item(item, parent_container_id, parent_path);
        }
    }

    fn collect_item(
        &mut self,
        item: &syntax::ItemSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
    ) {
        let (item, public) = item.declaration();
        let visibility = if public {
            Visibility::Public
        } else {
            Visibility::Private
        };
        match item {
            syntax::ItemSyntax::Public { item, .. } => {
                self.collect_item(item, parent_container_id, parent_path);
            }
            syntax::ItemSyntax::Directive(_) | syntax::ItemSyntax::Test(_) => {}
            syntax::ItemSyntax::Struct(item) => {
                self.collect_struct(item, parent_container_id, parent_path, visibility);
            }
            syntax::ItemSyntax::Opaque(item) => {
                self.collect_opaque(item, parent_container_id, parent_path, visibility);
            }
            syntax::ItemSyntax::Tag(item) => {
                self.collect_tag(item, parent_container_id, parent_path, visibility);
            }
            syntax::ItemSyntax::Union(item) => {
                self.collect_union(item, parent_container_id, parent_path, visibility);
            }
            syntax::ItemSyntax::Flags(item) => {
                self.collect_flags(item, parent_container_id, parent_path, visibility);
            }
            syntax::ItemSyntax::Error(item) => {
                self.collect_error(item, parent_container_id, parent_path, visibility);
            }
            syntax::ItemSyntax::Protocol(item) => {
                self.collect_protocol(item, parent_container_id, parent_path, visibility);
            }
            syntax::ItemSyntax::Proc(item) => {
                self.collect_proc(item, parent_container_id, parent_path, visibility);
            }
            syntax::ItemSyntax::Const(item) => {
                self.collect_const(item, parent_container_id, parent_path, visibility);
            }
        }
    }

    fn collect_struct(
        &mut self,
        item: &syntax::StructSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
        visibility: Visibility,
    ) {
        let decl_id = self.next_decl_id();
        let container_id = self.next_container_id();
        let name = InternedName::from(item.name.as_str());
        let canonical_path = parent_path.child_interned(&name);
        let fields = item
            .members
            .iter()
            .filter_map(|member| match member {
                syntax::StructMemberSyntax::Field(field) => Some(FieldDecl {
                    name: field.name.clone(),
                    definition_span: field.name_span,
                    mutable: field.mutable,
                    ty: lower_type(&field.ty),
                }),
                syntax::StructMemberSyntax::Item(_) => None,
            })
            .collect::<StructFields>();
        self.heads.push(DeclHead::Struct(Arc::new(StructDecl {
            decl_id,
            container_id,
            parent_container_id,
            canonical_path: canonical_path.clone(),
            generated_identity: None,
            source_name: self.interner.name(&item.name, item.name_span),
            name,
            visibility,
            kind: AggregateKind::Struct,
            note: item.note.clone(),
            fields,
        })));

        for member in &item.members {
            if let syntax::StructMemberSyntax::Item(nested_item) = member {
                self.collect_item(nested_item, container_id, &canonical_path);
            }
        }
    }

    fn collect_union(
        &mut self,
        item: &syntax::UnionSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
        visibility: Visibility,
    ) {
        let decl_id = self.next_decl_id();
        let container_id = self.next_container_id();
        let name = InternedName::from(item.name.as_str());
        let canonical_path = parent_path.child_interned(&name);
        let fields = item
            .fields
            .iter()
            .map(|field| FieldDecl {
                name: field.name.clone(),
                definition_span: field.name_span,
                mutable: false,
                ty: lower_type(&field.ty),
            })
            .collect::<StructFields>();
        self.heads.push(DeclHead::Struct(Arc::new(StructDecl {
            decl_id,
            container_id,
            parent_container_id,
            canonical_path,
            generated_identity: None,
            source_name: self.interner.name(&item.name, item.name_span),
            name,
            visibility,
            kind: AggregateKind::Union,
            note: item.note.clone(),
            fields,
        })));
    }

    fn collect_opaque(
        &mut self,
        item: &syntax::OpaqueSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
        visibility: Visibility,
    ) {
        let decl_id = self.next_decl_id();
        let container_id = self.next_container_id();
        let name = InternedName::from(item.name.as_str());
        let canonical_path = parent_path.child_interned(&name);
        self.heads.push(DeclHead::Struct(Arc::new(StructDecl {
            decl_id,
            container_id,
            parent_container_id,
            canonical_path,
            generated_identity: None,
            source_name: self.interner.name(&item.name, item.name_span),
            name,
            visibility,
            kind: AggregateKind::Opaque,
            note: item.note.clone(),
            fields: StructFields::new(),
        })));
    }

    fn collect_tag(
        &mut self,
        item: &syntax::TagSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
        visibility: Visibility,
    ) {
        let decl_id = self.next_decl_id();
        let container_id = self.next_container_id();
        let name = InternedName::from(item.name.as_str());
        let canonical_path = parent_path.child_interned(&name);
        let fields = item
            .variants
            .iter()
            .map(|variant| FieldDecl {
                name: variant.name.clone(),
                definition_span: variant.name_span,
                mutable: false,
                ty: lower_type(&variant.ty),
            })
            .collect::<StructFields>();
        self.heads.push(DeclHead::Struct(Arc::new(StructDecl {
            decl_id,
            container_id,
            parent_container_id,
            canonical_path,
            generated_identity: None,
            source_name: self.interner.name(&item.name, item.name_span),
            name,
            visibility,
            kind: AggregateKind::Tag,
            note: item.note.clone(),
            fields,
        })));
    }

    fn collect_flags(
        &mut self,
        item: &syntax::FlagsSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
        visibility: Visibility,
    ) {
        let decl_id = self.next_decl_id();
        let container_id = self.next_container_id();
        let name = InternedName::from(item.name.as_str());
        let canonical_path = parent_path.child_interned(&name);
        let repr = match lower_type(&item.backing) {
            Type::U8 => FlagsRepr::U8,
            Type::U16 => FlagsRepr::U16,
            Type::U32 => FlagsRepr::U32,
            Type::U64 => FlagsRepr::U64,
            _ => FlagsRepr::Invalid,
        };
        let fields = item
            .members
            .iter()
            .map(|member| FieldDecl {
                name: member.name.clone(),
                definition_span: member.span,
                mutable: false,
                ty: Type::Unit,
            })
            .collect::<StructFields>();
        self.heads.push(DeclHead::Struct(Arc::new(StructDecl {
            decl_id,
            container_id,
            parent_container_id,
            canonical_path,
            generated_identity: None,
            source_name: self.interner.name(&item.name, item.name_span),
            name,
            visibility,
            kind: AggregateKind::Flags(repr),
            note: item.note.clone(),
            fields,
        })));
    }

    fn collect_error(
        &mut self,
        item: &syntax::ErrorSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
        visibility: Visibility,
    ) {
        let decl_id = self.next_decl_id();
        let container_id = self.next_container_id();
        let name = InternedName::from(item.name.as_str());
        let canonical_path = parent_path.child_interned(&name);
        let fields = item
            .variants
            .iter()
            .map(|variant| FieldDecl {
                name: variant.name.clone(),
                definition_span: variant.span,
                mutable: false,
                ty: Type::Unit,
            })
            .collect::<StructFields>();
        self.heads.push(DeclHead::Struct(Arc::new(StructDecl {
            decl_id,
            container_id,
            parent_container_id,
            canonical_path,
            generated_identity: None,
            source_name: self.interner.name(&item.name, item.name_span),
            name,
            visibility,
            kind: AggregateKind::Tag,
            note: item.note.clone(),
            fields,
        })));
    }

    fn collect_protocol(
        &mut self,
        item: &syntax::ProtocolSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
        visibility: Visibility,
    ) {
        let decl_id = self.next_decl_id();
        let container_id = self.next_container_id();
        let name = InternedName::from(item.name.as_str());
        let canonical_path = parent_path.child_interned(&name);
        let methods = item
            .methods
            .iter()
            .map(|method| {
                let method_decl_id = self.next_decl_id();
                let method_name = InternedName::from(method.name.as_str());
                ProcHead {
                    decl_id: method_decl_id,
                    origin_decl_id: None,
                    container_id,
                    canonical_path: canonical_path.child_interned(&method_name),
                    source_name: self.interner.name(&method.name, method.name_span),
                    name: method_name,
                    visibility,
                    note: method.note.clone(),
                    comptime: method.comptime,
                    params: method
                        .params
                        .iter()
                        .map(|param| {
                            let ty = lower_type(&param.ty);
                            ProcParam {
                                name: self.interner.name(&param.name, param.name_span),
                                mode: classify_param_mode(method.comptime, &ty),
                                binding: Binding {
                                    name: param.name.clone(),
                                    definition_span: param.name_span,
                                    note: None,
                                    ty,
                                    reassignable: param.mutable,
                                    mutable: param.mutable,
                                },
                                constraints: protocol_constraints_from_type(
                                    &param.ty,
                                    &mut self.interner,
                                ),
                            }
                        })
                        .collect(),
                    return_type: method.return_type.as_ref().map_or(Type::Unit, lower_type),
                }
            })
            .collect();
        self.heads.push(DeclHead::Protocol(Arc::new(ProtocolDecl {
            decl_id,
            container_id,
            parent_container_id,
            canonical_path,
            source_name: self.interner.name(&item.name, item.name_span),
            name,
            visibility,
            note: item.note.clone(),
            methods,
        })));
    }

    fn collect_proc(
        &mut self,
        item: &syntax::ProcSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
        visibility: Visibility,
    ) {
        let decl_id = self.next_decl_id();
        let name = InternedName::from(item.name.as_str());
        self.heads.push(DeclHead::Proc(Arc::new(ProcHead {
            decl_id,
            origin_decl_id: None,
            container_id: parent_container_id,
            canonical_path: parent_path.child_interned(&name),
            source_name: self.interner.name(&item.name, item.name_span),
            name,
            visibility,
            note: item.note.clone(),
            comptime: item.comptime,
            params: item
                .params
                .iter()
                .map(|param| {
                    let ty = lower_type(&param.ty);
                    ProcParam {
                        name: self.interner.name(&param.name, param.name_span),
                        mode: classify_param_mode(item.comptime, &ty),
                        binding: Binding {
                            name: param.name.clone(),
                            definition_span: param.name_span,
                            note: None,
                            ty,
                            reassignable: param.mutable,
                            mutable: param.mutable,
                        },
                        constraints: protocol_constraints_from_type(&param.ty, &mut self.interner),
                    }
                })
                .collect(),
            return_type: item.return_type.as_ref().map_or(Type::Unit, lower_type),
        })));
    }

    fn collect_const(
        &mut self,
        item: &syntax::ConstSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
        visibility: Visibility,
    ) {
        let decl_id = self.next_decl_id();
        let name = InternedName::from(item.name.as_str());
        self.heads.push(DeclHead::Const(Arc::new(ConstHead {
            decl_id,
            container_id: parent_container_id,
            canonical_path: parent_path.child_interned(&name),
            source_name: self.interner.name(&item.name, item.name_span),
            name,
            visibility,
            note: item.note.clone(),
        })));
    }

    fn next_decl_id(&mut self) -> DeclId {
        let id = DeclId(self.next_decl_id);
        self.next_decl_id += 1;
        id
    }

    fn next_container_id(&mut self) -> ContainerId {
        let id = ContainerId(self.next_container_id);
        self.next_container_id += 1;
        id
    }
}

struct AggregateResolver {
    container_parents: ContainerParentsById,
    container_aggregates: ContainerAggregatesById,
    protocols: ProtocolDeclsByName,
}

#[derive(Default)]
struct ContainerAggregatesById {
    entries: Vec<HashMap<String, Type>>,
}

#[derive(Default)]
struct ProtocolDeclsByName {
    entries: HashMap<String, (ModuleKey, DeclId)>,
}

impl ContainerAggregatesById {
    fn insert(&mut self, container_id: ContainerId, name: String, aggregate: Type) {
        let index = container_id.0 as usize;
        if self.entries.len() <= index {
            self.entries.resize_with(index + 1, HashMap::new);
        }
        self.entries[index].insert(name, aggregate);
    }

    fn get(&self, container_id: ContainerId, name: &str) -> Option<&Type> {
        self.entries
            .get(container_id.0 as usize)
            .and_then(|aggregates| aggregates.get(name))
    }
}

impl ProtocolDeclsByName {
    fn insert(&mut self, name: String, module_key: ModuleKey, decl_id: DeclId) {
        self.entries.insert(name, (module_key, decl_id));
    }

    fn get(&self, name: &str) -> Option<&(ModuleKey, DeclId)> {
        self.entries.get(name)
    }
}

impl AggregateResolver {
    fn from_heads<'a>(heads: impl IntoIterator<Item = &'a DeclHead>) -> Self {
        let mut container_parents = ContainerParentsById::default();
        container_parents.insert(ContainerId(0), None);
        let mut container_aggregates = ContainerAggregatesById::default();
        let mut protocols = ProtocolDeclsByName::default();

        for head in heads {
            match head {
                DeclHead::Struct(item) => {
                    container_parents.insert(item.container_id, Some(item.parent_container_id));
                    let identity = AggregateType {
                        decl_id: item.decl_id,
                        module_key: Some(item.canonical_path.module.clone()),
                        generated_identity: item.generated_identity.clone(),
                        name: item.name.clone().into(),
                    };
                    let ty = match item.kind {
                        AggregateKind::Flags(repr) => Type::Flags {
                            aggregate: identity,
                            repr,
                        },
                        _ => Type::Aggregate(identity),
                    };
                    container_aggregates.insert(
                        item.parent_container_id,
                        item.name.to_string(),
                        ty,
                    );
                }
                DeclHead::Protocol(item) => {
                    container_parents.insert(item.container_id, Some(item.parent_container_id));
                    protocols.insert(
                        item.name.to_string(),
                        item.canonical_path.module.clone(),
                        item.decl_id,
                    );
                }
                DeclHead::Const(_) | DeclHead::Proc(_) => {}
            }
        }

        Self {
            container_parents,
            container_aggregates,
            protocols,
        }
    }

    fn resolve(&self, container_id: ContainerId, name: &str) -> Option<Type> {
        let mut current = Some(container_id);
        while let Some(scope) = current {
            if let Some(aggregate) = self.container_aggregates.get(scope, name) {
                return Some(aggregate.clone());
            }
            current = self.container_parents.parent(scope);
        }
        None
    }
}

fn normalize_decl_head(head: &mut DeclHead, resolver: &AggregateResolver) {
    match head {
        DeclHead::Struct(item) => {
            let item = Arc::make_mut(item);
            for field in &mut item.fields {
                normalize_type(&mut field.ty, item.container_id, resolver);
            }
        }
        DeclHead::Protocol(item) => {
            let item = Arc::make_mut(item);
            for method in &mut item.methods {
                for param in &mut method.params {
                    normalize_type(&mut param.binding.ty, method.container_id, resolver);
                    param.mode = classify_param_mode(method.comptime, &param.binding.ty);
                    normalize_protocol_constraints(&mut param.constraints, resolver);
                }
                normalize_type(&mut method.return_type, method.container_id, resolver);
            }
        }
        DeclHead::Const(_) => {}
        DeclHead::Proc(item) => {
            let item = Arc::make_mut(item);
            for param in &mut item.params {
                normalize_type(&mut param.binding.ty, item.container_id, resolver);
                param.mode = classify_param_mode(item.comptime, &param.binding.ty);
                normalize_protocol_constraints(&mut param.constraints, resolver);
            }
            normalize_type(&mut item.return_type, item.container_id, resolver);
        }
    }
}

fn protocol_constraints_from_type(
    ty: &syntax::TypeSyntax,
    interner: &mut SymbolInterner,
) -> ProtocolConstraints {
    let syntax::TypeSyntax::BuiltinCall { builtin, args, .. } = ty else {
        return ProtocolConstraints::new();
    };
    if builtin.name != "conforms" {
        return ProtocolConstraints::new();
    }
    args.iter()
        .filter_map(|arg| {
            let syntax::ExprSyntax::Type(protocol) = arg else {
                return None;
            };
            let (protocol_name, protocol_span) = match protocol {
                syntax::TypeSyntax::Named { name, span } => (name.clone(), *span),
                syntax::TypeSyntax::Path { segments, span } => {
                    let mut protocol_name = String::new();
                    for (index, segment) in segments.iter().enumerate() {
                        if index > 0 {
                            protocol_name.push('.');
                        }
                        protocol_name.push_str(&segment.name);
                    }
                    (protocol_name, *span)
                }
                _ => return None,
            };
            Some(ProtocolConstraint {
                name: interner.name(&protocol_name, protocol_span),
                protocol_name,
                protocol_module_key: None,
                protocol_decl_id: None,
            })
        })
        .collect()
}

fn normalize_protocol_constraints(
    constraints: &mut [ProtocolConstraint],
    resolver: &AggregateResolver,
) {
    for constraint in constraints {
        if let Some((module_key, decl_id)) = resolver.protocols.get(&constraint.protocol_name) {
            constraint.protocol_module_key = Some(module_key.clone());
            constraint.protocol_decl_id = Some(*decl_id);
        }
    }
}

fn normalize_type(ty: &mut Type, container_id: ContainerId, resolver: &AggregateResolver) {
    match ty {
        Type::Slice { element, .. }
        | Type::UnknownArray { element, .. }
        | Type::FixedArray { element, .. }
        | Type::Option(element) => {
            normalize_type(Arc::make_mut(element), container_id, resolver);
        }
        Type::ErrorUnion { error, payload } => {
            normalize_type(Arc::make_mut(error), container_id, resolver);
            normalize_type(Arc::make_mut(payload), container_id, resolver);
        }
        Type::Pointer { pointee, .. } => {
            normalize_type(Arc::make_mut(pointee), container_id, resolver);
        }
        Type::Proc {
            params,
            return_type,
            ..
        } => {
            for param in Arc::make_mut(params) {
                normalize_type(&mut param.ty, container_id, resolver);
            }
            normalize_type(Arc::make_mut(return_type), container_id, resolver);
        }
        Type::Aggregate(aggregate) if !aggregate.is_resolved() => {
            if let Some(resolved) = resolver.resolve(container_id, &aggregate.name) {
                *ty = resolved;
            }
        }
        _ => {}
    }
}
