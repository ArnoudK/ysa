use super::{
    BasicBlockId, CatchOperandLowering, Constant, Expr, FunctionLowerer, GiveTarget, Local,
    LocalId, LocalIds, MirLowerError, Operand, PayloadSwitchLowering, Place, PlaceProjections,
    Projection, Rvalue, SourceInfo, Span, Statement, Terminator, Type, place_clone_with_projection,
    place_with_projection,
};

impl<'a> FunctionLowerer<'a, '_> {
    fn lower_payload_switch(
        &mut self,
        payload_switch: PayloadSwitchLowering<'a>,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<(Place, LocalId, BasicBlockId, BasicBlockId), MirLowerError> {
        let PayloadSwitchLowering {
            span,
            source,
            payload_ty,
            payload_field,
            source_description,
        } = payload_switch;
        let source = self.lower_expr_operand(source, current, local_ids)?;
        let Operand::Copy(source_place) = source else {
            return Err(self.error(
                Some(span),
                format!("{source_description} source must lower to a place-backed operand"),
            ));
        };
        let result_local = self.try_alloc_temp_local(payload_ty.clone(), Some(span))?;
        let success_block = self.try_alloc_block(Some(span))?;
        let fallback_block = self.try_alloc_block(Some(span))?;
        let join_block = self.try_alloc_block(Some(span))?;
        self.set_terminator(
            *current,
            Terminator::Switch {
                source: SourceInfo { span },
                discr: Operand::Copy(place_clone_with_projection(
                    &source_place,
                    Projection::Field(0),
                )),
                arms: vec![(Constant::Bool(true), success_block)],
                otherwise: Some(fallback_block),
            },
        )?;
        self.push_statement(
            success_block,
            Statement::Assign {
                source: SourceInfo { span },
                target: Place {
                    local: result_local,
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Use {
                    source: SourceInfo { span },
                    ty: payload_ty,
                    operand: Operand::Copy(place_clone_with_projection(
                        &source_place,
                        Projection::Field(payload_field),
                    )),
                },
            },
        );
        self.set_terminator(success_block, Terminator::Goto { target: join_block })?;
        Ok((source_place, result_local, fallback_block, join_block))
    }

    pub(super) fn lower_try_operand(
        &mut self,
        span: Span,
        inner: &'a Expr,
        payload_ty: Type,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Operand, MirLowerError> {
        let (source_place, result_local, err_block, join_block) = self.lower_payload_switch(
            PayloadSwitchLowering {
                span,
                source: inner,
                payload_ty,
                payload_field: 2,
                source_description: "error union `try`",
            },
            current,
            local_ids,
        )?;

        let return_local = self.try_alloc_temp_local(self.return_type.clone(), Some(span))?;
        self.push_statement(
            err_block,
            Statement::Assign {
                source: SourceInfo { span },
                target: Place {
                    local: return_local,
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Variant {
                    source: SourceInfo { span },
                    ty: self.return_type.clone(),
                    variant_index: 0,
                    payload: Some(Operand::Copy(place_with_projection(
                        source_place,
                        Projection::Field(1),
                    ))),
                },
            },
        );
        let mut err_locals = local_ids.clone();
        let err_exit = self.lower_defers_from(err_block, &mut err_locals, 0, true)?;
        self.set_terminator(
            err_exit,
            Terminator::Return {
                source: Some(SourceInfo { span }),
                value: Some(Operand::Copy(Place {
                    local: return_local,
                    projections: PlaceProjections::new(),
                })),
            },
        )?;
        *current = join_block;
        Ok(Operand::Copy(Place {
            local: result_local,
            projections: PlaceProjections::new(),
        }))
    }

    pub(super) fn lower_catch_operand(
        &mut self,
        catch: CatchOperandLowering<'a>,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Operand, MirLowerError> {
        let CatchOperandLowering {
            span,
            source,
            binding,
            block,
            payload_ty,
        } = catch;
        let void_payload = payload_ty == Type::Unit;
        let (source_place, result_local, err_block, join_block) = self.lower_payload_switch(
            PayloadSwitchLowering {
                span,
                source,
                payload_ty,
                payload_field: 2,
                source_description: "error union `catch`",
            },
            current,
            local_ids,
        )?;
        if void_payload {
            // A `void` catch block ends with a bare `give`, which carries no
            // value; the result is the union's empty payload slot.
            self.push_statement(
                err_block,
                Statement::Assign {
                    source: SourceInfo { span },
                    target: Place {
                        local: result_local,
                        projections: PlaceProjections::new(),
                    },
                    value: Rvalue::Use {
                        source: SourceInfo { span },
                        ty: Type::Unit,
                        operand: Operand::Copy(place_clone_with_projection(
                            &source_place,
                            Projection::Field(2),
                        )),
                    },
                },
            );
        }

        let mut err_locals = local_ids.clone();
        if let Some(binding) = binding {
            let local_id = LocalId(self.index_u32(
                self.locals.len(),
                "MIR local arena",
                Some(binding.definition_span),
            )?);
            self.locals.push(Local {
                name: binding.name.clone(),
                definition_span: Some(binding.definition_span),
                ty: binding.ty.clone(),
                mutable: false,
            });
            err_locals.insert(binding.name.clone(), local_id);
            self.push_statement(
                err_block,
                Statement::Assign {
                    source: SourceInfo { span },
                    target: Place {
                        local: local_id,
                        projections: PlaceProjections::new(),
                    },
                    value: Rvalue::Use {
                        source: SourceInfo { span },
                        ty: binding.ty.clone(),
                        operand: Operand::Copy(place_with_projection(
                            source_place,
                            Projection::Field(1),
                        )),
                    },
                },
            );
        }
        let err_end = self.lower_block_with_give(
            block,
            err_block,
            &mut err_locals,
            Some(GiveTarget {
                local: result_local,
                block: join_block,
                defer_depth: self.defer_scopes.len(),
            }),
        )?;
        if !self.is_terminated(err_end) {
            self.set_terminator(err_end, Terminator::Goto { target: join_block })?;
        }
        *current = join_block;
        Ok(Operand::Copy(Place {
            local: result_local,
            projections: PlaceProjections::new(),
        }))
    }

    pub(super) fn lower_orelse_operand(
        &mut self,
        span: Span,
        source: &'a Expr,
        fallback: &'a Expr,
        payload_ty: &Type,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Operand, MirLowerError> {
        let (_source_place, result_local, none_block, join_block) = self.lower_payload_switch(
            PayloadSwitchLowering {
                span,
                source,
                payload_ty: payload_ty.clone(),
                payload_field: 1,
                source_description: "option `orelse`",
            },
            current,
            local_ids,
        )?;

        let mut none_current = none_block;
        let fallback_value =
            self.lower_expr_operand_as(fallback, Some(payload_ty), &mut none_current, local_ids)?;
        self.push_statement(
            none_current,
            Statement::Assign {
                source: SourceInfo { span },
                target: Place {
                    local: result_local,
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Use {
                    source: SourceInfo { span },
                    ty: payload_ty.clone(),
                    operand: fallback_value,
                },
            },
        );
        if !self.is_terminated(none_current) {
            self.set_terminator(none_current, Terminator::Goto { target: join_block })?;
        }
        *current = join_block;
        Ok(Operand::Copy(Place {
            local: result_local,
            projections: PlaceProjections::new(),
        }))
    }
}
