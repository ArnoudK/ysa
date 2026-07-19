use ysa_sema::{Expr, FieldValueExpr, Type};

use crate::{BasicBlockId, Rvalue, SourceInfo};

use super::{
    FunctionLowerer, LocalIds, MirLowerError, current_field_type, struct_field_order,
    tag_variant_index_from_type,
};

impl<'a> FunctionLowerer<'a, '_> {
    pub(super) fn lower_struct_literal(
        &mut self,
        expr: &'a Expr,
        fields: &'a [FieldValueExpr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let Type::Aggregate(aggregate) = &expr.ty else {
            return Err(self.error(
                Some(expr.span),
                format!(
                    "struct value literal has non-struct type `{}`",
                    expr.ty.display()
                ),
            ));
        };
        let shape = struct_field_order(self.struct_info, aggregate)
            .map_err(|message| self.error(Some(expr.span), message))?;
        let operands = shape
            .iter()
            .map(|field_name| {
                let field = fields
                    .iter()
                    .find(|field| field.name == *field_name)
                    .ok_or_else(|| {
                        self.error(
                            Some(expr.span),
                            format!(
                                "struct value literal for `{}` is missing field `{field_name}`",
                                aggregate.name
                            ),
                        )
                    })?;
                let field_ty = current_field_type(&expr.ty, field_name, self.struct_info)
                    .map_err(|message| self.error(Some(expr.span), message))?;
                self.lower_expr_operand_as(&field.value, Some(&field_ty), current, local_ids)
            })
            .collect::<Result<Vec<_>, MirLowerError>>()?;
        Ok(Rvalue::AggregateStruct {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
            fields: operands,
        })
    }

    pub(super) fn lower_array_literal(
        &mut self,
        expr: &'a Expr,
        values: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let Type::FixedArray { element, .. } = &expr.ty else {
            return Err(self.error(
                Some(expr.span),
                format!(
                    "array literal has non-fixed-array type `{}`",
                    expr.ty.display()
                ),
            ));
        };
        let operands = values
            .iter()
            .map(|value| self.lower_expr_operand_as(value, Some(element), current, local_ids))
            .collect::<Result<Vec<_>, MirLowerError>>()?;
        Ok(Rvalue::AggregateStruct {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
            fields: operands,
        })
    }

    pub(super) fn lower_tag_literal(
        &mut self,
        expr: &'a Expr,
        variant_name: &'a str,
        value: Option<&'a Expr>,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        Ok(Rvalue::Variant {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
            variant_index: tag_variant_index_from_type(&expr.ty, variant_name, self.struct_info)
                .map_err(|message| self.error(Some(expr.span), message))?,
            payload: value
                .map(|value| {
                    let payload_ty = current_field_type(&expr.ty, variant_name, self.struct_info)
                        .map_err(|message| self.error(Some(expr.span), message))?;
                    self.lower_expr_operand_as(value, Some(&payload_ty), current, local_ids)
                })
                .transpose()?,
        })
    }

    pub(super) fn lower_option_some(
        &mut self,
        expr: &'a Expr,
        inner: &'a Expr,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let Type::Option(payload_ty) = &expr.ty else {
            return Err(self.error(
                Some(expr.span),
                format!("option payload has non-option type `{}`", expr.ty.display()),
            ));
        };
        Ok(Rvalue::Variant {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
            variant_index: 1,
            payload: Some(self.lower_expr_operand_as(
                inner,
                Some(payload_ty),
                current,
                local_ids,
            )?),
        })
    }

    pub(super) fn lower_error_union_err(
        &mut self,
        expr: &'a Expr,
        inner: &'a Expr,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let Type::ErrorUnion { error, .. } = &expr.ty else {
            return Err(self.error(
                Some(expr.span),
                format!(
                    "error payload has non-error-union type `{}`",
                    expr.ty.display()
                ),
            ));
        };
        Ok(Rvalue::Variant {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
            variant_index: 0,
            payload: Some(self.lower_expr_operand_as(inner, Some(error), current, local_ids)?),
        })
    }

    pub(super) fn lower_error_union_ok(
        &mut self,
        expr: &'a Expr,
        inner: &'a Expr,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let Type::ErrorUnion { payload, .. } = &expr.ty else {
            return Err(self.error(
                Some(expr.span),
                format!(
                    "ok payload has non-error-union type `{}`",
                    expr.ty.display()
                ),
            ));
        };
        Ok(Rvalue::Variant {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
            variant_index: 1,
            payload: Some(self.lower_expr_operand_as(inner, Some(payload), current, local_ids)?),
        })
    }
}
