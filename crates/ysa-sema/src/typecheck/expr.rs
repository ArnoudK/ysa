use super::{
    AggregateKind, AllocatorKind, Analyzer, Arc, Binding, BodyAnalysisCtx, Diagnostic, Expr,
    ExprAnalysisCtx, ExprKind, FieldDecl, FieldValueExpr, HashSet, LoweredBinarySyntax, ParamMode,
    ProcHead, ResolvedKind, ResolvedName, ScopeStack, SliceRangeBound, Span, Type, Value,
    abi_kind_for_member, allocator_kind_for_member, analyze_binary_expr, analyze_compare_expr,
    block_guarantees_give_or_return, can_resolve_container_member, current_proc_error_type,
    evaluate_builtin_call, expr_is_place, expr_place_is_mutable, find_called_proc_head,
    gc_length_argument_valid, lookup_field_type, lower_binary_syntax,
    lower_type_in_scope_with_module, proc_value_type, resolve_container_member,
    resolve_current_module_member, resolve_direct_call, syntax, syntax_expr_span,
    target_arch_for_member, target_kind_for_member, target_os_for_member, type_mismatch_guidance,
    types_compatible_with_value,
};
use crate::{ExternGcMode, StructInfo};

impl Analyzer {
    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive expression dispatch stays centralized"
    )]
    pub(super) fn analyze_expr(
        &mut self,
        expr: &syntax::ExprSyntax,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let expr_id = self.alloc_expr_id();
        let expr = match expr {
            syntax::ExprSyntax::Int(value, span) => Self::int_expr(expr_id, *value, *span),
            syntax::ExprSyntax::Float(bits, span) => Self::float_expr(expr_id, *bits, *span),
            syntax::ExprSyntax::Bool(value, span) => Self::bool_expr(expr_id, *value, *span),
            syntax::ExprSyntax::String(value, span) => {
                Self::string_expr(expr_id, value.clone(), *span)
            }
            syntax::ExprSyntax::StructType(members, span) => {
                Self::analyze_struct_type_expr(expr_id, members, *span, ctx)
            }
            syntax::ExprSyntax::StructValue(ty, fields, span) => {
                self.analyze_struct_value_expr(expr_id, ty, fields, *span, ctx, env)
            }
            syntax::ExprSyntax::FlagsValue(ty, members, span) => {
                self.analyze_flags_value_expr(expr_id, ty, members, *span, ctx, env)
            }
            syntax::ExprSyntax::Neg(expr, span) => {
                self.analyze_neg_expr(expr_id, expr, span, ctx, env)
            }
            syntax::ExprSyntax::Not(expr, span) => {
                self.analyze_not_expr(expr_id, expr, span, ctx, env)
            }
            syntax::ExprSyntax::ArrayValue(values, span) => {
                self.analyze_array_value_expr(expr_id, values, span, ctx, env)
            }
            syntax::ExprSyntax::Name(name) => self.analyze_name_expr(expr_id, name, ctx, env),
            syntax::ExprSyntax::InferredMember(name) => {
                self.analyze_inferred_member_expr(expr_id, name)
            }
            syntax::ExprSyntax::Type(ty) => Expr {
                expr_id,
                span: syntax_expr_span(&syntax::ExprSyntax::Type(ty.clone())),
                kind: ExprKind::Builtin(syntax::BuiltinKind::InternalTypeExpr),
                ty: Type::Type,
                const_value: Some(Value::Type(lower_type_in_scope_with_module(
                    ty,
                    ctx.current_container_id,
                    ctx.heads,
                    ctx.decl_table,
                    ctx.local_module,
                    ctx.module_registry,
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
                self.analyze_address_of_expr(expr_id, inner, span, ctx, env)
            }
            syntax::ExprSyntax::Deref(inner, span) => {
                self.analyze_deref_expr(expr_id, inner, span, ctx, env)
            }
            syntax::ExprSyntax::Field(base, field) => {
                self.analyze_field_expr(expr_id, base, field, ctx, env)
            }
            syntax::ExprSyntax::Index(base, index, span) => {
                self.analyze_index_expr(expr_id, base, index, span, ctx, env)
            }
            syntax::ExprSyntax::SliceRange {
                base,
                start,
                end,
                span,
            } => self.analyze_slice_range_expr(
                expr_id,
                base,
                (start, end.as_deref()),
                span,
                ctx,
                env,
            ),
            syntax::ExprSyntax::TagValue(callee, value, span) => {
                self.analyze_tag_value_expr(expr_id, callee, value.as_deref(), span, ctx, env)
            }
            syntax::ExprSyntax::Call(callee, args) => {
                self.analyze_call_expr(expr_id, callee, args, ctx, env)
            }
            syntax::ExprSyntax::Try(inner, span) => {
                self.analyze_try_expr(expr_id, inner, span, ctx, env)
            }
            syntax::ExprSyntax::OrElse(inner, fallback, span) => {
                self.analyze_or_else_expr(expr_id, inner, fallback, span, ctx, env)
            }
            syntax::ExprSyntax::Catch {
                expr,
                binding,
                block,
                span,
            } => self.analyze_catch_expr(expr_id, expr, (binding.as_ref(), block), span, ctx, env),
            syntax::ExprSyntax::Binary(lhs, op, rhs, span) => {
                self.analyze_binary_syntax_expr(expr_id, (lhs, rhs), *op, span, ctx, env)
            }
        };
        self.finish_expr(expr)
    }

    fn int_expr(expr_id: super::ExprId, value: i64, span: Span) -> Expr {
        Expr {
            expr_id,
            span,
            kind: ExprKind::Int(value),
            ty: Type::ConstInt,
            const_value: Some(Value::Int(value)),
            resolved_to: None,
        }
    }

    fn float_expr(expr_id: super::ExprId, bits: u64, span: Span) -> Expr {
        Expr {
            expr_id,
            span,
            kind: ExprKind::Float(bits),
            ty: Type::ConstFloat,
            const_value: Some(Value::Float(bits)),
            resolved_to: None,
        }
    }

    fn bool_expr(expr_id: super::ExprId, value: bool, span: Span) -> Expr {
        Expr {
            expr_id,
            span,
            kind: ExprKind::Bool(value),
            ty: Type::Bool,
            const_value: Some(Value::Bool(value)),
            resolved_to: None,
        }
    }

    fn string_expr(expr_id: super::ExprId, value: String, span: Span) -> Expr {
        Expr {
            expr_id,
            span,
            kind: ExprKind::String(value.clone()),
            ty: Type::String,
            const_value: Some(Value::String(value)),
            resolved_to: None,
        }
    }

    fn analyze_neg_expr(
        &mut self,
        expr_id: super::ExprId,
        expr: &syntax::ExprSyntax,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let inner = self.analyze_expr(expr, ctx, env);
        let (ty, const_value) = if let Some(Value::Int(value)) = inner.const_value {
            (Type::ConstInt, Some(Value::Int(-value)))
        } else {
            self.diagnostics
                .push(Diagnostic::invalid_unary_negation(Some(*span)));
            (Type::Unknown, None)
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

    fn analyze_not_expr(
        &mut self,
        expr_id: super::ExprId,
        expr: &syntax::ExprSyntax,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let inner = self.analyze_expr(expr, ctx, env);
        let (ty, const_value) = match inner.const_value {
            Some(Value::Bool(value)) => (Type::Bool, Some(Value::Bool(!value))),
            _ if inner.ty == Type::Bool || inner.ty == Type::Unknown => (Type::Bool, None),
            _ => {
                self.diagnostics.push(Diagnostic::logical_not_requires_bool(
                    inner.ty.display(),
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

    fn analyze_array_value_expr(
        &mut self,
        expr_id: super::ExprId,
        values: &[syntax::ExprSyntax],
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let values = values
            .iter()
            .map(|value| self.analyze_expr(value, ctx, env))
            .collect::<Vec<_>>();
        let element_ty = values
            .first()
            .map_or(Type::Unknown, |value| value.ty.clone());
        for value in values.iter().skip(1) {
            if !super::types::types_compatible_with_value(&element_ty, &value.ty, None) {
                self.diagnostics
                    .push(Diagnostic::array_element_type_mismatch(
                        element_ty.display(),
                        value.ty.display(),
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

    fn analyze_name_expr(
        &mut self,
        expr_id: super::ExprId,
        name: &syntax::NameExprSyntax,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        if name.name == "None"
            && env.get("None").is_none()
            && ctx
                .decl_table
                .resolve_in_scope(ctx.lexical_container_id, "None")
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
        let (ty, const_value, resolved_to) = env.get(&name.name).map_or_else(
            || {
                ctx.decl_table
                    .resolve_in_scope(ctx.lexical_container_id, &name.name)
                    .map_or_else(
                        || {
                            self.diagnostics.push(Diagnostic::unknown_binding(
                                name.name.clone(),
                                Some(name.span),
                            ));
                            (Type::Unknown, None, None)
                        },
                        |decl| {
                            (
                                decl.ty.clone(),
                                decl.const_value.clone(),
                                Some(Arc::new(ResolvedName {
                                    name: name.name.clone(),
                                    decl_id: Some(decl.decl_id),
                                    definition_module: decl.canonical_path.module.clone(),
                                    definition_module_id: decl.module_id,
                                    definition_span: decl.definition_span,
                                    kind: ResolvedKind::Decl,
                                    canonical_path: Some(decl.canonical_path.clone()),
                                })),
                            )
                        },
                    )
            },
            |binding| {
                (
                    binding.ty.clone(),
                    binding.const_value.clone(),
                    Some(Arc::new(ResolvedName {
                        name: name.name.clone(),
                        decl_id: None,
                        definition_module: ctx.local_module.clone(),
                        definition_module_id: ctx.local_module_id,
                        definition_span: binding.name.span,
                        kind: ResolvedKind::Local,
                        canonical_path: None,
                    })),
                )
            },
        );
        Expr {
            expr_id,
            span: name.span,
            kind: ExprKind::Name(name.name.clone()),
            ty,
            const_value,
            resolved_to,
        }
    }

    fn analyze_inferred_member_expr(
        &mut self,
        expr_id: super::ExprId,
        name: &syntax::NameExprSyntax,
    ) -> Expr {
        if let Some(order) = super::builtins::memory_order_for_member(&name.name) {
            Expr {
                expr_id,
                span: name.span,
                kind: ExprKind::InferredMember(name.name.clone()),
                ty: Type::MemoryOrder,
                const_value: Some(Value::MemoryOrder(order)),
                resolved_to: None,
            }
        } else if name.name == "gc_unsafe" {
            Expr {
                expr_id,
                span: name.span,
                kind: ExprKind::InferredMember(name.name.clone()),
                ty: Type::Abi,
                const_value: Some(Value::ExternGcMode(ExternGcMode::UnsafeBorrow)),
                resolved_to: None,
            }
        } else if allocator_kind_for_member(&name.name).is_some() {
            self.diagnostics
                .push(Diagnostic::allocator_policy_needs_context(
                    name.name.clone(),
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
            self.diagnostics.push(Diagnostic::unknown_inferred_member(
                name.name.clone(),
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

    fn analyze_address_of_expr(
        &mut self,
        expr_id: super::ExprId,
        inner: &syntax::ExprSyntax,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let inner = self.analyze_expr(inner, ctx, env);
        if !expr_is_place(&inner) {
            self.diagnostics
                .push(Diagnostic::address_of_non_place(Some(*span)));
            return Expr {
                expr_id,
                span: *span,
                kind: ExprKind::Int(0),
                ty: Type::Unknown,
                const_value: None,
                resolved_to: None,
            };
        }
        let mutable = expr_place_is_mutable(&inner, ctx.struct_table, env);
        let allocator = address_of_place_allocator(&inner);
        Expr {
            expr_id,
            span: *span,
            kind: ExprKind::AddressOf(Box::new(inner.clone())),
            ty: Type::Pointer {
                pointee: Arc::new(inner.ty.clone()),
                mutable,
                gc_managed: matches!(allocator, Some(AllocatorKind::Gc)),
                allocator,
            },
            const_value: None,
            resolved_to: None,
        }
    }

    fn analyze_deref_expr(
        &mut self,
        expr_id: super::ExprId,
        inner: &syntax::ExprSyntax,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let inner = self.analyze_expr(inner, ctx, env);
        let ty = match &inner.ty {
            Type::Pointer { pointee, .. } => pointee.as_ref().clone(),
            Type::Option(option_inner) => {
                self.diagnostics.push(Diagnostic::nullable_dereference(
                    matches!(option_inner.as_ref(), Type::Pointer { .. }),
                    Some(*span),
                ));
                Type::Unknown
            }
            Type::Unknown => Type::Unknown,
            other => {
                self.diagnostics.push(Diagnostic::non_pointer_dereference(
                    other.display(),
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

    #[expect(
        clippy::too_many_lines,
        clippy::cast_possible_truncation,
        reason = "field resolution bounds a flags bit index to at most 63 before casting"
    )]
    fn analyze_field_expr(
        &mut self,
        expr_id: super::ExprId,
        base: &syntax::ExprSyntax,
        field: &syntax::NameExprSyntax,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let base = self.analyze_expr(base, ctx, env);
        if let Some(Value::Type(Type::Flags { aggregate, repr })) = base.const_value.as_ref() {
            let Some(info) = ctx.struct_table.get_aggregate(aggregate) else {
                self.diagnostics.push(Diagnostic::invalid_flags(
                    format!("unknown flags type `{}`", aggregate.name),
                    Some(field.span),
                ));
                return unknown_expr(expr_id, field.span);
            };
            if *repr == crate::FlagsRepr::Invalid {
                self.diagnostics.push(Diagnostic::invalid_flags(
                    format!(
                        "flags `{}` requires an unsigned backing type: u8, u16, u32, or u64",
                        aggregate.name
                    ),
                    Some(field.span),
                ));
                return unknown_expr(expr_id, field.span);
            }
            let Some(bit) = info
                .layout
                .fields
                .iter()
                .position(|candidate| candidate.name == field.name)
            else {
                self.diagnostics.push(Diagnostic::invalid_flags(
                    format!("flags `{}` has no member `{}`", aggregate.name, field.name),
                    Some(field.span),
                ));
                return unknown_expr(expr_id, field.span);
            };
            if bit >= repr.bit_width() as usize {
                self.diagnostics.push(Diagnostic::invalid_flags(
                    format!(
                        "flags `{}` declares more than {} members supported by `{}`",
                        aggregate.name,
                        repr.bit_width(),
                        repr.storage_type().display()
                    ),
                    Some(field.span),
                ));
                return unknown_expr(expr_id, field.span);
            }
            let value = 1_i64.wrapping_shl(bit as u32);
            return Expr {
                expr_id,
                span: field.span,
                kind: ExprKind::Int(value),
                ty: Type::Flags {
                    aggregate: aggregate.clone(),
                    repr: *repr,
                },
                const_value: Some(Value::Int(value)),
                resolved_to: None,
            };
        }
        if let Type::Aggregate(tag) = &base.ty
            && let Some(tag_info) = ctx.struct_table.get_aggregate(tag)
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
                if path.module == *ctx.local_module {
                    resolve_current_module_member(
                        &field.name,
                        field.span,
                        ctx.local_module_id,
                        ctx.decl_table,
                        &mut self.diagnostics,
                    )
                } else {
                    resolve_container_member(
                        &base,
                        &field.name,
                        field.span,
                        ctx.local_module,
                        ctx.decl_table,
                        ctx.module_registry,
                        &mut self.diagnostics,
                    )
                }
            } else if can_resolve_container_member(&base) {
                resolve_container_member(
                    &base,
                    &field.name,
                    field.span,
                    ctx.local_module,
                    ctx.decl_table,
                    ctx.module_registry,
                    &mut self.diagnostics,
                )
            } else {
                (
                    lookup_field_type(
                        &base.ty,
                        &field.name,
                        field.span,
                        ctx.struct_table,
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

    fn analyze_index_expr(
        &mut self,
        expr_id: super::ExprId,
        base: &syntax::ExprSyntax,
        index: &syntax::ExprSyntax,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let base = self.analyze_expr(base, ctx, env);
        let index = self.analyze_expr(index, ctx, env);
        if !gc_length_argument_valid(&index) {
            self.diagnostics.push(Diagnostic::invalid_index_type(
                index.ty.display(),
                Some(index.span),
            ));
        }
        let ty = match &base.ty {
            Type::Slice { element, .. }
            | Type::UnknownArray { element, .. }
            | Type::FixedArray { element, .. } => element.as_ref().clone(),
            Type::Unknown => Type::Unknown,
            other => {
                self.diagnostics.push(Diagnostic::non_indexable_type(
                    other.display(),
                    false,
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

    fn analyze_slice_range_expr(
        &mut self,
        expr_id: super::ExprId,
        base: &syntax::ExprSyntax,
        bounds: (&syntax::ExprSyntax, Option<&syntax::ExprSyntax>),
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let (start, end) = bounds;
        let base = self.analyze_expr(base, ctx, env);
        let start = self.analyze_expr(start, ctx, env);
        if !gc_length_argument_valid(&start) {
            self.diagnostics.push(Diagnostic::invalid_slice_range_bound(
                SliceRangeBound::Start,
                start.ty.display(),
                Some(start.span),
            ));
        }
        let end = end.map(|end| {
            let end = self.analyze_expr(end, ctx, env);
            if !gc_length_argument_valid(&end) {
                self.diagnostics.push(Diagnostic::invalid_slice_range_bound(
                    SliceRangeBound::End,
                    end.ty.display(),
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
                element: Arc::clone(element),
                zero_terminated: *zero_terminated,
                mutable: *mutable,
                gc_managed: *gc_managed,
                allocator: *allocator,
            },
            Type::Unknown => Type::Unknown,
            other => {
                self.diagnostics.push(Diagnostic::non_slice_range_target(
                    other.display(),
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

    fn analyze_tag_value_expr(
        &mut self,
        expr_id: super::ExprId,
        callee: &syntax::ExprSyntax,
        value: Option<&syntax::ExprSyntax>,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let syntax::ExprSyntax::Field(base_syntax, field_name) = callee else {
            self.diagnostics
                .push(Diagnostic::invalid_tag_construction(Some(*span)));
            return self.finish_expr(Expr {
                expr_id,
                span: *span,
                kind: ExprKind::OptionNone,
                ty: Type::Unknown,
                const_value: None,
                resolved_to: None,
            });
        };
        let base = self.analyze_expr(base_syntax, ctx, env);
        if let Type::Aggregate(tag) = &base.ty
            && let Some(tag_info) = ctx.struct_table.get_aggregate(tag)
            && matches!(tag_info.kind, AggregateKind::Tag)
        {
            let Some(variant_field) = tag_info.fields.get(&field_name.name) else {
                self.diagnostics.push(Diagnostic::unknown_tag_variant(
                    tag.name.as_ref(),
                    field_name.name.as_str(),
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
            let value = if let Some(value) = value {
                let value = self.analyze_expr(value, ctx, env);
                let value = self.contextualize_expr_type(value, &variant_field.ty);
                if matches!(variant_field.ty, Type::Unit) {
                    self.diagnostics
                        .push(Diagnostic::tag_variant_unexpected_payload(
                            tag.name.as_ref(),
                            field_name.name.as_str(),
                            Some(*span),
                        ));
                } else if value.ty != Type::Unknown
                    && !types_compatible_with_value(
                        &variant_field.ty,
                        &value.ty,
                        value.const_value.as_ref(),
                    )
                {
                    self.diagnostics
                        .push(Diagnostic::tag_variant_payload_type_mismatch(
                            tag.name.as_ref(),
                            field_name.name.as_str(),
                            variant_field.ty.display(),
                            value.ty.display(),
                            Some(*span),
                        ));
                }
                Some(Box::new(value))
            } else {
                if !matches!(variant_field.ty, Type::Unit) {
                    self.diagnostics
                        .push(Diagnostic::tag_variant_missing_payload(
                            tag.name.as_ref(),
                            field_name.name.as_str(),
                            variant_field.ty.display(),
                            Some(*span),
                        ));
                }
                None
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
        self.diagnostics
            .push(Diagnostic::invalid_tag_construction(Some(*span)));
        Expr {
            expr_id,
            span: *span,
            kind: ExprKind::OptionNone,
            ty: Type::Unknown,
            const_value: None,
            resolved_to: None,
        }
    }

    fn analyze_try_expr(
        &mut self,
        expr_id: super::ExprId,
        inner: &syntax::ExprSyntax,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        if ctx.in_defer {
            self.diagnostics
                .push(Diagnostic::control_flow_in_defer("try", Some(*span)));
        }
        let inner = self.analyze_expr(inner, ctx, env);
        let ty = match &inner.ty {
            Type::ErrorUnion { error, payload } => {
                match current_proc_error_type(ctx.current_proc) {
                    Some(return_error)
                        if types_compatible_with_value(return_error, error, None) =>
                    {
                        payload.as_ref().clone()
                    }
                    Some(return_error) => {
                        self.diagnostics.push(Diagnostic::try_error_type_mismatch(
                            error.display(),
                            return_error.display(),
                            Some(*span),
                        ));
                        Type::Unknown
                    }
                    None => {
                        self.diagnostics
                            .push(Diagnostic::try_requires_error_union_return(Some(*span)));
                        Type::Unknown
                    }
                }
            }
            Type::Unknown => Type::Unknown,
            other => {
                self.diagnostics.push(Diagnostic::try_requires_error_union(
                    other.display(),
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

    fn analyze_or_else_expr(
        &mut self,
        expr_id: super::ExprId,
        inner: &syntax::ExprSyntax,
        fallback: &syntax::ExprSyntax,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let inner = self.analyze_expr(inner, ctx, env);
        let option_inner_ty = match &inner.ty {
            Type::Option(option_inner) => option_inner.as_ref().clone(),
            Type::Unknown => Type::Unknown,
            other => {
                self.diagnostics.push(Diagnostic::orelse_requires_option(
                    other.display(),
                    Some(*span),
                ));
                Type::Unknown
            }
        };
        let fallback = self.analyze_expr(fallback, ctx, env);
        let fallback = self.contextualize_expr_type(fallback, &option_inner_ty);
        if option_inner_ty != Type::Unknown
            && fallback.ty != Type::Unknown
            && !types_compatible_with_value(
                &option_inner_ty,
                &fallback.ty,
                fallback.const_value.as_ref(),
            )
        {
            self.diagnostics
                .push(Diagnostic::orelse_fallback_type_mismatch(
                    option_inner_ty.display(),
                    fallback.ty.display(),
                    type_mismatch_guidance(&option_inner_ty, &fallback.ty),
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

    fn analyze_catch_expr(
        &mut self,
        expr_id: super::ExprId,
        expr: &syntax::ExprSyntax,
        handler: (
            Option<&syntax::OptionPatternBindingSyntax>,
            &syntax::BlockSyntax,
        ),
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let (binding, block) = handler;
        let expr = self.analyze_expr(expr, ctx, env);
        let (error_ty, payload_ty) = match &expr.ty {
            Type::ErrorUnion { error, payload } => {
                (error.as_ref().clone(), payload.as_ref().clone())
            }
            Type::Unknown => (Type::Unknown, Type::Unknown),
            other => {
                self.diagnostics
                    .push(Diagnostic::catch_requires_error_union(
                        other.display(),
                        Some(*span),
                    ));
                (Type::Unknown, Type::Unknown)
            }
        };
        let mut catch_env = ScopeStack {
            interner: env.interner.clone(),
            scopes: env.scopes.clone(),
        };
        catch_env.push_scope();
        let binding = match binding {
            Some(syntax::OptionPatternBindingSyntax::Wildcard(_)) | None => None,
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
                    &binding.name,
                    binding.definition_span,
                    binding.ty.clone(),
                    false,
                    false,
                    None,
                );
                Some(binding)
            }
        };
        let block = self.analyze_block(
            block,
            &BodyAnalysisCtx {
                struct_table: ctx.struct_table,
                decl_table: ctx.decl_table,
                heads: ctx.heads,
                local_module: ctx.local_module,
                local_module_id: ctx.local_module_id,
                module_registry: ctx.module_registry,
                lexical_container_id: ctx.lexical_container_id,
                return_type: ctx.return_type,
                give_type: Some(&payload_ty),
                loop_depth: 0,
                current_container_id: ctx.current_container_id,
                current_proc: ctx.current_proc,
                runtime_lowerable: ctx.runtime_lowerable,
                in_defer: ctx.in_defer,
            },
            &mut catch_env,
        );
        if !block_guarantees_give_or_return(&block, ctx.struct_table) {
            self.diagnostics
                .push(Diagnostic::catch_block_must_give_or_return(Some(*span)));
        }
        Expr {
            expr_id,
            span: *span,
            kind: ExprKind::Catch {
                expr: Box::new(expr),
                binding: Box::new(binding),
                block,
            },
            ty: payload_ty,
            const_value: None,
            resolved_to: None,
        }
    }

    fn analyze_binary_syntax_expr(
        &mut self,
        expr_id: super::ExprId,
        operands: (&syntax::ExprSyntax, &syntax::ExprSyntax),
        op: syntax::BinaryOpSyntax,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let (lhs, rhs) = operands;
        let lhs = self.analyze_expr(lhs, ctx, env);
        let rhs = self.analyze_expr(rhs, ctx, env);
        match lower_binary_syntax(op) {
            LoweredBinarySyntax::Compare { op, swap_operands } => {
                let (lhs, rhs) = if swap_operands {
                    (rhs, lhs)
                } else {
                    (lhs, rhs)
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
            }
            LoweredBinarySyntax::Binary(op) => {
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
    }

    fn analyze_call_expr(
        &mut self,
        expr_id: super::ExprId,
        callee_syntax: &syntax::ExprSyntax,
        arg_syntaxes: &[syntax::ExprSyntax],
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        if let Some(expr) =
            self.analyze_option_some_call(expr_id, callee_syntax, arg_syntaxes, ctx, env)
        {
            return expr;
        }
        if let syntax::ExprSyntax::Field(base, member) = callee_syntax {
            if let Some(expr) =
                self.analyze_method_call(expr_id, base, member, arg_syntaxes, ctx, env)
            {
                return expr;
            }
            if let Some(expr) =
                self.analyze_container_member_call(expr_id, base, member, arg_syntaxes, ctx, env)
            {
                return expr;
            }
        }
        let callee = self.analyze_expr(callee_syntax, ctx, env);
        let called_proc = find_called_proc_head(
            &callee,
            ctx.heads,
            ctx.module_registry,
            ctx.local_module,
            ctx.local_module_id,
        )
        .map(|(proc, _)| proc);
        let mut args = self.analyze_call_arguments(&callee, arg_syntaxes, called_proc, ctx, env);
        self.contextualize_call_arguments(expr_id, &callee, &mut args, called_proc);
        self.finish_call_expr(expr_id, callee, args, ctx)
    }

    fn analyze_option_some_call(
        &mut self,
        expr_id: super::ExprId,
        callee: &syntax::ExprSyntax,
        args: &[syntax::ExprSyntax],
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Option<Expr> {
        let syntax::ExprSyntax::Name(name) = callee else {
            return None;
        };
        if name.name != "Some"
            || env.get("Some").is_some()
            || ctx
                .decl_table
                .resolve_in_scope(ctx.lexical_container_id, "Some")
                .is_some()
        {
            return None;
        }
        if args.len() != 1 {
            self.diagnostics
                .push(Diagnostic::option_some_argument_count_mismatch(
                    args.len(),
                    Some(name.span),
                ));
            return Some(unknown_expr(expr_id, name.span));
        }
        let value = self.analyze_expr(&args[0], ctx, env);
        let const_value = value
            .const_value
            .as_ref()
            .map(|value| Value::OptionSome(Box::new(value.clone())));
        Some(Expr {
            expr_id,
            span: name.span,
            kind: ExprKind::OptionSome(Box::new(value.clone())),
            ty: Type::Option(Arc::new(value.ty.clone())),
            const_value,
            resolved_to: None,
        })
    }

    fn analyze_call_arguments(
        &mut self,
        callee: &Expr,
        syntaxes: &[syntax::ExprSyntax],
        proc: Option<&ProcHead>,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Vec<Expr> {
        syntaxes
            .iter()
            .enumerate()
            .map(|(index, syntax)| {
                self.analyze_call_argument(callee, syntax, index, proc, ctx, env)
            })
            .collect()
    }

    fn analyze_call_argument(
        &mut self,
        callee: &Expr,
        syntax: &syntax::ExprSyntax,
        index: usize,
        proc: Option<&ProcHead>,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let builtin_type_arg = (index == 2
            && matches!(callee.kind, ExprKind::Builtin(syntax::BuiltinKind::Extern)))
            || (index == 0
                && matches!(
                    callee.kind,
                    ExprKind::Builtin(
                        syntax::BuiltinKind::IntCast
                            | syntax::BuiltinKind::Truncate
                            | syntax::BuiltinKind::PtrCast
                            | syntax::BuiltinKind::Null
                            | syntax::BuiltinKind::AtomicInit
                    )
                ));
        let proc_type_arg = matches!(
            proc.and_then(|proc| proc.params.get(index)),
            Some(param) if param.mode == ParamMode::Comptime && param.binding.ty == Type::Type
        );
        if (builtin_type_arg || proc_type_arg)
            && let Some(expr) = self.analyze_type_argument_expr(
                syntax,
                ctx.current_container_id,
                ctx.heads,
                ctx.decl_table,
                ctx.local_module,
                ctx.module_registry,
            )
        {
            return expr;
        }
        if index == 0
            && matches!(
                callee.kind,
                ExprKind::Builtin(syntax::BuiltinKind::CreateAlloc)
            )
            && let syntax::ExprSyntax::InferredMember(member) = syntax
            && let Some(allocator) = allocator_kind_for_member(&member.name)
        {
            let expr_id = self.alloc_expr_id();
            return self.finish_expr(Expr {
                expr_id,
                span: member.span,
                kind: ExprKind::InferredMember(member.name.clone()),
                ty: Type::Allocator,
                const_value: Some(Value::Allocator(allocator)),
                resolved_to: None,
            });
        }
        self.analyze_expr(syntax, ctx, env)
    }

    fn contextualize_call_arguments(
        &mut self,
        expr_id: super::ExprId,
        callee: &Expr,
        args: &mut [Expr],
        proc: Option<&ProcHead>,
    ) {
        if let Some(proc) = proc {
            for (arg, param) in args.iter_mut().zip(&proc.params) {
                let expr = std::mem::replace(arg, unknown_expr(expr_id, arg.span));
                *arg = self.contextualize_expr_type(expr, &param.binding.ty);
            }
        } else if let Some(Type::Proc { params, .. }) = proc_value_type(callee) {
            if let Some(Value::ExternProc {
                gc_mode,
                callback_bindings,
                ..
            }) = callee.const_value.as_ref()
            {
                self.diagnose_capturing_c_callbacks(args, params);
                super::ffi_boundaries::diagnose_callback_call(
                    args,
                    params,
                    callback_bindings,
                    *gc_mode,
                    &mut self.diagnostics,
                );
            }
            for (arg, param) in args.iter_mut().zip(params.iter()) {
                let expr = std::mem::replace(arg, unknown_expr(expr_id, arg.span));
                *arg = self.contextualize_expr_type(expr, &param.ty);
            }
        }
    }

    fn finish_call_expr(
        &mut self,
        expr_id: super::ExprId,
        callee: Expr,
        args: Vec<Expr>,
        ctx: &ExprAnalysisCtx<'_>,
    ) -> Expr {
        if matches!(
            callee.kind,
            ExprKind::Builtin(syntax::BuiltinKind::Protocol)
        ) {
            return self.finish_protocol_object(expr_id, callee, args, ctx);
        }
        let (ty, const_value, resolved_to) =
            evaluate_builtin_call(&callee, &args, ctx, &mut self.diagnostics);
        if ty == Type::Unknown && const_value.is_none() {
            if let Some(resolved) = resolve_direct_call(&callee, &args, ctx, &mut self.diagnostics)
            {
                if let Some(specialization) = resolved.specialization_use {
                    self.specialization_uses.push(specialization);
                }
                return Expr {
                    expr_id,
                    span: callee.span,
                    kind: ExprKind::Call(Box::new(callee), args),
                    ty: resolved.ty,
                    const_value: resolved.const_value,
                    resolved_to: resolved.resolved_to,
                };
            }
            let proc_return_type = proc_value_type(&callee).and_then(|ty| match ty {
                Type::Proc { return_type, .. } => Some(return_type.as_ref().clone()),
                _ => None,
            });
            if let Some(return_type) = proc_return_type {
                return Expr {
                    expr_id,
                    span: callee.span,
                    kind: ExprKind::Call(Box::new(callee), args),
                    ty: return_type,
                    const_value,
                    resolved_to,
                };
            }
        }
        Expr {
            expr_id,
            span: callee.span,
            kind: ExprKind::Call(Box::new(callee), args),
            ty,
            const_value,
            resolved_to,
        }
    }

    fn analyze_struct_type_expr(
        expr_id: super::ExprId,
        members: &[syntax::StructMemberSyntax],
        span: super::Span,
        ctx: &ExprAnalysisCtx<'_>,
    ) -> Expr {
        let fields = members
            .iter()
            .filter_map(|member| match member {
                syntax::StructMemberSyntax::Field(field) => Some(FieldDecl {
                    name: field.name.clone(),
                    definition_span: field.name_span,
                    mutable: field.mutable,
                    ty: lower_type_in_scope_with_module(
                        &field.ty,
                        ctx.current_container_id,
                        ctx.heads,
                        ctx.decl_table,
                        ctx.local_module,
                        ctx.module_registry,
                    ),
                }),
                syntax::StructMemberSyntax::Item(_) => None,
            })
            .collect();
        Expr {
            expr_id,
            span,
            kind: ExprKind::StructTypeLiteral(fields),
            ty: Type::Type,
            const_value: None,
            resolved_to: None,
        }
    }

    fn analyze_struct_value_expr(
        &mut self,
        expr_id: super::ExprId,
        ty: &syntax::TypeSyntax,
        fields: &[syntax::StructValueFieldSyntax],
        span: super::Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let struct_ty = lower_type_in_scope_with_module(
            ty,
            ctx.current_container_id,
            ctx.heads,
            ctx.decl_table,
            ctx.local_module,
            ctx.module_registry,
        );
        if matches!(struct_ty, Type::Flags { .. }) && fields.is_empty() {
            return self.analyze_flags_value_expr(expr_id, ty, &[], span, ctx, env);
        }
        let display = struct_ty.display();
        let info = self.resolve_struct_literal_info(&struct_ty, span, ctx);
        let (analyzed_fields, seen_fields) =
            self.analyze_struct_value_fields(fields, info.as_ref(), &display, ctx, env);
        if let Some(info) = &info {
            for field_name in info.fields.keys() {
                if !seen_fields.contains(field_name) {
                    self.diagnostics.push(Diagnostic::missing_struct_field(
                        display.as_str(),
                        field_name.as_str(),
                        Some(span),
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
            span,
            kind: ExprKind::StructValueLiteral(analyzed_fields),
            ty: struct_ty,
            const_value,
            resolved_to: None,
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "flags literal validation bounds every member bit to at most 63"
    )]
    fn analyze_flags_value_expr(
        &mut self,
        expr_id: super::ExprId,
        ty: &syntax::TypeSyntax,
        members: &[syntax::NameExprSyntax],
        span: super::Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let flags_ty = lower_type_in_scope_with_module(
            ty,
            ctx.current_container_id,
            ctx.heads,
            ctx.decl_table,
            ctx.local_module,
            ctx.module_registry,
        );
        let Type::Flags { aggregate, repr } = &flags_ty else {
            if members.is_empty() {
                return self.analyze_struct_value_expr(expr_id, ty, &[], span, ctx, env);
            }
            self.diagnostics.push(Diagnostic::invalid_flags(
                format!(
                    "flags literal requires a flags type, found `{}`",
                    flags_ty.display()
                ),
                Some(span),
            ));
            return unknown_expr(expr_id, span);
        };
        let Some(info) = ctx.struct_table.get_aggregate(aggregate) else {
            self.diagnostics.push(Diagnostic::invalid_flags(
                format!("unknown flags type `{}`", aggregate.name),
                Some(span),
            ));
            return unknown_expr(expr_id, span);
        };
        if *repr == crate::FlagsRepr::Invalid {
            self.diagnostics.push(Diagnostic::invalid_flags(
                format!(
                    "flags `{}` requires an unsigned backing type: u8, u16, u32, or u64",
                    aggregate.name
                ),
                Some(span),
            ));
            return unknown_expr(expr_id, span);
        }
        if info.layout.fields.len() > repr.bit_width() as usize {
            self.diagnostics.push(Diagnostic::invalid_flags(
                format!(
                    "flags `{}` declares {} members but `{}` supports at most {}",
                    aggregate.name,
                    info.layout.fields.len(),
                    repr.storage_type().display(),
                    repr.bit_width()
                ),
                Some(span),
            ));
            return unknown_expr(expr_id, span);
        }
        let mut bits = 0_i64;
        let mut seen = HashSet::new();
        for member in members {
            if !seen.insert(member.name.as_str()) {
                self.diagnostics.push(Diagnostic::invalid_flags(
                    format!("duplicate flag member `{}`", member.name),
                    Some(member.span),
                ));
                continue;
            }
            let Some(bit) = info
                .layout
                .fields
                .iter()
                .position(|candidate| candidate.name == member.name)
            else {
                self.diagnostics.push(Diagnostic::invalid_flags(
                    format!("flags `{}` has no member `{}`", aggregate.name, member.name),
                    Some(member.span),
                ));
                continue;
            };
            bits |= 1_i64.wrapping_shl(bit as u32);
        }
        Expr {
            expr_id,
            span,
            kind: ExprKind::Int(bits),
            ty: flags_ty,
            const_value: Some(Value::Int(bits)),
            resolved_to: None,
        }
    }

    fn resolve_struct_literal_info(
        &mut self,
        ty: &Type,
        span: super::Span,
        ctx: &ExprAnalysisCtx<'_>,
    ) -> Option<StructInfo> {
        let info = match ty {
            Type::Aggregate(aggregate) => ctx.struct_table.get_aggregate(aggregate).cloned(),
            Type::Unknown => None,
            other => {
                self.diagnostics
                    .push(Diagnostic::invalid_struct_literal_target(
                        other.display(),
                        Some(span),
                    ));
                None
            }
        };
        if let Type::Aggregate(aggregate) = ty
            && info.is_none()
        {
            self.diagnostics.push(Diagnostic::unknown_struct_type(
                aggregate.name.as_ref(),
                Some(span),
            ));
        }
        if matches!(
            info.as_ref().map(|info| info.kind),
            Some(AggregateKind::Tag)
        ) {
            self.diagnostics
                .push(Diagnostic::tag_struct_literal_construction(Some(span)));
        }
        if matches!(
            info.as_ref().map(|info| info.kind),
            Some(AggregateKind::Opaque)
        ) {
            self.diagnostics.push(Diagnostic::opaque_operation(
                ty.display(),
                "construction",
                Some(span),
            ));
        }
        info
    }

    fn analyze_struct_value_fields(
        &mut self,
        fields: &[syntax::StructValueFieldSyntax],
        info: Option<&StructInfo>,
        display: &str,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> (Vec<FieldValueExpr>, HashSet<String>) {
        let mut seen = HashSet::new();
        let mut analyzed = Vec::with_capacity(fields.len());
        for field in fields {
            let value = self.analyze_expr(&field.value, ctx, env);
            let value = match info.and_then(|info| info.fields.get(&field.name)) {
                Some(expected) => self.contextualize_expr_type(value, &expected.ty),
                None => value,
            };
            if !seen.insert(field.name.clone()) {
                self.diagnostics.push(Diagnostic::duplicate_struct_field(
                    field.name.as_str(),
                    Some(field.name_span),
                ));
            }
            self.validate_struct_field(info, display, field, &value);
            analyzed.push(FieldValueExpr {
                name: field.name.clone(),
                definition_span: field.name_span,
                value,
            });
        }
        (analyzed, seen)
    }

    fn validate_struct_field(
        &mut self,
        info: Option<&StructInfo>,
        display: &str,
        field: &syntax::StructValueFieldSyntax,
        value: &Expr,
    ) {
        let Some(info) = info else { return };
        match info.fields.get(&field.name) {
            Some(expected)
                if value.ty != Type::Unknown
                    && !types_compatible_with_value(
                        &expected.ty,
                        &value.ty,
                        value.const_value.as_ref(),
                    ) =>
            {
                self.diagnostics
                    .push(Diagnostic::struct_field_type_mismatch(
                        field.name.as_str(),
                        expected.ty.display(),
                        value.ty.display(),
                        Some(field.name_span),
                    ));
            }
            None => self.diagnostics.push(Diagnostic::unknown_struct_field(
                display,
                field.name.as_str(),
                Some(field.name_span),
            )),
            _ => {}
        }
    }
}

fn address_of_place_allocator(expr: &Expr) -> Option<AllocatorKind> {
    match &expr.kind {
        ExprKind::Deref(pointer) => pointer.ty.allocator_kind(),
        ExprKind::Field(base, _) => address_of_place_allocator(base),
        ExprKind::SliceIndex(base, _) => base.ty.allocator_kind(),
        _ => None,
    }
}

fn unknown_expr(expr_id: super::ExprId, span: super::Span) -> Expr {
    Expr {
        expr_id,
        span,
        kind: ExprKind::OptionNone,
        ty: Type::Unknown,
        const_value: None,
        resolved_to: None,
    }
}
