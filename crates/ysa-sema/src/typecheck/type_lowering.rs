use super::type_paths::{
    display_name_segments, expr_type_path_segments, lower_qualified_type_path,
    resolve_proc_canonical_path_from_segments, resolve_type_aliases, resolve_type_call_alias,
    resolve_type_call_display,
};
use super::{
    AggregateType, AllocatorKind, Arc, CanonicalPath, ContainerId, DeclHead, DeclTable, HashSet,
    ModuleKey, ModuleRegistry, ProcTypeParam, Type, Value, allocator_kind_for_member,
    current_module_key, lower_type, resolve_type_in_heads, syntax,
};

pub(super) fn resolve_type_in_scope(
    ty: &mut Type,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) {
    let local_module = current_module_key(heads);
    resolve_type_in_scope_with_module(
        ty,
        container_id,
        heads,
        decl_table,
        &local_module,
        module_registry,
    );
}

pub(super) fn resolve_type_in_scope_with_module(
    ty: &mut Type,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) {
    resolve_type_in_heads(ty, container_id, heads);
    let mut visiting = HashSet::new();
    resolve_type_aliases(
        ty,
        container_id,
        decl_table,
        local_module,
        module_registry,
        &mut visiting,
    );
}

pub(super) fn lower_type_in_scope(
    ty: &syntax::TypeSyntax,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> Type {
    let local_module = current_module_key(heads);
    lower_type_in_scope_with_module(
        ty,
        container_id,
        heads,
        decl_table,
        &local_module,
        module_registry,
    )
}

pub(super) fn lower_type_in_scope_with_module(
    ty: &syntax::TypeSyntax,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Type {
    TypeScopeLowerer {
        container_id,
        heads,
        decl_table,
        local_module,
        module_registry,
    }
    .lower(ty)
}

#[derive(Clone, Copy)]
struct TypeScopeLowerer<'a> {
    container_id: ContainerId,
    heads: &'a [DeclHead],
    decl_table: &'a DeclTable,
    local_module: &'a ModuleKey,
    module_registry: &'a ModuleRegistry,
}

impl TypeScopeLowerer<'_> {
    fn lower(self, ty: &syntax::TypeSyntax) -> Type {
        match ty {
            syntax::TypeSyntax::Invalid { .. } => Type::Unknown,
            syntax::TypeSyntax::Builtin { .. } | syntax::TypeSyntax::Resolved { .. } => {
                lower_type(ty)
            }
            syntax::TypeSyntax::Named { .. } => self.lower_named(ty),
            syntax::TypeSyntax::Call { callee, args, .. } => self.lower_call(callee, args),
            syntax::TypeSyntax::BuiltinCall { builtin, args, .. } => lower_builtin_type_in_scope(
                &builtin.kind,
                args,
                self.container_id,
                self.heads,
                self.decl_table,
                self.module_registry,
            ),
            syntax::TypeSyntax::Path { segments, .. } => lower_qualified_type_path(
                segments,
                self.container_id,
                self.decl_table,
                self.local_module,
                self.module_registry,
            ),
            syntax::TypeSyntax::Slice {
                element,
                allocator,
                zero_terminated,
                mutable,
                ..
            } => self.lower_sequence(
                element,
                allocator.as_deref(),
                *zero_terminated,
                *mutable,
                false,
            ),
            syntax::TypeSyntax::UnknownArray {
                element,
                allocator,
                zero_terminated,
                mutable,
                ..
            } => self.lower_sequence(
                element,
                allocator.as_deref(),
                *zero_terminated,
                *mutable,
                true,
            ),
            syntax::TypeSyntax::FixedArray { element, len, .. } => Type::FixedArray {
                element: Arc::new(self.lower(element)),
                len: *len,
            },
            syntax::TypeSyntax::Option { inner, .. } => Type::Option(Arc::new(self.lower(inner))),
            syntax::TypeSyntax::ErrorUnion { error, payload, .. } => Type::ErrorUnion {
                error: Arc::new(self.lower(error)),
                payload: Arc::new(self.lower(payload)),
            },
            syntax::TypeSyntax::Pointer {
                pointee,
                mutable,
                allocator,
                ..
            } => self.lower_pointer(pointee, allocator.as_deref(), *mutable),
            syntax::TypeSyntax::Proc {
                params,
                return_type,
                ..
            } => Type::Proc {
                params: params
                    .iter()
                    .map(|param| ProcTypeParam {
                        name: param.name.clone(),
                        ty: self.lower(&param.ty),
                    })
                    .collect(),
                return_type: Arc::new(
                    return_type
                        .as_deref()
                        .map_or(Type::Unit, |ty| self.lower(ty)),
                ),
            },
        }
    }

    fn lower_named(self, ty: &syntax::TypeSyntax) -> Type {
        let mut lowered = lower_type(ty);
        self.resolve(&mut lowered);
        lowered
    }

    fn lower_call(self, callee: &[syntax::NameExprSyntax], args: &[syntax::ExprSyntax]) -> Type {
        let display = resolve_type_call_display(
            callee,
            args,
            self.container_id,
            self.decl_table,
            self.local_module,
            self.module_registry,
        );
        if let Some(resolved) = resolve_type_call_alias(
            &display,
            self.container_id,
            self.decl_table,
            self.local_module,
            self.module_registry,
        ) {
            return resolved;
        }
        let mut lowered = Type::Aggregate(AggregateType::unresolved(display));
        self.resolve(&mut lowered);
        lowered
    }

    fn lower_sequence(
        self,
        element: &syntax::TypeSyntax,
        allocator: Option<&syntax::ExprSyntax>,
        zero_terminated: bool,
        mutable: bool,
        unknown_length: bool,
    ) -> Type {
        let allocator = lower_allocator_annotation(allocator, self.container_id, self.decl_table);
        let gc_managed = matches!(allocator, Some(AllocatorKind::Gc));
        if unknown_length {
            Type::UnknownArray {
                element: Arc::new(self.lower(element)),
                zero_terminated,
                mutable,
                gc_managed,
                allocator,
            }
        } else {
            Type::Slice {
                element: Arc::new(self.lower(element)),
                zero_terminated,
                mutable,
                gc_managed,
                allocator,
            }
        }
    }

    fn lower_pointer(
        self,
        pointee: &syntax::TypeSyntax,
        allocator: Option<&syntax::ExprSyntax>,
        mutable: bool,
    ) -> Type {
        let allocator = lower_allocator_annotation(allocator, self.container_id, self.decl_table);
        Type::Pointer {
            pointee: Arc::new(self.lower(pointee)),
            mutable,
            gc_managed: matches!(allocator, Some(AllocatorKind::Gc)),
            allocator,
        }
    }

    fn resolve(self, ty: &mut Type) {
        resolve_type_in_scope_with_module(
            ty,
            self.container_id,
            self.heads,
            self.decl_table,
            self.local_module,
            self.module_registry,
        );
    }
}

