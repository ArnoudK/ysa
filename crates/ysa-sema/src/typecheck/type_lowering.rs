use super::type_paths::{
    display_name_segments, expr_type_path_segments, lower_qualified_type_path,
    resolve_proc_canonical_path_from_segments, resolve_type_aliases, resolve_type_call_alias,
    resolve_type_call_display,
};
use super::{
    AggregateType, Arc, CanonicalPath, ContainerId, DeclHead, DeclTable, ExprAnalysisCtx, HashSet,
    ModuleKey, ModuleRegistry, ProcTypeParam, ScopeStack, Span, Type, Value, current_module_key,
    lower_type, resolve_type_in_heads, syntax,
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
        locals: None,
    }
    .lower(ty)
}

/// Lowers a type written in a procedure body, where a local constant whose
/// value is a type (`T :: i32`) names that type.
pub(super) fn lower_type_in_body(
    ty: &syntax::TypeSyntax,
    ctx: &ExprAnalysisCtx<'_>,
    env: &ScopeStack,
) -> Type {
    TypeScopeLowerer::in_body(ctx, env).lower(ty)
}

/// The first name in `ty`, written in a procedure body, that names no type
/// visible there, with the span of that name.
pub(super) fn unknown_type_name_in_body<'t>(
    ty: &'t syntax::TypeSyntax,
    ctx: &ExprAnalysisCtx<'_>,
    env: &ScopeStack,
) -> Option<(&'t str, Span)> {
    TypeScopeLowerer::in_body(ctx, env).unknown_name(ty)
}

/// The first name in `ty`, written in `container_id` of `local_module` where
/// `locals` are visible, that names no type visible there, with the span of
/// that name.
pub(super) fn unknown_type_name_in_scope<'t>(
    ty: &'t syntax::TypeSyntax,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
    locals: &ScopeStack,
) -> Option<(&'t str, Span)> {
    TypeScopeLowerer {
        container_id,
        heads,
        decl_table,
        local_module,
        module_registry,
        locals: Some(locals),
    }
    .unknown_name(ty)
}

/// Lowers a type argument written in a procedure body, such as the `T` of
/// `@sizeOf(T)`; see [`lower_type_in_body`].
pub(super) fn lower_type_expr_argument_in_body(
    expr: &syntax::ExprSyntax,
    ctx: &ExprAnalysisCtx<'_>,
    env: &ScopeStack,
) -> Option<Type> {
    TypeScopeLowerer::in_body(ctx, env).lower_expr_argument(expr)
}

#[derive(Clone, Copy)]
struct TypeScopeLowerer<'a> {
    container_id: ContainerId,
    heads: &'a [DeclHead],
    decl_table: &'a DeclTable,
    local_module: &'a ModuleKey,
    module_registry: &'a ModuleRegistry,
    /// The bindings of the procedure body being analyzed, if any.
    locals: Option<&'a ScopeStack>,
}

impl<'a> TypeScopeLowerer<'a> {
    fn in_body(ctx: &ExprAnalysisCtx<'a>, env: &'a ScopeStack) -> Self {
        Self {
            container_id: ctx.current_container_id,
            heads: ctx.heads,
            decl_table: ctx.decl_table,
            local_module: ctx.local_module,
            module_registry: ctx.module_registry,
            locals: Some(env),
        }
    }

