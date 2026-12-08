//! Name, member, pointer, field, index, and slice-range expression analysis.
use super::expr::unknown_expr;
use super::patterns::tagged_variant_payload_type;
use super::{
    AggregateKind, Analyzer, Expr, ExprAnalysisCtx, ExprKind, FieldValueExpr, ResolvedKind,
    ResolvedName, ScopeStack, Type, Value, abi_kind_for_member, can_resolve_container_member,
    expr_is_place, expr_place_is_mutable, integer_argument_valid, lookup_field_type,
    resolve_container_member, resolve_current_module_member,
};
use std::sync::Arc;
use ysa_diagnostics::SliceRangeBound;
use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

use crate::{ExternGcMode, RecursionContract};

impl Analyzer {
    pub(super) fn analyze_name_expr(
        &mut self,
        expr_id: super::ExprId,
        name: &syntax::NameExprSyntax,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        if let Some(kind) = syntax::BuiltinTypeSyntax::from_name(&name.name) {
            let ty = super::types::lower_builtin_type(&kind);
            return Self::type_expr(expr_id, ty, name.span);
        }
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
        let is_module_constant = resolved_to
            .as_ref()
            .is_some_and(|resolved| resolved.kind == ResolvedKind::Decl);
        let kind = match &const_value {
            Some(
                value @ (Value::Array(_)
                | Value::Struct(_)
                | Value::Variant { .. }
                | Value::OptionSome(_)
                | Value::OptionNone),
            ) if is_module_constant => {
                let Some(kind) = self.constant_literal_kind(value, &ty, name.span, ctx) else {
                    self.diagnostics
                        .push(Diagnostic::constant_not_readable_at_runtime(
                            name.name.clone(),
                            ty.display(),
                            Some(name.span),
                        ));
                    return unknown_expr(expr_id, name.span);
                };
                kind
            }
            _ => ExprKind::Name(name.name.clone()),
        };
        Expr {
            expr_id,
            span: name.span,
            kind,
            ty,
            const_value,
            resolved_to,
        }
    }

