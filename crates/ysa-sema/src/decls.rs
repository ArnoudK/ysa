use ysa_syntax as syntax;

use crate::{typecheck::lower_type, *};

use std::{collections::HashMap, sync::Arc};

struct DeclCollector<'a> {
    module_key: &'a ModuleKey,
    heads: Vec<DeclHead>,
    next_decl_id: u32,
    next_container_id: u32,
}

pub fn collect_decl_heads(module: &syntax::ModuleSyntax, module_key: &ModuleKey) -> Vec<DeclHead> {
    let mut heads = DeclCollector::new(module_key).collect_module(module);
    normalize_decl_heads(&mut heads);
    heads
}

pub fn normalize_decl_heads(heads: &mut [DeclHead]) {
    let resolver = AggregateResolver::from_heads(heads.iter());
    for head in heads {
        normalize_decl_head(head, &resolver);
    }
}

pub(crate) fn resolve_type_in_heads(ty: &mut Type, container_id: ContainerId, heads: &[&DeclHead]) {
    let resolver = AggregateResolver::from_heads(heads.iter().copied());
    normalize_type(ty, container_id, &resolver);
}

pub fn collect_decl_table<'a>(heads: impl IntoIterator<Item = &'a DeclHead>) -> DeclTable {
    let mut table = DeclTable::default();
    table.register_container_parent(ContainerId(0), None);
    for head in heads {
        match head {
            DeclHead::Struct(item) => {
                let aggregate = Type::Aggregate(AggregateType {
                    decl_id: item.decl_id,
                    module_key: Some(item.canonical_path.module.clone()),
                    name: item.name.clone(),
                });
                table.register_container_parent(item.container_id, Some(item.parent_container_id));
                table.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone(),
                    owner_container_id: item.parent_container_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: aggregate.clone(),
                    const_value: Some(Value::Type(aggregate)),
                });
            }
            DeclHead::Protocol(item) => {
                table.register_container_parent(item.container_id, Some(item.parent_container_id));
                table.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone(),
                    owner_container_id: item.parent_container_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: Type::Type,
                    const_value: None,
                });
                for method in &item.methods {
                    table.insert(DeclInfo {
                        decl_id: method.decl_id,
                        name: method.name.clone(),
                        owner_container_id: item.container_id,
                        container_id: item.container_id,
                        definition_span: method.definition_span,
                        canonical_path: method.canonical_path.clone(),
                        ty: Type::Proc {
                            params: method
                                .params
                                .iter()
                                .map(|param| ProcTypeParam {
                                    name: param.binding.name.clone(),
                                    ty: param.binding.ty.clone(),
                                })
                                .collect(),
                            return_type: Arc::new(method.return_type.clone()),
                        },
                        const_value: None,
                    });
                }
            }
            DeclHead::Const(item) => {
                table.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone(),
                    owner_container_id: item.container_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: Type::Unknown,
                    const_value: None,
                });
            }
            DeclHead::Proc(item) => {
                let ty = Type::Proc {
                    params: item
                        .params
                        .iter()
                        .map(|param| ProcTypeParam {
                            name: param.binding.name.clone(),
                            ty: param.binding.ty.clone(),
                        })
                        .collect(),
                    return_type: Arc::new(item.return_type.clone()),
                };
                table.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone(),
                    owner_container_id: item.container_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: ty.clone(),
                    const_value: Some(Value::ProcRef {
                        canonical_path: item.canonical_path.clone(),
                        ty,
                    }),
                });
            }
        }
    }
    table
}

