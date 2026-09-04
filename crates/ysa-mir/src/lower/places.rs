//! Place-expression lowering into MIR projections.

use super::{
    Arc, BasicBlockId, Constant, Expr, ExprKind, FunctionLowerer, LocalIds, MirLowerError, Operand,
    Place, PlaceIndex, PlaceProjections, Projection, Rvalue, SourceInfo, Span, Statement, Type,
    constant_from_expr, current_field_type, field_projection_index, local_id_for_name,
};

impl<'a> FunctionLowerer<'a, '_> {
    pub(super) fn lower_place(
        &mut self,
        place: &'a ysa_sema::Place,
        span: Span,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Place, MirLowerError> {
        let local = local_id_for_name(local_ids, place.root.as_str())
            .map_err(|message| self.error(Some(span), message))?;
        let mut projections = PlaceProjections::new();
        let mut current_ty = self.locals[local.0 as usize].ty.clone();

        for projection in &place.projections {
            match projection {
                ysa_sema::PlaceProjection::Deref => {
                    projections.push(Projection::Deref);
                    let Type::Pointer { pointee, .. } = &current_ty else {
                        return Err(self.error(
                            Some(span),
                            format!(
                                "deref projection on non-pointer place `{}` with type `{}`",
                                place.root,
                                current_ty.display()
                            ),
                        ));
                    };
                    current_ty = pointee.as_ref().clone();
                }
                ysa_sema::PlaceProjection::Field(field) => {
                    let index =
                        field_projection_index(&current_ty, field.as_str(), self.struct_info)
                            .map_err(|message| self.error(Some(span), message))?;
                    projections.push(Projection::Field(index));
                    current_ty = current_field_type(&current_ty, field.as_str(), self.struct_info)
                        .map_err(|message| self.error(Some(span), message))?;
                }
                ysa_sema::PlaceProjection::Index(index) => {
                    let index = self.lower_place_index(index, current, local_ids)?;
                    let element =
                        match &current_ty {
                            Type::Slice { element, .. }
                            | Type::UnknownArray { element, .. }
                            | Type::FixedArray { element, .. } => Arc::clone(element),
                            _ => return Err(self.error(
                                Some(span),
                                format!(
                                    "index projection on non-indexable place `{}` with type `{}`",
                                    place.root,
                                    current_ty.display()
                                ),
                            )),
                        };
                    projections.push(Projection::Index(index));
                    current_ty = element.as_ref().clone();
                }
            }
        }

        Ok(Place { local, projections })
    }

    pub(super) fn lower_place_index(
        &mut self,
        expr: &'a Expr,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<PlaceIndex, MirLowerError> {
        if let Some(Constant::Int(value)) = constant_from_expr(expr) {
            return Ok(PlaceIndex::Const(value));
        }

        let operand = self.lower_expr_operand(expr, current, local_ids)?;
        Ok(match operand {
            Operand::Copy(Place { local, projections }) if projections.is_empty() => {
                PlaceIndex::Local(local)
            }
            operand => {
                let local = self.try_alloc_temp_local(expr.ty.clone(), Some(expr.span))?;
                self.push_statement(
                    *current,
                    Statement::Assign {
                        source: SourceInfo { span: expr.span },
                        target: Place {
                            local,
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::Use {
                            source: SourceInfo { span: expr.span },
                            ty: expr.ty.clone(),
                            operand,
                        },
                    },
                );
                PlaceIndex::Local(local)
            }
        })
    }

    pub(super) fn lower_expr_place(
        &mut self,
        expr: &'a Expr,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Place, MirLowerError> {
        Ok(match &expr.kind {
            ExprKind::Name(name) => Place {
                local: local_id_for_name(local_ids, name)
                    .map_err(|message| self.error(Some(expr.span), message))?,
                projections: PlaceProjections::new(),
            },
            ExprKind::Deref(base) => {
                let mut place = self.lower_expr_place(base, current, local_ids)?;
                place.projections.push(Projection::Deref);
                place
            }
            ExprKind::Field(base, field) => {
                let mut place = self.lower_expr_place(base, current, local_ids)?;
                let index = field_projection_index(&base.ty, field, self.struct_info)
                    .map_err(|message| self.error(Some(expr.span), message))?;
                place.projections.push(Projection::Field(index));
                place
            }
            ExprKind::SliceIndex(base, index) => {
                let mut place = self.lower_expr_place(base, current, local_ids)?;
                let index = self.lower_place_index(index, current, local_ids)?;
                place.projections.push(Projection::Index(index));
                place
            }
            _ => return Err(self.error(
                Some(expr.span),
                format!(
                    "CFG place lowering requires a place expression, found `{:?}` with type `{}`",
                    expr.kind,
                    expr.ty.display()
                ),
            )),
        })
    }
}
