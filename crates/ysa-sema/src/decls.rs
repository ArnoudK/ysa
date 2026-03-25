use ysa_syntax as syntax;

use crate::{typecheck::lower_type, *};

struct DeclCollector<'a> {
    module_key: &'a ModuleKey,
    heads: Vec<DeclHead>,
    next_decl_id: u32,
    next_container_id: u32,
}

pub fn collect_decl_heads(module: &syntax::ModuleSyntax, module_key: &ModuleKey) -> Vec<DeclHead> {
    DeclCollector::new(module_key).collect_module(module)
}

pub fn collect_decl_table<'a>(heads: impl IntoIterator<Item = &'a DeclHead>) -> DeclTable {
    heads
        .into_iter()
        .map(|head| match head {
            DeclHead::Struct(item) => (
                item.name.clone(),
                DeclInfo {
                    decl_id: item.decl_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: Type::Struct(item.name.clone()),
                },
            ),
            DeclHead::Proc(item) => (
                item.name.clone(),
                DeclInfo {
                    decl_id: item.decl_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: Type::Unknown,
                },
            ),
        })
        .collect()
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
                    kind: ContainerKind::Struct,
                    name: Some(item.name.clone()),
                    decl_id: Some(item.decl_id),
                    parent_container_id: Some(item.parent_container_id),
                    canonical_path: item.canonical_path.clone(),
                    members: Vec::new(),
                });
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
            Type::Type => ParamMode::Comptime,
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
            syntax::ItemSyntax::Proc(proc) => procs.push(proc),
            syntax::ItemSyntax::Struct(item) => {
                for member in &item.members {
                    if let syntax::StructMemberSyntax::Item(item) = member {
                        collect_proc_syntaxes_from_items(std::slice::from_ref(item), procs);
                    }
                }
            }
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
            syntax::ItemSyntax::Struct(item) => {
                self.collect_struct(item, parent_container_id, parent_path)
            }
            syntax::ItemSyntax::Proc(item) => {
                self.collect_proc(item, parent_container_id, parent_path)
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
                            mutable: param.mutable,
                        },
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
