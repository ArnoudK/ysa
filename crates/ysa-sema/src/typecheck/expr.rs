use super::*;

impl Analyzer {
    pub(super) fn analyze_expr(
        &mut self,
        expr: &syntax::ExprSyntax,
        struct_table: &StructTable,
        decl_table: &DeclTable,
        heads: &[&DeclHead],
        module_registry: &ModuleRegistry,
        current_container_id: ContainerId,
        current_proc_decl_id: DeclId,
        env: &ScopeStack,
    ) -> Expr {
        let expr_id = self.alloc_expr_id();
        let expr = match expr {
            syntax::ExprSyntax::Int(value, span) => Expr {
                expr_id,
                span: *span,
                kind: ExprKind::Int(*value),
                ty: Type::ConstInt,
                const_value: Some(Value::Int(*value)),
                resolved_to: None,
            },
            syntax::ExprSyntax::Float(bits, span) => Expr {
                expr_id,
                span: *span,
                kind: ExprKind::Float(*bits),
                ty: Type::ConstFloat,
                const_value: Some(Value::Float(*bits)),
                resolved_to: None,
            },
            syntax::ExprSyntax::Bool(value, span) => Expr {
                expr_id,
                span: *span,
                kind: ExprKind::Bool(*value),
                ty: Type::Bool,
                const_value: Some(Value::Bool(*value)),
                resolved_to: None,
            },
            syntax::ExprSyntax::String(value, span) => Expr {
                expr_id,
                span: *span,
                kind: ExprKind::String(value.clone()),
                ty: Type::String,
                const_value: Some(Value::String(value.clone())),
                resolved_to: None,
            },
            syntax::ExprSyntax::StructType(members, span) => Expr {
                expr_id,
                span: *span,
                kind: ExprKind::StructTypeLiteral(
                    members
                        .iter()
                        .filter_map(|member| match member {
                            syntax::StructMemberSyntax::Field(field) => Some({
                                let ty = lower_type_in_scope(
                                    &field.ty,
                                    current_container_id,
                                    heads,
                                    decl_table,
                                    module_registry,
                                );
                                FieldDecl {
                                    name: field.name.clone(),
                                    definition_span: field.name_span,
                                    mutable: field.mutable,
                                    ty,
                                }
                            }),
                            syntax::StructMemberSyntax::Item(_) => None,
                        })
                        .collect(),
                ),
                ty: Type::Type,
                const_value: None,
                resolved_to: None,
            },
            syntax::ExprSyntax::StructValue(ty, fields, span) => {
                let struct_ty = lower_type_in_scope(
                    ty,
                    current_container_id,
                    heads,
                    decl_table,
                    module_registry,
                );
                let struct_display = struct_ty.display();
                let struct_info = match &struct_ty {
                    Type::Aggregate(aggregate) => struct_table.get_aggregate(aggregate).cloned(),
                    Type::Unknown => None,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "struct value literals require a struct type, got `{}`",
                                other.display()
                            ),
                            Some(*span),
                        ));
                        None
                    }
                };
                if let Type::Aggregate(aggregate) = &struct_ty
                    && struct_info.is_none()
                {
                    self.diagnostics.push(Diagnostic::error(
                        format!("unknown struct type `{}`", aggregate.name),
                        Some(*span),
                    ));
                }
                if matches!(
                    struct_info.as_ref().map(|info| info.kind),
                    Some(AggregateKind::Tag)
                ) {
                    self.diagnostics.push(Diagnostic::error(
                        "tag value construction requires `Type.variant{value}`, not a struct literal",
                        Some(*span),
                    ));
                }

                let mut seen_fields = HashSet::new();
                let mut analyzed_fields = Vec::new();
                for field in fields {
                    let value = self.analyze_expr(
                        &field.value,
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        current_container_id,
                        current_proc_decl_id,
                        env,
                    );
                    let value = match struct_info
                        .as_ref()
                        .and_then(|info| info.fields.get(&field.name))
                    {
                        Some(expected_field) => {
                            self.contextualize_expr_type(value, &expected_field.ty)
                        }
                        None => value,
                    };
                    if !seen_fields.insert(field.name.clone()) {
                        self.diagnostics.push(Diagnostic::error(
                            format!("duplicate field `{}` in struct value literal", field.name),
                            Some(field.name_span),
                        ));
                    }
                    if let Some(info) = &struct_info {
                        match info.fields.get(&field.name) {
                            Some(expected_field)
                                if value.ty != Type::Unknown
                                    && !types_compatible_with_value(
                                        &expected_field.ty,
                                        &value.ty,
                                        value.const_value.as_ref(),
                                    ) =>
                            {
                                self.diagnostics.push(Diagnostic::error(
                                    format!(
                                        "field `{}` expects `{}` but got `{}`",
                                        field.name,
                                        expected_field.ty.display(),
                                        value.ty.display()
                                    ),
                                    Some(field.name_span),
                                ));
                            }
                            None => self.diagnostics.push(Diagnostic::error(
                                format!(
                                    "struct `{}` has no field `{}`",
                                    struct_display, field.name
                                ),
                                Some(field.name_span),
                            )),
                            _ => {}
                        }
                    }
                    analyzed_fields.push(FieldValueExpr {
                        name: field.name.clone(),
                        definition_span: field.name_span,
                        value,
                    });
                }
                if let Some(info) = &struct_info {
                    for field_name in info.fields.keys() {
                        if !seen_fields.contains(field_name) {
                            self.diagnostics.push(Diagnostic::error(
                                format!(
                                    "struct value literal for `{}` is missing field `{}`",
                                    struct_display, field_name
                                ),
                                Some(*span),
                            ));
                        }
                    }
                }
                let const_value = analyzed_fields
                    .iter()
                    .map(|field| {
                        field
                            .value
                            .const_value
                            .clone()
                            .map(|value| (field.name.clone(), value))
                    })
                    .collect::<Option<Vec<_>>>()
                    .map(Value::Struct);
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::StructValueLiteral(analyzed_fields),
                    ty: struct_ty,
                    const_value,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Neg(expr, span) => {
                let inner = self.analyze_expr(
                    expr,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let (ty, const_value) = match inner.const_value {
                    Some(Value::Int(value)) => (Type::ConstInt, Some(Value::Int(-value))),
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "unary `-` currently requires an integer constant operand",
                            Some(*span),
                        ));
                        (Type::Unknown, None)
                    }
                };
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Int(match const_value {
                        Some(Value::Int(value)) => value,
                        _ => 0,
                    }),
                    ty,
                    const_value,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Not(expr, span) => {
                let inner = self.analyze_expr(
                    expr,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let (ty, const_value) = match inner.const_value {
                    Some(Value::Bool(value)) => (Type::Bool, Some(Value::Bool(!value))),
                    _ if inner.ty == Type::Bool || inner.ty == Type::Unknown => (Type::Bool, None),
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "logical `not` requires `bool`, got `{}`",
                                inner.ty.display()
                            ),
                            Some(*span),
                        ));
                        (Type::Unknown, None)
                    }
                };
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Not(Box::new(inner)),
                    ty,
                    const_value,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::ArrayValue(values, span) => {
                let values = values
                    .iter()
                    .map(|value| {
                        self.analyze_expr(
                            value,
                            struct_table,
                            decl_table,
                            heads,
                            module_registry,
                            current_container_id,
                            current_proc_decl_id,
                            env,
                        )
                    })
                    .collect::<Vec<_>>();
                let element_ty = values
                    .first()
                    .map(|value| value.ty.clone())
                    .unwrap_or(Type::Unknown);
                for value in values.iter().skip(1) {
                    if !super::types::types_compatible_with_value(&element_ty, &value.ty, None) {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "array literal element expects `{}` but got `{}`",
                                element_ty.display(),
                                value.ty.display()
                            ),
                            Some(value.span),
                        ));
                    }
                }
                let const_value = values
                    .iter()
                    .map(|value| value.const_value.clone())
                    .collect::<Option<Vec<_>>>()
                    .map(Value::Array);
                let len = values.len() as u64;
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::ArrayValueLiteral(values),
                    ty: Type::FixedArray {
                        element: Arc::new(element_ty),
                        len,
                    },
                    const_value,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Name(name) => {
                if name.name == "None"
                    && env.get("None").is_none()
                    && decl_table
                        .resolve_in_scope(current_container_id, "None")
                        .is_none()
                {
                    return self.finish_expr(Expr {
                        expr_id,
                        span: name.span,
                        kind: ExprKind::OptionNone,
                        ty: Type::Option(Arc::new(Type::Unknown)),
                        const_value: Some(Value::OptionNone),
                        resolved_to: None,
                    });
                }
                let (ty, const_value, resolved_to) = env
                    .get(&name.name)
                    .map(|binding| {
                        (
                            binding.ty.clone(),
                            binding.const_value.clone(),
                            Some(Arc::new(ResolvedName {
                                name: name.name.clone(),
                                definition_module: heads
                                    .first()
                                    .map(|head| head.canonical_module_key())
                                    .unwrap_or_else(|| {
                                        ModuleKey::Synthetic("<empty>".to_string().into())
                                    }),
                                definition_span: binding.definition_span,
                                kind: ResolvedKind::Local,
                                canonical_path: None,
                            })),
                        )
                    })
                    .unwrap_or_else(|| {
                        decl_table
                            .resolve_in_scope(current_container_id, &name.name)
                            .map(|decl| {
                                (
                                    decl.ty.clone(),
                                    decl.const_value.clone(),
                                    Some(Arc::new(ResolvedName {
                                        name: name.name.clone(),
                                        definition_module: decl.canonical_path.module.clone(),
                                        definition_span: decl.definition_span,
                                        kind: ResolvedKind::Decl,
                                        canonical_path: Some(decl.canonical_path.clone()),
                                    })),
                                )
                            })
                            .unwrap_or_else(|| {
                                self.diagnostics.push(Diagnostic::error(
                                    format!("unknown binding `{}`", name.name),
                                    None,
                                ));
                                (Type::Unknown, None, None)
                            })
                    });
                Expr {
                    expr_id,
                    span: name.span,
                    kind: ExprKind::Name(name.name.clone()),
                    ty,
                    const_value,
                    resolved_to,
                }
            }
            syntax::ExprSyntax::InferredMember(name) => {
                if allocator_kind_for_member(&name.name).is_some() {
                    self.diagnostics.push(Diagnostic::error(
                        format!(
                            "allocator policy `.{}` needs an expected context; use `@createAlloc(.{})` to create an allocator",
                            name.name, name.name
                        ),
                        Some(name.span),
                    ));
                    Expr {
                        expr_id,
                        span: name.span,
                        kind: ExprKind::InferredMember(name.name.clone()),
                        ty: Type::Unknown,
                        const_value: None,
                        resolved_to: None,
                    }
                } else if let Some(abi) = abi_kind_for_member(&name.name) {
                    Expr {
                        expr_id,
                        span: name.span,
                        kind: ExprKind::InferredMember(name.name.clone()),
                        ty: Type::Abi,
                        const_value: Some(Value::Abi(abi)),
                        resolved_to: None,
                    }
                } else if let Some(kind) = target_kind_for_member(&name.name) {
                    Expr {
                        expr_id,
                        span: name.span,
                        kind: ExprKind::InferredMember(name.name.clone()),
                        ty: Type::TargetKind,
                        const_value: Some(Value::TargetKind(kind)),
                        resolved_to: None,
                    }
                } else if let Some(arch) = target_arch_for_member(&name.name) {
                    Expr {
                        expr_id,
                        span: name.span,
                        kind: ExprKind::InferredMember(name.name.clone()),
                        ty: Type::TargetArch,
                        const_value: Some(Value::TargetArch(arch)),
                        resolved_to: None,
                    }
                } else if let Some(os) = target_os_for_member(&name.name) {
                    Expr {
                        expr_id,
                        span: name.span,
                        kind: ExprKind::InferredMember(name.name.clone()),
                        ty: Type::TargetOs,
                        const_value: Some(Value::TargetOs(os)),
                        resolved_to: None,
                    }
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        format!("unknown inferred member `.{}`", name.name),
                        Some(name.span),
                    ));
                    Expr {
                        expr_id,
                        span: name.span,
                        kind: ExprKind::InferredMember(name.name.clone()),
                        ty: Type::Unknown,
                        const_value: None,
                        resolved_to: None,
                    }
                }
            }
            syntax::ExprSyntax::Type(ty) => Expr {
                expr_id,
                span: syntax_expr_span(&syntax::ExprSyntax::Type(ty.clone())),
                kind: ExprKind::Builtin(syntax::BuiltinKind::InternalTypeExpr),
                ty: Type::Type,
                const_value: Some(Value::Type(lower_type_in_scope(
                    ty,
                    current_container_id,
                    heads,
                    decl_table,
                    module_registry,
                ))),
                resolved_to: None,
            },
            syntax::ExprSyntax::Builtin(name) => Expr {
                expr_id,
                span: name.span,
                kind: ExprKind::Builtin(name.kind.clone()),
                ty: Type::Unknown,
                const_value: Some(Value::Builtin(name.kind.clone())),
                resolved_to: None,
            },
            syntax::ExprSyntax::AddressOf(inner, span) => {
                let inner = self.analyze_expr(
                    inner,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                if !expr_is_place(&inner) {
                    self.diagnostics.push(Diagnostic::error(
                        "cannot take the address of a non-place expression",
                        Some(*span),
                    ));
                    return Expr {
                        expr_id,
                        span: *span,
                        kind: ExprKind::Int(0),
                        ty: Type::Unknown,
                        const_value: None,
                        resolved_to: None,
                    };
                }
                let mutable = expr_place_is_mutable(&inner, struct_table, env);
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::AddressOf(Box::new(inner.clone())),
                    ty: Type::Pointer {
                        pointee: Arc::new(inner.ty.clone()),
                        mutable,
                        gc_managed: false,
                        allocator: None,
                    },
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Deref(inner, span) => {
                let inner = self.analyze_expr(
                    inner,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let ty = match &inner.ty {
                    Type::Pointer { pointee, .. } => pointee.as_ref().clone(),
                    Type::Option(option_inner) => {
                        let message = if matches!(option_inner.as_ref(), Type::Pointer { .. }) {
                            "cannot dereference nullable pointer; handle `?T` with `match` first"
                        } else {
                            "cannot dereference nullable value; handle `?T` with `match` first"
                        };
                        self.diagnostics
                            .push(Diagnostic::error(message, Some(*span)));
                        Type::Unknown
                    }
                    Type::Unknown => Type::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!("cannot dereference non-pointer type `{}`", other.display()),
                            Some(*span),
                        ));
                        Type::Unknown
                    }
                };
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Deref(Box::new(inner)),
                    ty,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Field(base, field) => {
                let base = self.analyze_expr(
                    base,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                if let Type::Aggregate(tag) = &base.ty
                    && let Some(tag_info) = struct_table.get_aggregate(tag)
                    && matches!(tag_info.kind, AggregateKind::Tag)
                    && let Some(variant_field) = tag_info.fields.get(&field.name)
                    && matches!(variant_field.ty, Type::Unit)
                {
                    return self.finish_expr(Expr {
                        expr_id,
                        span: field.span,
                        kind: ExprKind::TagValueLiteral {
                            tag_name: tag.name.to_string(),
                            variant_name: field.name.clone(),
                            value: None,
                        },
                        ty: Type::Aggregate(tag.clone()),
                        const_value: None,
                        resolved_to: None,
                    });
                }
                let (ty, const_value, resolved_to) =
                    if let Some(Value::Type(Type::Module(path))) = base.const_value.as_ref() {
                        if path.module == current_module_key(heads) {
                            resolve_current_module_member(
                                &field.name,
                                field.span,
                                decl_table,
                                &mut self.diagnostics,
                            )
                        } else {
                            resolve_container_member(
                                &base,
                                &field.name,
                                field.span,
                                &current_module_key(heads),
                                decl_table,
                                module_registry,
                                &mut self.diagnostics,
                            )
                        }
                    } else if can_resolve_container_member(&base) {
                        resolve_container_member(
                            &base,
                            &field.name,
                            field.span,
                            &current_module_key(heads),
                            decl_table,
                            module_registry,
                            &mut self.diagnostics,
                        )
                    } else {
                        (
                            lookup_field_type(
                                &base.ty,
                                &field.name,
                                struct_table,
                                &mut self.diagnostics,
                            ),
                            None,
                            None,
                        )
                    };
                Expr {
                    expr_id,
                    span: field.span,
                    kind: ExprKind::Field(Box::new(base), field.name.clone()),
                    ty,
                    const_value,
                    resolved_to,
                }
            }
            syntax::ExprSyntax::Index(base, index, span) => {
                let base = self.analyze_expr(
                    base,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let index = self.analyze_expr(
                    index,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                if !gc_length_argument_valid(&index) {
                    self.diagnostics.push(Diagnostic::error(
                        format!(
                            "slice index expects an integer value, got `{}`",
                            index.ty.display()
                        ),
                        Some(index.span),
                    ));
                }
                let ty = match &base.ty {
                    Type::Slice { element, .. }
                    | Type::UnknownArray { element, .. }
                    | Type::FixedArray { element, .. } => element.as_ref().clone(),
                    Type::Unknown => Type::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!("cannot index type `{}`", other.display()),
                            Some(base.span),
                        ));
                        Type::Unknown
                    }
                };
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::SliceIndex(Box::new(base), Box::new(index)),
                    ty,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::SliceRange {
                base,
                start,
                end,
                span,
            } => {
                let base = self.analyze_expr(
                    base,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let start = self.analyze_expr(
                    start,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                if !gc_length_argument_valid(&start) {
                    self.diagnostics.push(Diagnostic::error(
                        format!(
                            "slice range start expects an integer value, got `{}`",
                            start.ty.display()
                        ),
                        Some(start.span),
                    ));
                }
                let end = end.as_ref().map(|end| {
                    let end = self.analyze_expr(
                        end,
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        current_container_id,
                        current_proc_decl_id,
                        env,
                    );
                    if !gc_length_argument_valid(&end) {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "slice range end expects an integer value, got `{}`",
                                end.ty.display()
                            ),
                            Some(end.span),
                        ));
                    }
                    Box::new(end)
                });
                let ty = match &base.ty {
                    Type::Slice {
                        element,
                        zero_terminated,
                        mutable,
                        gc_managed,
                        allocator,
                    } => Type::Slice {
                        element: element.clone(),
                        zero_terminated: *zero_terminated,
                        mutable: *mutable,
                        gc_managed: *gc_managed,
                        allocator: *allocator,
                    },
                    Type::Unknown => Type::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!("cannot take a slice range from type `{}`", other.display()),
                            Some(base.span),
                        ));
                        Type::Unknown
                    }
                };
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::SliceRange {
                        base: Box::new(base),
                        start: Box::new(start),
                        end,
                    },
                    ty,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::TagValue(callee, value, span) => {
                let syntax::ExprSyntax::Field(base_syntax, field_name) = callee.as_ref() else {
                    self.diagnostics.push(Diagnostic::error(
                        "tag construction requires `Type.variant{value}`",
                        Some(*span),
                    ));
                    return self.finish_expr(Expr {
                        expr_id,
                        span: *span,
                        kind: ExprKind::OptionNone,
                        ty: Type::Unknown,
                        const_value: None,
                        resolved_to: None,
                    });
                };
                let base = self.analyze_expr(
                    base_syntax,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                if let Type::Aggregate(tag) = &base.ty
                    && let Some(tag_info) = struct_table.get_aggregate(tag)
                    && matches!(tag_info.kind, AggregateKind::Tag)
                {
                    let Some(variant_field) = tag_info.fields.get(&field_name.name) else {
                        self.diagnostics.push(Diagnostic::error(
                            format!("tag `{}` has no variant `{}`", tag.name, field_name.name),
                            Some(*span),
                        ));
                        return self.finish_expr(Expr {
                            expr_id,
                            span: *span,
                            kind: ExprKind::OptionNone,
                            ty: Type::Unknown,
                            const_value: None,
                            resolved_to: None,
                        });
                    };
                    let value = match value {
                        Some(value) => {
                            let value = self.analyze_expr(
                                value,
                                struct_table,
                                decl_table,
                                heads,
                                module_registry,
                                current_container_id,
                                current_proc_decl_id,
                                env,
                            );
                            let value = self.contextualize_expr_type(value, &variant_field.ty);
                            if matches!(variant_field.ty, Type::Unit) {
                                self.diagnostics.push(Diagnostic::error(
                                    format!(
                                        "tag variant `{}.{}` has no payload; use `{}.{}`{{}}",
                                        tag.name, field_name.name, tag.name, field_name.name
                                    ),
                                    Some(*span),
                                ));
                            } else if value.ty != Type::Unknown
                                && !types_compatible_with_value(
                                    &variant_field.ty,
                                    &value.ty,
                                    value.const_value.as_ref(),
                                )
                            {
                                self.diagnostics.push(Diagnostic::error(
                                    format!(
                                        "tag variant `{}.{}` expects `{}` but got `{}`",
                                        tag.name,
                                        field_name.name,
                                        variant_field.ty.display(),
                                        value.ty.display()
                                    ),
                                    Some(*span),
                                ));
                            }
                            Some(Box::new(value))
                        }
                        None => {
                            if !matches!(variant_field.ty, Type::Unit) {
                                self.diagnostics.push(Diagnostic::error(
                                    format!(
                                        "tag variant `{}.{}` expects `{}`; provide a payload",
                                        tag.name,
                                        field_name.name,
                                        variant_field.ty.display()
                                    ),
                                    Some(*span),
                                ));
                            }
                            None
                        }
                    };
                    return self.finish_expr(Expr {
                        expr_id,
                        span: *span,
                        kind: ExprKind::TagValueLiteral {
                            tag_name: tag.name.to_string(),
                            variant_name: field_name.name.clone(),
                            value,
                        },
                        ty: Type::Aggregate(tag.clone()),
                        const_value: None,
                        resolved_to: None,
                    });
                }
                self.diagnostics.push(Diagnostic::error(
                    "tag construction requires `Type.variant{value}`",
                    Some(*span),
                ));
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::OptionNone,
                    ty: Type::Unknown,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Call(callee, args) => {
                if let syntax::ExprSyntax::Name(name) = callee.as_ref()
                    && name.name == "Some"
                    && env.get("Some").is_none()
                    && decl_table
                        .resolve_in_scope(current_container_id, "Some")
                        .is_none()
                {
                    let args = args
                        .iter()
                        .map(|arg| {
                            self.analyze_expr(
                                arg,
                                struct_table,
                                decl_table,
                                heads,
                                module_registry,
                                current_container_id,
                                current_proc_decl_id,
                                env,
                            )
                        })
                        .collect::<Vec<_>>();
                    if args.len() != 1 {
                        self.diagnostics.push(Diagnostic::error(
                            "`Some(...)` expects exactly one argument",
                            Some(name.span),
                        ));
                        return self.finish_expr(Expr {
                            expr_id,
                            span: name.span,
                            kind: ExprKind::OptionNone,
                            ty: Type::Unknown,
                            const_value: None,
                            resolved_to: None,
                        });
                    }
                    let value = args.into_iter().next().expect("checked arg length");
                    let const_value = value
                        .const_value
                        .as_ref()
                        .map(|value| Value::OptionSome(Box::new(value.clone())));
                    return self.finish_expr(Expr {
                        expr_id,
                        span: name.span,
                        kind: ExprKind::OptionSome(Box::new(value.clone())),
                        ty: Type::Option(Arc::new(value.ty.clone())),
                        const_value,
                        resolved_to: None,
                    });
                }
                if let syntax::ExprSyntax::Field(base_syntax, member_name) = callee.as_ref() {
                    if let Some(expr) = self.analyze_method_call(
                        expr_id,
                        base_syntax,
                        member_name,
                        args,
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        current_container_id,
                        current_proc_decl_id,
                        env,
                    ) {
                        return self.finish_expr(expr);
                    }
                    if let Some(expr) = self.analyze_container_member_call(
                        expr_id,
                        base_syntax,
                        member_name,
                        args,
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        current_container_id,
                        current_proc_decl_id,
                        env,
                    ) {
                        return self.finish_expr(expr);
                    }
                }
                let callee = self.analyze_expr(
                    callee,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let called_proc = find_called_proc_head(
                    &callee,
                    heads,
                    module_registry,
                    &current_module_key(heads),
                );
                let args = args
                    .iter()
                    .enumerate()
                    .map(|(index, arg)| {
                        if ((index == 2
                            && matches!(&callee.kind, ExprKind::Builtin(syntax::BuiltinKind::Extern)))
                            || (index == 0
                            && matches!(
                                &callee.kind,
                                ExprKind::Builtin(
                                    syntax::BuiltinKind::IntCast
                                        | syntax::BuiltinKind::Truncate
                                        | syntax::BuiltinKind::PtrCast
                                        | syntax::BuiltinKind::Null
                                )
                            )))
                            && let Some(type_expr) = self.analyze_type_argument_expr(
                                arg,
                                current_container_id,
                                heads,
                                decl_table,
                                module_registry,
                            )
                        {
                            type_expr
                        } else if index == 0
                            && matches!(&callee.kind, ExprKind::Builtin(syntax::BuiltinKind::CreateAlloc))
                            && let syntax::ExprSyntax::InferredMember(member) = arg
                            && let Some(allocator) = allocator_kind_for_member(&member.name)
                        {
                            let expr_id = self.alloc_expr_id();
                            self.finish_expr(Expr {
                                expr_id,
                                span: member.span,
                                kind: ExprKind::InferredMember(member.name.clone()),
                                ty: Type::Allocator,
                                const_value: Some(Value::Allocator(allocator)),
                                resolved_to: None,
                            })
                        } else if matches!(
                            called_proc.and_then(|proc| proc.params.get(index)),
                            Some(param) if param.mode == ParamMode::Comptime && param.binding.ty == Type::Type
                        ) && let Some(type_expr) = self.analyze_type_argument_expr(
                            arg,
                            current_container_id,
                            heads,
                            decl_table,
                            module_registry,
                        ) {
                            type_expr
                        } else {
                            self.analyze_expr(
                                arg,
                                struct_table,
                                decl_table,
                                heads,
                                module_registry,
                                current_container_id,
                                current_proc_decl_id,
                                env,
                            )
                        }
                    })
                    .collect::<Vec<_>>();
                let mut args = args;
                if let Some(proc) = called_proc {
                    for (arg, param) in args.iter_mut().zip(&proc.params) {
                        let expr = std::mem::replace(
                            arg,
                            Expr {
                                expr_id,
                                span: arg.span,
                                kind: ExprKind::OptionNone,
                                ty: Type::Unknown,
                                const_value: None,
                                resolved_to: None,
                            },
                        );
                        *arg = self.contextualize_expr_type(expr, &param.binding.ty);
                    }
                } else if let Some(Type::Proc { params, .. }) = proc_value_type(&callee) {
                    for (arg, param) in args.iter_mut().zip(params.iter()) {
                        let expr = std::mem::replace(
                            arg,
                            Expr {
                                expr_id,
                                span: arg.span,
                                kind: ExprKind::OptionNone,
                                ty: Type::Unknown,
                                const_value: None,
                                resolved_to: None,
                            },
                        );
                        *arg = self.contextualize_expr_type(expr, &param.ty);
                    }
                }
                let (ty, const_value, resolved_to) = evaluate_builtin_call(
                    &callee,
                    &args,
                    &current_module_key(heads),
                    current_container_id,
                    heads,
                    module_registry,
                    &mut self.diagnostics,
                );
                let (ty, resolved_to) = if ty == Type::Unknown && const_value.is_none() {
                    if let Some(resolved_call) = resolve_direct_call(
                        &callee,
                        &args,
                        decl_table,
                        heads,
                        module_registry,
                        &current_module_key(heads),
                        &mut self.diagnostics,
                    ) {
                        if let Some(specialization_use) = resolved_call.specialization_use {
                            self.specialization_uses.push(specialization_use);
                        }
                        return self.finish_expr(Expr {
                            expr_id,
                            span: callee.span,
                            kind: ExprKind::Call(Box::new(callee), args),
                            ty: resolved_call.ty,
                            const_value: resolved_call.const_value,
                            resolved_to: resolved_call.resolved_to,
                        });
                    } else if let Some(Type::Proc { return_type, .. }) = proc_value_type(&callee) {
                        (return_type.as_ref().clone(), resolved_to)
                    } else {
                        (ty, resolved_to)
                    }
                } else {
                    (ty, resolved_to)
                };
                Expr {
                    expr_id,
                    span: callee.span,
                    kind: ExprKind::Call(Box::new(callee), args),
                    ty,
                    const_value,
                    resolved_to,
                }
            }
            syntax::ExprSyntax::Try(inner, span) => {
                let inner = self.analyze_expr(
                    inner,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let ty = match &inner.ty {
                    Type::ErrorUnion { error, payload } => {
                        match current_proc_error_type(current_proc_decl_id, heads) {
                            Some(return_error)
                                if types_compatible_with_value(return_error, error, None) =>
                            {
                                payload.as_ref().clone()
                            }
                            Some(return_error) => {
                                self.diagnostics.push(Diagnostic::error(
                                    format!(
                                        "`try` cannot return `{}` from a proc returning `{}`",
                                        error.display(),
                                        return_error.display()
                                    ),
                                    Some(*span),
                                ));
                                Type::Unknown
                            }
                            None => {
                                self.diagnostics.push(Diagnostic::error(
                                    "`try` requires the current proc to return `Error!T`"
                                        .to_string(),
                                    Some(*span),
                                ));
                                Type::Unknown
                            }
                        }
                    }
                    Type::Unknown => Type::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!("`try` requires `Error!T`, got `{}`", other.display()),
                            Some(*span),
                        ));
                        Type::Unknown
                    }
                };
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Try(Box::new(inner)),
                    ty,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::OrElse(inner, fallback, span) => {
                let inner = self.analyze_expr(
                    inner,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let option_inner_ty = match &inner.ty {
                    Type::Option(option_inner) => option_inner.as_ref().clone(),
                    Type::Unknown => Type::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!("`orelse` requires `?T`, got `{}`", other.display()),
                            Some(*span),
                        ));
                        Type::Unknown
                    }
                };
                let fallback = self.analyze_expr(
                    fallback,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let fallback = self.contextualize_expr_type(fallback, &option_inner_ty);
                if option_inner_ty != Type::Unknown
                    && fallback.ty != Type::Unknown
                    && !types_compatible_with_value(
                        &option_inner_ty,
                        &fallback.ty,
                        fallback.const_value.as_ref(),
                    )
                {
                    self.diagnostics.push(Diagnostic::error(
                        nullable_to_nonnullable_message(
                            &option_inner_ty,
                            &fallback.ty,
                            format!(
                                "`orelse` fallback expects `{}`. Found `{}` instead.",
                                option_inner_ty.display(),
                                fallback.ty.display()
                            ),
                        ),
                        Some(fallback.span),
                    ));
                }
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::OrElse(Box::new(inner), Box::new(fallback)),
                    ty: option_inner_ty,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Catch {
                expr,
                binding,
                block,
                span,
            } => {
                let expr = self.analyze_expr(
                    expr,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let (error_ty, payload_ty) = match &expr.ty {
                    Type::ErrorUnion { error, payload } => {
                        (error.as_ref().clone(), payload.as_ref().clone())
                    }
                    Type::Unknown => (Type::Unknown, Type::Unknown),
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!("`catch` requires `Error!T`, got `{}`", other.display()),
                            Some(*span),
                        ));
                        (Type::Unknown, Type::Unknown)
                    }
                };
                let mut catch_env = ScopeStack {
                    scopes: env.scopes.clone(),
                };
                catch_env.push_scope();
                let binding = match binding {
                    Some(syntax::OptionPatternBindingSyntax::Wildcard(_)) => None,
                    Some(syntax::OptionPatternBindingSyntax::Name(name, binding_span)) => {
                        let binding = Binding {
                            name: name.clone(),
                            definition_span: *binding_span,
                            note: None,
                            ty: error_ty.clone(),
                            reassignable: false,
                            mutable: false,
                        };
                        catch_env.insert(
                            binding.name.clone(),
                            BindingInfo {
                                ty: binding.ty.clone(),
                                reassignable: false,
                                mutable: false,
                                const_value: None,
                                definition_span: binding.definition_span,
                            },
                        );
                        Some(binding)
                    }
                    None => None,
                };
                let block = self.analyze_block(
                    block,
                    &BodyAnalysisCtx {
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        return_type: current_proc_return_type(current_proc_decl_id, heads),
                        give_type: Some(&payload_ty),
                        loop_depth: 0,
                        current_container_id,
                        current_proc_decl_id,
                        runtime_lowerable: current_proc_is_runtime_lowerable(
                            current_proc_decl_id,
                            heads,
                        ),
                    },
                    &mut catch_env,
                );
                if !block_guarantees_give_or_return(&block, struct_table) {
                    self.diagnostics.push(Diagnostic::error(
                        "`catch` block must end every path with `give` or `return`",
                        Some(*span),
                    ));
                }
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Catch {
                        expr: Box::new(expr),
                        binding,
                        block,
                    },
                    ty: payload_ty,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Binary(lhs, op, rhs, span) => {
                let lhs = self.analyze_expr(
                    lhs,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let rhs = self.analyze_expr(
                    rhs,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                if matches!(
                    op,
                    syntax::BinaryOpSyntax::Eq
                        | syntax::BinaryOpSyntax::Lt
                        | syntax::BinaryOpSyntax::Le
                        | syntax::BinaryOpSyntax::Gt
                        | syntax::BinaryOpSyntax::Ge
                        | syntax::BinaryOpSyntax::FloatEq
                        | syntax::BinaryOpSyntax::FloatLt
                        | syntax::BinaryOpSyntax::FloatLe
                        | syntax::BinaryOpSyntax::FloatGt
                        | syntax::BinaryOpSyntax::FloatGe
                ) {
                    let (lhs, rhs, op) = match *op {
                        syntax::BinaryOpSyntax::Gt => (rhs, lhs, CompareOp::Lt),
                        syntax::BinaryOpSyntax::Ge => (rhs, lhs, CompareOp::Le),
                        syntax::BinaryOpSyntax::FloatGt => (rhs, lhs, CompareOp::FloatLt),
                        syntax::BinaryOpSyntax::FloatGe => (rhs, lhs, CompareOp::FloatLe),
                        other => (
                            lhs,
                            rhs,
                            lower_compare_op(other).expect("normalized compare op"),
                        ),
                    };
                    let (ty, const_value) =
                        analyze_compare_expr(&lhs, op, &rhs, *span, &mut self.diagnostics);
                    Expr {
                        expr_id,
                        span: *span,
                        kind: ExprKind::Compare(Box::new(lhs), op, Box::new(rhs)),
                        ty,
                        const_value,
                        resolved_to: None,
                    }
                } else {
                    let op = lower_binary_op(*op).expect("non-compare binary op");
                    let (ty, const_value) =
                        analyze_binary_expr(&lhs, op, &rhs, *span, &mut self.diagnostics);
                    Expr {
                        expr_id,
                        span: *span,
                        kind: ExprKind::Binary(Box::new(lhs), op, Box::new(rhs)),
                        ty,
                        const_value,
                        resolved_to: None,
                    }
                }
            }
        };
        self.finish_expr(expr)
    }
}