pub(super) fn lower_type_expr_argument(
    expr: &syntax::ExprSyntax,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> Option<Type> {
    let local_module = current_module_key(heads);
    lower_type_expr_argument_with_module(
        expr,
        container_id,
        heads,
        decl_table,
        &local_module,
        module_registry,
    )
}

pub(super) fn lower_type_expr_argument_with_module(
    expr: &syntax::ExprSyntax,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Option<Type> {
    match expr {
        syntax::ExprSyntax::Name(name) => Some(lower_type_in_scope_with_module(
            &syntax::TypeSyntax::Named {
                name: name.name.clone(),
                span: name.span,
            },
            container_id,
            heads,
            decl_table,
            local_module,
            module_registry,
        )),
        syntax::ExprSyntax::Field(_, _) => expr_type_path_segments(expr).map(|segments| {
            lower_qualified_type_path(
                &segments,
                container_id,
                decl_table,
                local_module,
                module_registry,
            )
        }),
        syntax::ExprSyntax::Call(callee, args, _) => match callee.as_ref() {
            syntax::ExprSyntax::Builtin(builtin)
                if builtin.kind == syntax::BuiltinKind::This && args.is_empty() =>
            {
                heads
                    .iter()
                    .find_map(|head| match head {
                        DeclHead::Struct(item) if item.container_id == container_id => {
                            Some(Type::Aggregate(AggregateType {
                                decl_id: item.decl_id,
                                module_key: Some(item.canonical_path.module.clone()),
                                generated_identity: item.generated_identity.clone(),
                                name: item.name.clone().into(),
                            }))
                        }
                        _ => None,
                    })
                    .or_else(|| {
                        (container_id == ContainerId(0))
                            .then(|| Type::Module(CanonicalPath::new(local_module.clone())))
                    })
            }
            _ => {
                let callee_segments = expr_type_path_segments(callee)?;
                let display = resolve_type_call_display(
                    &callee_segments,
                    args,
                    container_id,
                    decl_table,
                    local_module,
                    module_registry,
                );
                if let Some(resolved) = resolve_type_call_alias(
                    &display,
                    container_id,
                    decl_table,
                    local_module,
                    module_registry,
                ) {
                    return Some(resolved);
                }
                let mut lowered = Type::Aggregate(AggregateType::unresolved(display));
                resolve_type_in_scope_with_module(
                    &mut lowered,
                    container_id,
                    heads,
                    decl_table,
                    local_module,
                    module_registry,
                );
                Some(lowered)
            }
        },
        syntax::ExprSyntax::Type(ty) => Some(lower_type_in_scope_with_module(
            ty,
            container_id,
            heads,
            decl_table,
            local_module,
            module_registry,
        )),
        _ => None,
    }
}

pub(super) fn lower_builtin_type_syntax(
    kind: &syntax::BuiltinKind,
    args: &[syntax::ExprSyntax],
) -> Type {
    match kind {
        syntax::BuiltinKind::Conforms => Type::Type,
        syntax::BuiltinKind::Protocol if args.len() == 1 => {
            let name = expr_type_path_segments(&args[0]).map_or_else(
                || "_".to_string(),
                |segments| display_name_segments(&segments),
            );
            Type::DynamicProtocol(AggregateType::unresolved(name))
        }
        syntax::BuiltinKind::Atomic => args
            .first()
            .and_then(|arg| match arg {
                syntax::ExprSyntax::Type(ty) if args.len() == 1 => {
                    Some(Type::Atomic(Arc::new(lower_type(ty))))
                }
                _ => None,
            })
            .unwrap_or(Type::Unknown),
        _ => Type::Unknown,
    }
}

fn lower_builtin_type_in_scope(
    kind: &syntax::BuiltinKind,
    args: &[syntax::ExprSyntax],
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> Type {
    match kind {
        syntax::BuiltinKind::Conforms => Type::Type,
        syntax::BuiltinKind::Protocol if args.len() == 1 => resolve_protocol_type_argument(
            &args[0],
            container_id,
            heads,
            decl_table,
            module_registry,
        )
        .map_or(Type::Unknown, Type::DynamicProtocol),
        syntax::BuiltinKind::Atomic if args.len() == 1 => lower_type_expr_argument_with_module(
            &args[0],
            container_id,
            heads,
            decl_table,
            &current_module_key(heads),
            module_registry,
        )
        .map_or(Type::Unknown, |ty| Type::Atomic(Arc::new(ty))),
        syntax::BuiltinKind::This if args.is_empty() => heads
            .iter()
            .find_map(|head| match head {
                DeclHead::Struct(item) if item.container_id == container_id => {
                    Some(Type::Aggregate(AggregateType {
                        decl_id: item.decl_id,
                        module_key: Some(item.canonical_path.module.clone()),
                        generated_identity: item.generated_identity.clone(),
                        name: item.name.clone().into(),
                    }))
                }
                DeclHead::Struct(_)
                | DeclHead::Protocol(_)
                | DeclHead::Const(_)
                | DeclHead::Proc(_) => None,
            })
            .unwrap_or(Type::Unknown),
        _ => Type::Unknown,
    }
}

fn resolve_protocol_type_argument(
    arg: &syntax::ExprSyntax,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> Option<AggregateType> {
    let segments = expr_type_path_segments(arg)?;
    let local_module = current_module_key(heads);
    let path = resolve_proc_canonical_path_from_segments(
        &segments,
        container_id,
        decl_table,
        &local_module,
        module_registry,
    )?;
    if path.module == local_module {
        return heads.iter().find_map(|head| match head {
            DeclHead::Protocol(protocol) if protocol.canonical_path == path => {
                Some(AggregateType {
                    decl_id: protocol.decl_id,
                    module_key: Some(protocol.canonical_path.module.clone()),
                    generated_identity: None,
                    name: protocol.name.clone().into(),
                })
            }
            _ => None,
        });
    }
    let module = module_registry.get_by_module_key(&path.module)?;
    let decl = module
        .decls
        .iter()
        .find(|decl| decl.canonical_path == path)?;
    let protocol = module.protocol_heads.get(decl.decl_id)?;
    Some(AggregateType {
        decl_id: protocol.decl_id,
        module_key: Some(protocol.canonical_path.module.clone()),
        generated_identity: None,
        name: protocol.name.clone().into(),
    })
}

pub(super) fn allocator_kind_from_type_expr(
    expr: Option<&syntax::ExprSyntax>,
) -> Option<AllocatorKind> {
    match expr? {
        syntax::ExprSyntax::InferredMember(name) => allocator_kind_for_member(&name.name),
        _ => None,
    }
}

fn lower_allocator_annotation(
    expr: Option<&syntax::ExprSyntax>,
    container_id: ContainerId,
    decl_table: &DeclTable,
) -> Option<AllocatorKind> {
    allocator_kind_from_type_expr_in_scope(expr, container_id, decl_table)
}

fn allocator_kind_from_type_expr_in_scope(
    expr: Option<&syntax::ExprSyntax>,
    container_id: ContainerId,
    decl_table: &DeclTable,
) -> Option<AllocatorKind> {
    match expr? {
        syntax::ExprSyntax::InferredMember(name) => allocator_kind_for_member(&name.name),
        syntax::ExprSyntax::Name(name) => decl_table
            .resolve_in_scope(container_id, &name.name)
            .and_then(|decl| decl.const_value.as_ref())
            .and_then(|value| match value {
                Value::Allocator(allocator) => Some(*allocator),
                _ => None,
            }),
        _ => None,
    }
}