pub fn collect_containers(heads: &[DeclHead], module_path: CanonicalPath) -> Vec<Container> {
    let mut containers = Vec::new();
    containers.push(Container {
        container_id: ContainerId(0),
        kind: ContainerKind::Module,
        name: None,
        decl_id: None,
        parent_container_id: None,
        canonical_path: module_path,
        members: Vec::new(),
    });

    for head in heads {
        match head {
            DeclHead::Struct(item) => {
                push_container_member(&mut containers, item.parent_container_id, item.decl_id);
                containers.push(Container {
                    container_id: item.container_id,
                    kind: match item.kind {
                        AggregateKind::Struct => ContainerKind::Struct,
                        AggregateKind::Tag => ContainerKind::Tag,
                    },
                    name: Some(item.name.clone()),
                    decl_id: Some(item.decl_id),
                    parent_container_id: Some(item.parent_container_id),
                    canonical_path: item.canonical_path.clone(),
                    members: Vec::new(),
                });
            }
            DeclHead::Protocol(item) => {
                push_container_member(&mut containers, item.parent_container_id, item.decl_id);
                containers.push(Container {
                    container_id: item.container_id,
                    kind: ContainerKind::Protocol,
                    name: Some(item.name.clone()),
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
        canonical_path: CanonicalPath::new(ModuleKey::Synthetic(format!(
            "pending-container-{}",
            container_id.0
        ))),
        members: vec![decl_id],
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

pub(crate) fn collect_proc_syntaxes(module: &syntax::ModuleSyntax) -> Vec<&syntax::ProcSyntax> {
    let mut procs = Vec::new();
    collect_proc_syntaxes_from_items(&module.items, &mut procs);
    procs
}

pub(crate) fn collect_proc_syntaxes_from_items<'a>(
    items: &'a [syntax::ItemSyntax],
    procs: &mut Vec<&'a syntax::ProcSyntax>,
) {
    for item in items {
        match item {
            syntax::ItemSyntax::Directive(_) => {}
            syntax::ItemSyntax::Proc(proc) => procs.push(proc),
            syntax::ItemSyntax::Struct(item) => {
                for member in &item.members {
                    if let syntax::StructMemberSyntax::Item(item) = member {
                        collect_proc_syntaxes_from_items(std::slice::from_ref(item), procs);
                    }
                }
            }
            syntax::ItemSyntax::Tag(_)
            | syntax::ItemSyntax::Error(_)
            | syntax::ItemSyntax::Protocol(_)
            | syntax::ItemSyntax::Const(_) => {}
        }
    }
}

pub(crate) fn collect_const_syntaxes(module: &syntax::ModuleSyntax) -> Vec<&syntax::ConstSyntax> {
    let mut consts = Vec::new();
    collect_const_syntaxes_from_items(&module.items, &mut consts);
    consts
}

pub(crate) fn collect_const_syntaxes_from_items<'a>(
    items: &'a [syntax::ItemSyntax],
    consts: &mut Vec<&'a syntax::ConstSyntax>,
) {
    for item in items {
        match item {
            syntax::ItemSyntax::Directive(_) => {}
            syntax::ItemSyntax::Const(item) => consts.push(item),
            syntax::ItemSyntax::Struct(item) => {
                for member in &item.members {
                    if let syntax::StructMemberSyntax::Item(item) = member {
                        collect_const_syntaxes_from_items(std::slice::from_ref(item), consts);
                    }
                }
            }
            syntax::ItemSyntax::Proc(_)
            | syntax::ItemSyntax::Tag(_)
            | syntax::ItemSyntax::Protocol(_)
            | syntax::ItemSyntax::Error(_) => {}
        }
    }
}

impl DeclCollector<'_> {
    fn new(module_key: &ModuleKey) -> DeclCollector<'_> {
        DeclCollector {
            module_key,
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
        match item {
            syntax::ItemSyntax::Directive(_) => {}
            syntax::ItemSyntax::Struct(item) => {
                self.collect_struct(item, parent_container_id, parent_path)
            }
            syntax::ItemSyntax::Tag(item) => {
                self.collect_tag(item, parent_container_id, parent_path)
            }
            syntax::ItemSyntax::Error(item) => {
                self.collect_error(item, parent_container_id, parent_path)
            }
            syntax::ItemSyntax::Protocol(item) => {
                self.collect_protocol(item, parent_container_id, parent_path)
            }
            syntax::ItemSyntax::Proc(item) => {
                self.collect_proc(item, parent_container_id, parent_path)
            }
            syntax::ItemSyntax::Const(item) => {
                self.collect_const(item, parent_container_id, parent_path)
            }
        }
    }

    fn collect_struct(
        &mut self,
        item: &syntax::StructSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
    ) {
        let decl_id = self.next_decl_id();
        let container_id = self.next_container_id();
        let canonical_path = parent_path.child(&item.name);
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
            .collect::<Vec<_>>();
        self.heads.push(DeclHead::Struct(StructDecl {
            decl_id,
            container_id,
            parent_container_id,
            canonical_path: canonical_path.clone(),
            name: item.name.clone(),
            kind: AggregateKind::Struct,
            definition_span: item.name_span,
            note: item.note.clone(),
            fields,
        }));

        for member in &item.members {
            if let syntax::StructMemberSyntax::Item(nested_item) = member {
                self.collect_item(nested_item, container_id, &canonical_path);
            }
        }
    }

    fn collect_tag(
        &mut self,
        item: &syntax::TagSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
    ) {
        let decl_id = self.next_decl_id();
        let container_id = self.next_container_id();
        let canonical_path = parent_path.child(&item.name);
        let fields = item
            .variants
            .iter()
            .map(|variant| FieldDecl {
                name: variant.name.clone(),
                definition_span: variant.name_span,
                mutable: false,
                ty: lower_type(&variant.ty),
            })
            .collect::<Vec<_>>();
        self.heads.push(DeclHead::Struct(StructDecl {
            decl_id,
            container_id,
            parent_container_id,
            canonical_path,
            name: item.name.clone(),
            kind: AggregateKind::Tag,
            definition_span: item.name_span,
            note: item.note.clone(),
            fields,
        }));
    }

    fn collect_error(
        &mut self,
        item: &syntax::ErrorSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
    ) {
        let decl_id = self.next_decl_id();
        let container_id = self.next_container_id();
        let canonical_path = parent_path.child(&item.name);
        let fields = item
            .variants
            .iter()
            .map(|variant| FieldDecl {
                name: variant.name.clone(),
                definition_span: variant.span,
                mutable: false,
                ty: Type::Unit,
            })
            .collect::<Vec<_>>();
        self.heads.push(DeclHead::Struct(StructDecl {
            decl_id,
            container_id,
            parent_container_id,
            canonical_path,
            name: item.name.clone(),
            kind: AggregateKind::Tag,
            definition_span: item.name_span,
            note: item.note.clone(),
            fields,
        }));
    }

    fn collect_protocol(
        &mut self,
        item: &syntax::ProtocolSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
    ) {
        let decl_id = self.next_decl_id();
        let container_id = self.next_container_id();
        let canonical_path = parent_path.child(&item.name);
        let methods = item
            .methods
            .iter()
            .map(|method| {
                let method_decl_id = self.next_decl_id();
                ProcHead {
                    decl_id: method_decl_id,
                    container_id,
                    canonical_path: canonical_path.child(&method.name),
                    name: method.name.clone(),
                    definition_span: method.name_span,
                    note: method.note.clone(),
                    comptime: method.comptime,
                    params: method
                        .params
                        .iter()
                        .map(|param| {
                            let ty = lower_type(&param.ty);
                            ProcParam {
                                mode: classify_param_mode(method.comptime, &ty),
                                binding: Binding {
                                    name: param.name.clone(),
                                    definition_span: param.name_span,
                                    note: None,
                                    ty,
                                    reassignable: param.mutable,
                                    mutable: param.mutable,
                                },
                                constraints: protocol_constraints_from_type(&param.ty),
                            }
                        })
                        .collect(),
                    return_type: method
                        .return_type
                        .as_ref()
                        .map(lower_type)
                        .unwrap_or(Type::Unit),
                }
            })
            .collect();
        self.heads.push(DeclHead::Protocol(ProtocolDecl {
            decl_id,
            container_id,
            parent_container_id,
            canonical_path,
            name: item.name.clone(),
            definition_span: item.name_span,
            note: item.note.clone(),
            methods,
        }));
    }

    fn collect_proc(
        &mut self,
        item: &syntax::ProcSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
    ) {
        let decl_id = self.next_decl_id();
        self.heads.push(DeclHead::Proc(ProcHead {
            decl_id,
            container_id: parent_container_id,
            canonical_path: parent_path.child(&item.name),
            name: item.name.clone(),
            definition_span: item.name_span,
            note: item.note.clone(),
            comptime: item.comptime,
            params: item
                .params
                .iter()
                .map(|param| {
                    let ty = lower_type(&param.ty);
                    ProcParam {
                        mode: classify_param_mode(item.comptime, &ty),
                        binding: Binding {
                            name: param.name.clone(),
                            definition_span: param.name_span,
                            note: None,
                            ty,
                            reassignable: param.mutable,
                            mutable: param.mutable,
                        },
                        constraints: protocol_constraints_from_type(&param.ty),
                    }
                })
                .collect(),
            return_type: item
                .return_type
                .as_ref()
                .map(lower_type)
                .unwrap_or(Type::Unit),
        }));
    }

    fn collect_const(
        &mut self,
        item: &syntax::ConstSyntax,
        parent_container_id: ContainerId,
        parent_path: &CanonicalPath,
    ) {
        let decl_id = self.next_decl_id();
        self.heads.push(DeclHead::Const(ConstHead {
            decl_id,
            container_id: parent_container_id,
            canonical_path: parent_path.child(&item.name),
            name: item.name.clone(),
            definition_span: item.name_span,
            note: item.note.clone(),
        }));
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
    container_parents: HashMap<ContainerId, Option<ContainerId>>,
    container_aggregates: HashMap<ContainerId, HashMap<String, AggregateType>>,
    protocols: HashMap<String, DeclId>,
}

impl AggregateResolver {
    fn from_heads<'a>(heads: impl IntoIterator<Item = &'a DeclHead>) -> Self {
        let mut container_parents = HashMap::from([(ContainerId(0), None)]);
        let mut container_aggregates: HashMap<ContainerId, HashMap<String, AggregateType>> =
            HashMap::new();
        let mut protocols = HashMap::new();

        for head in heads {
            match head {
                DeclHead::Struct(item) => {
                    container_parents.insert(item.container_id, Some(item.parent_container_id));
                    container_aggregates
                        .entry(item.parent_container_id)
                        .or_default()
                        .insert(
                            item.name.clone(),
                            AggregateType {
                                decl_id: item.decl_id,
                                module_key: Some(item.canonical_path.module.clone()),
                                name: item.name.clone(),
                            },
                        );
                }
                DeclHead::Protocol(item) => {
                    container_parents.insert(item.container_id, Some(item.parent_container_id));
                    protocols.insert(item.name.clone(), item.decl_id);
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

    fn resolve(&self, container_id: ContainerId, name: &str) -> Option<AggregateType> {
        let mut current = Some(container_id);
        while let Some(scope) = current {
            if let Some(aggregate) = self
                .container_aggregates
                .get(&scope)
                .and_then(|aggregates| aggregates.get(name))
            {
                return Some(aggregate.clone());
            }
            current = self.container_parents.get(&scope).copied().flatten();
        }
        None
    }
}

fn normalize_decl_head(head: &mut DeclHead, resolver: &AggregateResolver) {
    match head {
        DeclHead::Struct(item) => {
            for field in &mut item.fields {
                normalize_type(&mut field.ty, item.container_id, resolver);
            }
        }
        DeclHead::Protocol(item) => {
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
            for param in &mut item.params {
                normalize_type(&mut param.binding.ty, item.container_id, resolver);
                param.mode = classify_param_mode(item.comptime, &param.binding.ty);
                normalize_protocol_constraints(&mut param.constraints, resolver);
            }
            normalize_type(&mut item.return_type, item.container_id, resolver);
        }
    }
}

fn protocol_constraints_from_type(ty: &syntax::TypeSyntax) -> Vec<ProtocolConstraint> {
    let syntax::TypeSyntax::BuiltinCall { builtin, args, .. } = ty else {
        return Vec::new();
    };
    if builtin.name != "conforms" {
        return Vec::new();
    }
    args.iter()
        .filter_map(|arg| {
            let syntax::ExprSyntax::Type(protocol) = arg else {
                return None;
            };
            let (protocol_name, protocol_span) = match protocol {
                syntax::TypeSyntax::Named { name, span } => (name.clone(), *span),
                syntax::TypeSyntax::Path { segments, span } => (
                    segments
                        .iter()
                        .map(|segment| segment.name.as_str())
                        .collect::<Vec<_>>()
                        .join("."),
                    *span,
                ),
                _ => return None,
            };
            Some(ProtocolConstraint {
                protocol_name,
                protocol_span,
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
        constraint.protocol_decl_id = resolver.protocols.get(&constraint.protocol_name).copied();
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
        Type::Aggregate(aggregate) if !aggregate.is_resolved() => {
            if let Some(resolved) = resolver.resolve(container_id, &aggregate.name) {
                *aggregate = resolved;
            }
        }
        _ => {}
    }
}
