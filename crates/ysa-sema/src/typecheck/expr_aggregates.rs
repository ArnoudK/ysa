//! Struct and flags literal expression analysis.
use super::expr::unknown_expr;
use super::{
    AggregateKind, Analyzer, Expr, ExprAnalysisCtx, ExprKind, FieldDecl, FieldValueExpr,
    ScopeStack, Type, Value, lower_type_in_scope_with_module, type_mismatch_guidance,
    types_compatible_with_value,
};
use crate::StructInfo;
use std::collections::HashSet;
use ysa_diagnostics::Diagnostic;
use ysa_syntax as syntax;

impl Analyzer {
    pub(super) fn analyze_struct_type_expr(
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

    pub(super) fn analyze_struct_value_expr(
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
        if let Some(info) = &info
            && matches!(info.kind, AggregateKind::Union)
        {
            return self
                .analyze_union_value_expr(expr_id, &struct_ty, info, fields, span, ctx, env);
        }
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
        clippy::too_many_arguments,
        reason = "union literal analysis mirrors the struct literal parameter shape"
    )]
    fn analyze_union_value_expr(
        &mut self,
        expr_id: super::ExprId,
        struct_ty: &Type,
        info: &StructInfo,
        fields: &[syntax::StructValueFieldSyntax],
        span: super::Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let display = struct_ty.display();
        if fields.len() != 1 {
            self.diagnostics.push(Diagnostic::invalid_union(
                display.as_str(),
                format!(
                    "a union value literal initializes exactly one member; {} were provided",
                    fields.len()
                ),
                Some(span),
            ));
            return Expr {
                expr_id,
                span,
                kind: ExprKind::StructValueLiteral(Vec::new()),
                ty: struct_ty.clone(),
                const_value: None,
                resolved_to: None,
            };
        }
        let field = &fields[0];
        let Some(member) = info.fields.get(&field.name) else {
            self.diagnostics.push(Diagnostic::unknown_struct_field(
                display.as_str(),
                field.name.as_str(),
                Some(field.name_span),
            ));
            return Expr {
                expr_id,
                span,
                kind: ExprKind::StructValueLiteral(Vec::new()),
                ty: struct_ty.clone(),
                const_value: None,
                resolved_to: None,
            };
        };
        let value = self.analyze_expr(&field.value, ctx, env);
        let value = self.contextualize_expr_type(value, &member.ty);
        if value.ty != Type::Unknown
            && !types_compatible_with_value(&member.ty, &value.ty, value.const_value.as_ref())
        {
            let guidance =
                type_mismatch_guidance(&member.ty, &value.ty, value.const_value.as_ref());
            let (expected, actual) = Type::display_mismatch(&member.ty, &value.ty);
            self.diagnostics
                .push(Diagnostic::struct_field_type_mismatch(
                    field.name.as_str(),
                    expected,
                    actual,
                    guidance,
                    Some(value.span),
                ));
        }
        let const_value = value
            .const_value
            .clone()
            .map(|const_value| (field.name.clone(), const_value))
            .map(|(name, const_value)| Vec::from([(name, const_value)]))
            .map(Value::Struct);
        Expr {
            expr_id,
            span,
            kind: ExprKind::StructValueLiteral(Vec::from([FieldValueExpr {
                name: field.name.clone(),
                definition_span: field.name_span,
                value,
            }])),
            ty: struct_ty.clone(),
            const_value,
            resolved_to: None,
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "flags literal validation bounds every member bit to at most 63"
    )]
    pub(super) fn analyze_flags_value_expr(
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
        if *repr == crate::UnsignedRepr::Invalid {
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

    pub(super) fn resolve_struct_literal_info(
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
        if info
            .as_ref()
            .is_some_and(|info| matches!(info.kind, AggregateKind::Union))
        {
            return info;
        }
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
            Some(AggregateKind::Tag(_))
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

    pub(super) fn analyze_struct_value_fields(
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

    pub(super) fn validate_struct_field(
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
                let guidance =
                    type_mismatch_guidance(&expected.ty, &value.ty, value.const_value.as_ref());
                let (expected, actual) = Type::display_mismatch(&expected.ty, &value.ty);
                self.diagnostics
                    .push(Diagnostic::struct_field_type_mismatch(
                        field.name.as_str(),
                        expected,
                        actual,
                        guidance,
                        Some(value.span),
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
