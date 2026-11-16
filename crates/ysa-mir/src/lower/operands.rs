//! Operand and rvalue dispatch lowering.

use super::{
    Arc, BasicBlockId, CatchOperandLowering, Expr, ExprKind, FunctionLowerer, Local, LocalId,
    LocalIds, MirLowerError, Operand, Place, PlaceProjections, Rvalue, SourceInfo, Statement, Type,
    compare_operand_type, constant_from_expr_with_hint, contextual_operand_type,
    expr_can_lower_to_operand, lower_compare_op, lower_simple_operand_with_hint,
    proc_ref_constant_from_expr, proc_ref_rvalue,
};

impl<'a> FunctionLowerer<'a, '_> {
    pub(super) fn lower_value_operand(
        &mut self,
        expr: &'a Expr,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Operand, MirLowerError> {
        self.lower_value_operand_as(expr, None, current, local_ids)
    }

    pub(super) fn lower_value_operand_as(
        &mut self,
        expr: &'a Expr,
        expected_ty: Option<&Type>,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Operand, MirLowerError> {
        if self.assertion_captures.is_some() {
            return self.lower_expr_operand_as(expr, expected_ty, current, local_ids);
        }
        if let Some(constant) = constant_from_expr_with_hint(expr, expected_ty) {
            return Ok(Operand::Const(constant));
        }
        self.lower_expr_operand_as(expr, expected_ty, current, local_ids)
    }

    pub(super) fn lower_expr_operand(
        &mut self,
        expr: &'a Expr,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Operand, MirLowerError> {
        self.lower_expr_operand_as(expr, None, current, local_ids)
    }

    pub(super) fn lower_expr_operand_as(
        &mut self,
        expr: &'a Expr,
        expected_ty: Option<&Type>,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Operand, MirLowerError> {
        let operand = self.lower_uncaptured_operand(expr, expected_ty, current, local_ids)?;
        self.capture_assertion_operand(expr, expected_ty, operand, current)
    }

    fn lower_uncaptured_operand(
        &mut self,
        expr: &'a Expr,
        expected_ty: Option<&Type>,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Operand, MirLowerError> {
        if let Some(constant) = proc_ref_constant_from_expr(expr, self.function_ids) {
            return Ok(Operand::Const(constant));
        }
        let read = if expr_can_lower_to_operand(expr) {
            let operand =
                lower_simple_operand_with_hint(expr, expected_ty, self.struct_info, local_ids)
                    .map_err(|message| self.error(Some(expr.span), message))?;
            if matches!(operand, Operand::Const(_)) || self.assertion_captures.is_some() {
                return Ok(operand);
            }
            // Read source places now, before later operands can mutate them through a call.
            // Assertion capture already stores these reads in its own temporaries.
            Some(operand)
        } else {
            None
        };
        match &expr.kind {
            ExprKind::Try(inner) => {
                return self.lower_try_operand(
                    expr.span,
                    inner,
                    expr.ty.clone(),
                    current,
                    local_ids,
                );
            }
            ExprKind::OrElse(inner, fallback) => {
                return self.lower_orelse_operand(
                    expr.span, inner, fallback, &expr.ty, current, local_ids,
                );
            }
            ExprKind::Logical(lhs, op, rhs) => {
                return self.lower_logical_operand(expr.span, (lhs, *op, rhs), current, local_ids);
            }
            ExprKind::Catch {
                expr: source,
                binding,
                block,
            } => {
                return self.lower_catch_operand(
                    CatchOperandLowering {
                        span: expr.span,
                        source,
                        binding: binding.as_ref().as_ref(),
                        block,
                        payload_ty: expr.ty.clone(),
                    },
                    current,
                    local_ids,
                );
            }
            _ => {}
        }

        let local_id =
            LocalId(self.index_u32(self.locals.len(), "MIR local arena", Some(expr.span))?);
        self.locals.push(Local {
            name: format!("tmp{}", local_id.0),
            definition_span: None,
            ty: contextual_operand_type(expr, expected_ty),
            mutable: false,
        });
        let value = match read {
            Some(operand) => Rvalue::Use {
                source: SourceInfo { span: expr.span },
                ty: contextual_operand_type(expr, expected_ty),
                operand,
            },
            None => self.lower_rvalue_as(expr, expected_ty, current, local_ids)?,
        };
        self.push_statement(
            *current,
            Statement::Assign {
                source: SourceInfo { span: expr.span },
                target: Place {
                    local: local_id,
                    projections: PlaceProjections::new(),
                },
                value,
            },
        );
        Ok(Operand::Copy(Place {
            local: local_id,
            projections: PlaceProjections::new(),
        }))
    }

    pub(super) fn lower_rvalue(
        &mut self,
        expr: &'a Expr,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        self.lower_rvalue_as(expr, None, current, local_ids)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "rvalue dispatch is exhaustive over semantic expression forms"
    )]
    pub(super) fn lower_rvalue_as(
        &mut self,
        expr: &'a Expr,
        expected_ty: Option<&Type>,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        if let Some(value) = proc_ref_rvalue(expr, expected_ty, self.function_ids) {
            return Ok(value);
        }
        Ok(match &expr.kind {
            ExprKind::Binary(lhs, op, rhs) => Rvalue::Binary {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                lhs: self.lower_expr_operand_as(lhs, Some(&expr.ty), current, local_ids)?,
                op: *op,
                rhs: self.lower_expr_operand_as(rhs, Some(&expr.ty), current, local_ids)?,
            },
            ExprKind::Compare(lhs, op, rhs) => {
                let operand_ty = compare_operand_type(lhs, rhs);
                let lhs = self.lower_expr_operand_as(lhs, Some(&operand_ty), current, local_ids)?;
                let rhs = self.lower_expr_operand_as(rhs, Some(&operand_ty), current, local_ids)?;
                // Normalize greater-than only after evaluating both operands in source order.
                let (op, swap_operands) = lower_compare_op(*op);
                let (lhs, rhs) = if swap_operands {
                    (rhs, lhs)
                } else {
                    (lhs, rhs)
                };
                Rvalue::Compare {
                    source: SourceInfo { span: expr.span },
                    ty: operand_ty,
                    lhs,
                    op,
                    rhs,
                }
            }
            ExprKind::StructTypeLiteral(_) => {
                return Err(self.error(
                    Some(expr.span),
                    "compile-time-only struct type literal reached MIR lowering",
                ));
            }
            ExprKind::StructValueLiteral(fields) => {
                self.lower_struct_literal(expr, fields, current, local_ids)?
            }
            ExprKind::ProtocolObject { object, methods } => {
                self.lower_protocol_object(expr, object, methods, current, local_ids)?
            }
            ExprKind::ArrayValueLiteral(values) => {
                self.lower_array_literal(expr, values, current, local_ids)?
            }
            ExprKind::TagValueLiteral {
                variant_name,
                value,
                ..
            } => {
                self.lower_tag_literal(expr, variant_name, value.as_deref(), current, local_ids)?
            }
            ExprKind::OptionNone => Rvalue::Variant {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                variant_index: 0,
                payload: None,
            },
            ExprKind::OptionSome(inner) => {
                self.lower_option_some(expr, inner, current, local_ids)?
            }
            ExprKind::ErrorUnionErr(inner) => {
                self.lower_error_union_err(expr, inner, current, local_ids)?
            }
            ExprKind::ErrorUnionOk(inner) => {
                self.lower_error_union_ok(expr, inner, current, local_ids)?
            }
            ExprKind::Field(base, field) if !expr_can_lower_to_operand(expr) => self
                .lower_value_projection_rvalue(
                    expr,
                    base,
                    field,
                    expected_ty,
                    current,
                    local_ids,
                )?,
            ExprKind::AddressOf(_)
            | ExprKind::Name(_)
            | ExprKind::Deref(_)
            | ExprKind::Field(_, _) => {
                self.lower_place_rvalue(expr, expected_ty, current, local_ids)?
            }
            ExprKind::Not(inner) => Rvalue::Not {
                source: SourceInfo { span: expr.span },
                operand: self.lower_expr_operand(inner, current, local_ids)?,
            },
            ExprKind::SliceIndex(slice, index) => Rvalue::SliceIndex {
                source: SourceInfo { span: expr.span },
                element_ty: expr.ty.clone(),
                slice: self.lower_expr_operand(slice, current, local_ids)?,
                index: self.lower_expr_operand(index, current, local_ids)?,
            },
            ExprKind::SliceRange { base, start, end } => Rvalue::SliceRange {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                slice: self.lower_expr_operand(base, current, local_ids)?,
                start: self.lower_expr_operand(start, current, local_ids)?,
                end: end
                    .as_ref()
                    .map(|end| self.lower_expr_operand(end, current, local_ids))
                    .transpose()?,
            },
            ExprKind::Call(callee, args) => {
                self.lower_call(expr, callee, args, current, local_ids)?
            }
            _ => Rvalue::Use {
                source: SourceInfo { span: expr.span },
                ty: contextual_operand_type(expr, expected_ty),
                operand: self.lower_expr_operand_as(expr, expected_ty, current, local_ids)?,
            },
        })
    }

    pub(super) fn lower_protocol_object(
        &mut self,
        expr: &'a Expr,
        object: &'a Expr,
        methods: &[Arc<ysa_sema::ResolvedName>],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let methods = methods
            .iter()
            .map(|resolved| {
                self.function_ids.get_resolved(resolved).ok_or_else(|| {
                    self.error(
                        Some(expr.span),
                        format!(
                            "protocol method `{}` has no lowered function identity",
                            resolved.name
                        ),
                    )
                })
            })
            .collect::<Result<Vec<_>, MirLowerError>>()?;
        Ok(Rvalue::ProtocolObject {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
            object: self.lower_expr_operand(object, current, local_ids)?,
            methods: methods.into_boxed_slice(),
        })
    }

    pub(super) fn lower_place_rvalue(
        &mut self,
        expr: &'a Expr,
        expected_ty: Option<&Type>,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        if let ExprKind::AddressOf(inner) = &expr.kind {
            return Ok(Rvalue::AddressOf {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                place: self.lower_expr_place(inner, current, local_ids)?,
            });
        }
        let operand = if let Some(constant) = constant_from_expr_with_hint(expr, expected_ty) {
            Operand::Const(constant)
        } else if expr_can_lower_to_operand(expr) {
            lower_simple_operand_with_hint(expr, expected_ty, self.struct_info, local_ids)
                .map_err(|message| self.error(Some(expr.span), message))?
        } else {
            Operand::Copy(self.lower_expr_place(expr, current, local_ids)?)
        };
        Ok(Rvalue::Use {
            source: SourceInfo { span: expr.span },
            ty: contextual_operand_type(expr, expected_ty),
            operand,
        })
    }
}
