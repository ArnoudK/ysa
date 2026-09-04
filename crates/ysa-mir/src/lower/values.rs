use ysa_sema::{AggregateType, Expr, FieldValueExpr, Type};

use smallvec::SmallVec;

use crate::{
    BasicBlockId, Operand, Place, PlaceProjections, Projection, Rvalue, SourceInfo, Statement,
};

use super::aggregate_info_by_type;
use super::{
    FunctionLowerer, LocalIds, MirLowerError, contextual_operand_type, current_field_type,
    field_projection_index, struct_field_order, tag_variant_index_from_type,
};

impl<'a> FunctionLowerer<'a, '_> {
    /// Lowers a field projection whose base is a value rather than a place,
    /// such as `make_pair(..).right`. The base evaluates exactly once into a
    /// temporary and the projection reads from that temporary.
    pub(super) fn lower_value_projection_rvalue(
        &mut self,
        expr: &'a Expr,
        base: &'a Expr,
        field: &str,
        expected_ty: Option<&Type>,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let operand = self.lower_expr_operand(base, current, local_ids)?;
        let temp = self.try_alloc_temp_local(base.ty.clone(), Some(base.span))?;
        self.push_statement(
            *current,
            Statement::Assign {
                source: SourceInfo { span: expr.span },
                target: Place {
                    local: temp,
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Use {
                    source: SourceInfo { span: base.span },
                    ty: base.ty.clone(),
                    operand,
                },
            },
        );
        let index = field_projection_index(&base.ty, field, self.struct_info)
            .map_err(|message| self.error(Some(expr.span), message))?;
        Ok(Rvalue::Use {
            source: SourceInfo { span: expr.span },
            ty: contextual_operand_type(expr, expected_ty),
            operand: Operand::Copy(Place {
                local: temp,
                projections: SmallVec::from_vec(vec![Projection::Field(index)]),
            }),
        })
    }

    fn aggregate_is_union(&self, aggregate: &AggregateType) -> bool {
        aggregate_info_by_type(aggregate, self.struct_info)
            .is_some_and(|info| info.kind == ysa_sema::AggregateKind::Union)
    }

    /// Lowers a union value literal: exactly one member initializes the
    /// overlapping storage.
    fn lower_union_literal(
        &mut self,
        expr: &'a Expr,
        aggregate: &'a AggregateType,
        fields: &'a [FieldValueExpr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        if fields.len() != 1 {
            return Err(self.error(
                Some(expr.span),
                format!(
                    "union value literal for `{}` must initialize exactly one member",
                    aggregate.name
                ),
            ));
        }
        let field = &fields[0];
        let member_ty = current_field_type(&expr.ty, &field.name, self.struct_info)
            .map_err(|message| self.error(Some(expr.span), message))?;
        let operand =
            self.lower_expr_operand_as(&field.value, Some(&member_ty), current, local_ids)?;
        Ok(Rvalue::AggregateStruct {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
            fields: Vec::from([operand]),
        })
    }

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
        if self.aggregate_is_union(aggregate) {
            return self.lower_union_literal(expr, aggregate, fields, current, local_ids);
        }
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