    /// Rebuilds a module constant's array or struct value as a literal. A
    /// module constant has no runtime storage, so each runtime use reads a copy
    /// of its value. Returns `None` for a value with no literal form.
    fn constant_literal_kind(
        &mut self,
        value: &Value,
        ty: &Type,
        span: Span,
        ctx: &ExprAnalysisCtx<'_>,
    ) -> Option<ExprKind> {
        match (value, ty) {
            (Value::Int(value), _) => Some(ExprKind::Int(*value)),
            (Value::Float(bits), _) => Some(ExprKind::Float(*bits)),
            (Value::Bool(value), _) => Some(ExprKind::Bool(*value)),
            (Value::String(value), _) => Some(ExprKind::String(value.clone())),
            (Value::Array(values), Type::FixedArray { element, .. }) => {
                let elements = values
                    .iter()
                    .map(|value| self.constant_literal(value, element, span, ctx))
                    .collect::<Option<Vec<_>>>()?;
                Some(ExprKind::ArrayValueLiteral(elements))
            }
            (Value::Struct(fields), Type::Aggregate(_)) => {
                let fields = fields
                    .iter()
                    .map(|(field, value)| {
                        let field_ty =
                            lookup_field_type(ty, field, span, ctx.struct_table, &mut Vec::new());
                        Some(FieldValueExpr {
                            name: field.clone(),
                            definition_span: span,
                            value: self.constant_literal(value, &field_ty, span, ctx)?,
                        })
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some(ExprKind::StructValueLiteral(fields))
            }
            (Value::Variant { tag, name, payload }, Type::Aggregate(_)) => {
                let value = match (
                    payload,
                    tagged_variant_payload_type(ty, name, ctx.struct_table),
                ) {
                    (None, _) => None,
                    (Some(payload), Ok(Some((payload_ty, _)))) => {
                        let payload_ty = payload_ty.clone();
                        Some(Box::new(self.constant_literal(
                            payload,
                            &payload_ty,
                            span,
                            ctx,
                        )?))
                    }
                    (Some(_), _) => return None,
                };
                Some(ExprKind::TagValueLiteral {
                    tag_name: tag.name.to_string(),
                    variant_name: name.clone(),
                    value,
                })
            }
            (Value::OptionNone, Type::Option(_)) => Some(ExprKind::OptionNone),
            (Value::OptionSome(inner), Type::Option(inner_ty)) => Some(ExprKind::OptionSome(
                Box::new(self.constant_literal(inner, inner_ty, span, ctx)?),
            )),
            _ => None,
        }
    }

    fn constant_literal(
        &mut self,
        value: &Value,
        ty: &Type,
        span: Span,
        ctx: &ExprAnalysisCtx<'_>,
    ) -> Option<Expr> {
        if *ty == Type::Unknown {
            return None;
        }
        let kind = self.constant_literal_kind(value, ty, span, ctx)?;
        Some(Expr {
            expr_id: self.alloc_expr_id(),
            span,
            kind,
            ty: ty.clone(),
            const_value: Some(value.clone()),
            resolved_to: None,
        })
    }

    pub(super) fn analyze_inferred_member_expr(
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
        } else if name.name == "non_recursive" {
            Expr {
                expr_id,
                span: name.span,
                kind: ExprKind::InferredMember(name.name.clone()),
                ty: Type::Abi,
                const_value: Some(Value::RecursionContract(RecursionContract::NonRecursive)),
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

    pub(super) fn analyze_address_of_expr(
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
        Expr {
            expr_id,
            span: *span,
            kind: ExprKind::AddressOf(Box::new(inner.clone())),
            ty: Type::Pointer {
                pointee: Arc::new(inner.ty.clone()),
                mutable,
            },
            const_value: None,
            resolved_to: None,
        }
    }

    pub(super) fn analyze_deref_expr(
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
    pub(super) fn analyze_field_expr(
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
            if *repr == crate::UnsignedRepr::Invalid {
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
            && matches!(tag_info.kind, AggregateKind::Tag(_))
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
                const_value: Some(Value::Variant {
                    tag: tag.clone(),
                    name: field.name.clone(),
                    payload: None,
                }),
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

    pub(super) fn analyze_index_expr(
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
        if !integer_argument_valid(&index) {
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

    /// Views a fixed array stored in a place as a slice of all its elements,
    /// built as `@sliceFromPtr(@ptrCast([*]T, ^array[0]), N)`. The view is
    /// writable when the array is a mutable place, and it borrows the array
    /// like any other address of its storage.
    fn fixed_array_view(
        &mut self,
        array: Expr,
        element: &Arc<Type>,
        len: u64,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Option<Expr> {
        let span = array.span;
        if !expr_is_place(&array) {
            self.diagnostics
                .push(Diagnostic::slice_of_temporary_array(Some(span)));
            return None;
        }
        let mutable = expr_place_is_mutable(&array, ctx.struct_table, env);
        let many = Type::UnknownArray {
            element: Arc::clone(element),
            zero_terminated: false,
            mutable,
        };
        let pointer = if len == 0 {
            let target = self.synthetic_type_expr(many.clone(), span);
            self.builtin_call(syntax::BuiltinKind::Null, span, vec![target], many.clone())
        } else {
            let first = Expr {
                expr_id: self.alloc_expr_id(),
                span,
                kind: ExprKind::SliceIndex(Box::new(array), Box::new(self.u64_expr(0, span))),
                ty: element.as_ref().clone(),
                const_value: None,
                resolved_to: None,
            };
            let address = Expr {
                expr_id: self.alloc_expr_id(),
                span,
                kind: ExprKind::AddressOf(Box::new(first)),
                ty: Type::Pointer {
                    pointee: Arc::clone(element),
                    mutable,
                },
                const_value: None,
                resolved_to: None,
            };
            let target = self.synthetic_type_expr(many.clone(), span);
            self.builtin_call(
                syntax::BuiltinKind::PtrCast,
                span,
                vec![target, address],
                many.clone(),
            )
        };
        let count = self.u64_expr(len, span);
        Some(self.builtin_call(
            syntax::BuiltinKind::SliceFromPtr,
            span,
            vec![pointer, count],
            Type::Slice {
                element: Arc::clone(element),
                zero_terminated: false,
                mutable,
            },
        ))
    }

    fn builtin_call(
        &mut self,
        kind: syntax::BuiltinKind,
        span: Span,
        args: Vec<Expr>,
        ty: Type,
    ) -> Expr {
        let callee = super::expr::builtin_callee(
            self.alloc_expr_id(),
            &syntax::BuiltinExprSyntax {
                name: kind.name().to_string(),
                kind,
                span,
            },
        );
        Expr {
            expr_id: self.alloc_expr_id(),
            span,
            kind: ExprKind::Call(Box::new(callee), args),
            ty,
            const_value: None,
            resolved_to: None,
        }
    }

    fn synthetic_type_expr(&mut self, ty: Type, span: Span) -> Expr {
        Self::type_expr(self.alloc_expr_id(), ty, span)
    }

    fn u64_expr(&mut self, value: u64, span: Span) -> Expr {
        let value = i64::try_from(value).unwrap_or_else(|_| {
            panic!("fixed array length {value} exceeds the integer literal range")
        });
        Expr {
            expr_id: self.alloc_expr_id(),
            span,
            kind: ExprKind::Int(value),
            ty: Type::U64,
            const_value: Some(Value::Int(value)),
            resolved_to: None,
        }
    }

    pub(super) fn analyze_slice_range_expr(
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
        let base = match &base.ty {
            Type::FixedArray { element, len } => {
                let (element, len) = (Arc::clone(element), *len);
                match self.fixed_array_view(base, &element, len, ctx, env) {
                    Some(view) => view,
                    None => return unknown_expr(expr_id, *span),
                }
            }
            _ => base,
        };
        let start = self.analyze_expr(start, ctx, env);
        if !integer_argument_valid(&start) {
            self.diagnostics.push(Diagnostic::invalid_slice_range_bound(
                SliceRangeBound::Start,
                start.ty.display(),
                Some(start.span),
            ));
        }
        let end = end.map(|end| {
            let end = self.analyze_expr(end, ctx, env);
            if !integer_argument_valid(&end) {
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
            } => Type::Slice {
                element: Arc::clone(element),
                zero_terminated: *zero_terminated,
                mutable: *mutable,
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
}