    fn lower(self, ty: &syntax::TypeSyntax) -> Type {
        match ty {
            syntax::TypeSyntax::Invalid { .. } => Type::Unknown,
            syntax::TypeSyntax::Builtin { .. } | syntax::TypeSyntax::Resolved { .. } => {
                lower_type(ty)
            }
            syntax::TypeSyntax::Named { name, .. } => self
                .local_type(name)
                .unwrap_or_else(|| self.lower_named(ty)),
            syntax::TypeSyntax::Call { callee, args, .. } => self.lower_call(callee, args),
            syntax::TypeSyntax::BuiltinCall { builtin, args, .. } => {
                self.lower_builtin(&builtin.kind, args)
            }
            syntax::TypeSyntax::Path { segments, .. } => lower_qualified_type_path(
                segments,
                self.container_id,
                self.decl_table,
                self.local_module,
                self.module_registry,
            ),
            syntax::TypeSyntax::Slice {
                element,
                zero_terminated,
                mutable,
                ..
            } => self.lower_sequence(element, *zero_terminated, *mutable, false),
            syntax::TypeSyntax::UnknownArray {
                element,
                zero_terminated,
                mutable,
                ..
            } => self.lower_sequence(element, *zero_terminated, *mutable, true),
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
                pointee, mutable, ..
            } => self.lower_pointer(pointee, *mutable),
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

    fn unknown_name(self, ty: &syntax::TypeSyntax) -> Option<(&str, Span)> {
        match ty {
            syntax::TypeSyntax::Named { name, span } => {
                (!self.names_type(name, ty)).then_some((name.as_str(), *span))
            }
            syntax::TypeSyntax::Slice { element, .. }
            | syntax::TypeSyntax::UnknownArray { element, .. }
            | syntax::TypeSyntax::FixedArray { element, .. } => self.unknown_name(element),
            syntax::TypeSyntax::Option { inner, .. } => self.unknown_name(inner),
            syntax::TypeSyntax::ErrorUnion { error, payload, .. } => self
                .unknown_name(error)
                .or_else(|| self.unknown_name(payload)),
            syntax::TypeSyntax::Pointer { pointee, .. } => self.unknown_name(pointee),
            syntax::TypeSyntax::Proc {
                params,
                return_type,
                ..
            } => params
                .iter()
                .find_map(|param| self.unknown_name(&param.ty))
                .or_else(|| return_type.as_deref().and_then(|ty| self.unknown_name(ty))),
            syntax::TypeSyntax::Resolved { .. }
            | syntax::TypeSyntax::Invalid { .. }
            | syntax::TypeSyntax::Builtin { .. }
            | syntax::TypeSyntax::Path { .. }
            | syntax::TypeSyntax::Call { .. }
            | syntax::TypeSyntax::BuiltinCall { .. } => None,
        }
    }

    /// Whether the single name `name`, written as `ty`, names a type here.
    fn names_type(self, name: &str, ty: &syntax::TypeSyntax) -> bool {
        syntax::BuiltinTypeSyntax::from_name(name).is_some()
            || self.locals.is_some_and(|locals| locals.get(name).is_some())
            || self
                .decl_table
                .resolve_in_scope(self.container_id, name)
                .is_some()
            || !matches!(self.lower_named(ty), Type::Aggregate(aggregate) if !aggregate.is_resolved())
    }

    /// The type a local constant such as `T :: i32` names.
    fn local_type(self, name: &str) -> Option<Type> {
        match self.locals?.get(name)?.const_value.as_ref()? {
            Value::Type(ty) => Some(ty.clone()),
            _ => None,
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
        zero_terminated: bool,
        mutable: bool,
        unknown_length: bool,
    ) -> Type {
        if unknown_length {
            Type::UnknownArray {
                element: Arc::new(self.lower(element)),
                zero_terminated,
                mutable,
            }
        } else {
            Type::Slice {
                element: Arc::new(self.lower(element)),
                zero_terminated,
                mutable,
            }
        }
    }

    fn lower_pointer(self, pointee: &syntax::TypeSyntax, mutable: bool) -> Type {
        Type::Pointer {
            pointee: Arc::new(self.lower(pointee)),
            mutable,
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

pub(super) fn lower_type_expr_argument_with_module(
    expr: &syntax::ExprSyntax,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Option<Type> {
    TypeScopeLowerer {
        container_id,
        heads,
        decl_table,
        local_module,
        module_registry,
        locals: None,
    }
    .lower_expr_argument(expr)
}

impl TypeScopeLowerer<'_> {
    fn lower_expr_argument(self, expr: &syntax::ExprSyntax) -> Option<Type> {
        match expr {
            syntax::ExprSyntax::Name(name) => Some(self.lower(&syntax::TypeSyntax::Named {
                name: name.name.clone(),
                span: name.span,
            })),
            syntax::ExprSyntax::Field(_, _) => expr_type_path_segments(expr).map(|segments| {
                lower_qualified_type_path(
                    &segments,
                    self.container_id,
                    self.decl_table,
                    self.local_module,
                    self.module_registry,
                )
            }),
            syntax::ExprSyntax::Call(callee, args, _) => match callee.as_ref() {
                syntax::ExprSyntax::Builtin(builtin)
                    if builtin.kind == syntax::BuiltinKind::This && args.is_empty() =>
                {
                    self.this_type().or_else(|| {
                        (self.container_id == ContainerId(0))
                            .then(|| Type::Module(CanonicalPath::new(self.local_module.clone())))
                    })
                }
                _ => {
                    let callee_segments = expr_type_path_segments(callee)?;
                    Some(self.lower_call(&callee_segments, args))
                }
            },
            syntax::ExprSyntax::Type(ty) => Some(self.lower(ty)),
            _ => None,
        }
    }

    /// The struct whose body contains this scope, for `@This()`.
    fn this_type(self) -> Option<Type> {
        self.heads.iter().find_map(|head| match head {
            DeclHead::Struct(item) if item.container_id == self.container_id => {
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
    }

    fn lower_builtin(self, kind: &syntax::BuiltinKind, args: &[syntax::ExprSyntax]) -> Type {
        match kind {
            syntax::BuiltinKind::Conforms => Type::Type,
            syntax::BuiltinKind::Protocol if args.len() == 1 => resolve_protocol_type_argument(
                &args[0],
                self.container_id,
                self.heads,
                self.decl_table,
                self.module_registry,
            )
            .map_or(Type::Unknown, Type::DynamicProtocol),
            syntax::BuiltinKind::Atomic if args.len() == 1 => self
                .lower_expr_argument(&args[0])
                .map_or(Type::Unknown, |ty| Type::Atomic(Arc::new(ty))),
            syntax::BuiltinKind::This if args.is_empty() => {
                self.this_type().unwrap_or(Type::Unknown)
            }
            _ => Type::Unknown,
        }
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
