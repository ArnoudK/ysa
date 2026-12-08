//! Control-flow statement lowering: loops, labels, defers, returns.

use super::{
    BasicBlockId, Block, Expr, FunctionLowerer, GiveTarget, LocalIds, LoopTarget, MirLowerError,
    Operand, Place, PlaceProjections, Rvalue, SourceInfo, Span, Statement, Terminator, Type,
    for_stmt_is_mir_lowerable, source_info_or_default, value_source_span,
};

impl<'a> FunctionLowerer<'a, '_> {
    pub(super) fn lower_match_statement(
        &mut self,
        span: Span,
        value: &'a Expr,
        arms: &'a [ysa_sema::MatchArm],
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        if value.ty.is_compile_time_only() {
            return Ok(current);
        }
        self.require_runtime_type(&value.ty, span)?;
        self.lower_ordered_match(span, value, arms, current, local_ids, give_target)
    }

    pub(super) fn lower_for_statement(
        &mut self,
        for_statement: &'a ysa_sema::ForStmt,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        if !for_stmt_is_mir_lowerable(for_statement) {
            return Err(self.error(
                Some(for_statement.span),
                "for loop contains a type that cannot be lowered to MIR",
            ));
        }
        self.lower_for(for_statement, current, local_ids, give_target)
    }

    pub(super) fn lower_while_statement(
        &mut self,
        while_statement: &'a ysa_sema::WhileStmt,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        self.require_runtime_type(&while_statement.condition.ty, while_statement.span)?;
        self.lower_while(while_statement, current, local_ids, give_target)
    }

    pub(super) fn lower_defer_statement(
        &mut self,
        block: &'a Block,
        error_only: bool,
        current: BasicBlockId,
    ) -> Result<BasicBlockId, MirLowerError> {
        let Some(scope) = self.defer_scopes.last_mut() else {
            return Err(self.error(Some(self.definition_span), "defer has no enclosing scope"));
        };
        scope.push((block, error_only));
        Ok(current)
    }

    pub(super) fn resolve_loop_target(
        &self,
        label: Option<&(String, Span)>,
        span: Span,
    ) -> Result<LoopTarget, MirLowerError> {
        match label {
            None => self
                .loop_targets
                .last()
                .cloned()
                .ok_or_else(|| self.error(Some(span), "`break` outside of a loop")),
            Some((name, _)) => self
                .loop_targets
                .iter()
                .rev()
                .find(|target| target.label.as_deref() == Some(name.as_str()))
                .cloned()
                .ok_or_else(|| {
                    self.error(Some(span), format!("no enclosing loop is named `{name}`"))
                }),
        }
    }

    pub(super) fn lower_break_statement(
        &mut self,
        label: Option<&(String, Span)>,
        span: Span,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        let target = self.resolve_loop_target(label, span)?;
        current = self.lower_defers_from(current, local_ids, target.defer_depth, false)?;
        self.set_terminator(
            current,
            Terminator::Goto {
                target: target.break_block,
            },
        )?;
        Ok(current)
    }

    pub(super) fn lower_continue_statement(
        &mut self,
        label: Option<&(String, Span)>,
        span: Span,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        let target = self.resolve_loop_target(label, span)?;
        current = self.lower_defers_from(current, local_ids, target.defer_depth, false)?;
        self.set_terminator(
            current,
            Terminator::Goto {
                target: target.continue_block,
            },
        )?;
        Ok(current)
    }

    /// Lowers `give`. A bare `give` ends a `void` block, whose target holds
    /// no value, so only the jump is emitted.
    pub(super) fn lower_give_statement(
        &mut self,
        span: Span,
        value: Option<&'a Expr>,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        let Some(give_target) = give_target else {
            return Err(self.error(Some(span), "give has no enclosing value target"));
        };
        if let Some(value) = value {
            let target_local = give_target.local;
            let target_ty = self.locals[target_local.0 as usize].ty.clone();
            let value = self.lower_rvalue_as(value, Some(&target_ty), &mut current, local_ids)?;
            self.push_statement(
                current,
                Statement::Assign {
                    source: SourceInfo {
                        span: value_source_span(&value),
                    },
                    target: Place {
                        local: target_local,
                        projections: PlaceProjections::new(),
                    },
                    value,
                },
            );
        }
        current = self.lower_defers_from(current, local_ids, give_target.defer_depth, false)?;
        self.set_terminator(
            current,
            Terminator::Goto {
                target: give_target.block,
            },
        )?;
        Ok(current)
    }

    pub(super) fn lower_return_statement(
        &mut self,
        span: Option<Span>,
        value: Option<&'a Expr>,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        let return_type = self.return_type.clone();
        let value = if value.is_none()
            && let Type::ErrorUnion { payload, .. } = &return_type
            && payload.as_ref() == &Type::Unit
        {
            let ok_local = self.try_alloc_temp_local(return_type.clone(), span)?;
            let variant = Rvalue::Variant {
                source: source_info_or_default(span),
                ty: return_type.clone(),
                variant_index: 1,
                payload: None,
            };
            self.push_statement(
                current,
                Statement::Assign {
                    source: SourceInfo {
                        span: value_source_span(&variant),
                    },
                    target: Place {
                        local: ok_local,
                        projections: PlaceProjections::new(),
                    },
                    value: variant,
                },
            );
            Some(Operand::Copy(Place {
                local: ok_local,
                projections: PlaceProjections::new(),
            }))
        } else {
            value
                .map(|expr| {
                    self.require_runtime_type(&expr.ty, expr.span)?;
                    self.lower_value_operand_as(expr, Some(&return_type), &mut current, local_ids)
                })
                .transpose()?
        };
        let value = value
            .map(|operand| -> Result<_, MirLowerError> {
                let return_local = self.try_alloc_temp_local(return_type.clone(), span)?;
                self.push_statement(
                    current,
                    Statement::Assign {
                        source: source_info_or_default(span),
                        target: Place {
                            local: return_local,
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::Use {
                            source: source_info_or_default(span),
                            ty: return_type.clone(),
                            operand,
                        },
                    },
                );
                Ok(Operand::Copy(Place {
                    local: return_local,
                    projections: PlaceProjections::new(),
                }))
            })
            .transpose()?;
        self.lower_return_cleanup(span, value, current, local_ids)
    }

    fn lower_return_cleanup(
        &mut self,
        span: Option<Span>,
        value: Option<Operand>,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        if matches!(self.return_type, Type::ErrorUnion { .. })
            && self
                .defer_scopes
                .iter()
                .flatten()
                .any(|(_, error_only)| *error_only)
            && let Some(Operand::Copy(place)) = &value
        {
            let success = self.try_alloc_block(span)?;
            let failure = self.try_alloc_block(span)?;
            self.set_terminator(
                current,
                Terminator::Switch {
                    source: source_info_or_default(span),
                    discr: Operand::Copy(super::place_clone_with_projection(
                        place,
                        super::Projection::Field(0),
                    )),
                    arms: vec![(super::Constant::Bool(true), success)],
                    otherwise: Some(failure),
                },
            )?;
            let mut error_locals = local_ids.clone();
            let error_exit = self.lower_defers_from(failure, &mut error_locals, 0, true)?;
            self.set_terminator(
                error_exit,
                Terminator::Return {
                    source: span.map(|span| SourceInfo { span }),
                    value: value.clone(),
                },
            )?;
            current = success;
        }
        current = self.lower_defers_from(current, local_ids, 0, false)?;
        self.set_terminator(
            current,
            Terminator::Return {
                source: span.map(|span| SourceInfo { span }),
                value,
            },
        )?;
        Ok(current)
    }

    pub(super) fn lower_eval_statement(
        &mut self,
        expr: &'a Expr,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        if expr.ty.is_compile_time_only() {
            return Ok(current);
        }
        self.require_runtime_type(&expr.ty, expr.span)?;
        let value = self.lower_rvalue(expr, &mut current, local_ids)?;
        self.push_statement(
            current,
            Statement::Eval {
                source: SourceInfo { span: expr.span },
                value,
            },
        );
        Ok(current)
    }

    pub(super) fn lower_current_scope_defers(
        &mut self,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        let Some(scope) = self.defer_scopes.last() else {
            return Ok(current);
        };
        let defers = scope
            .iter()
            .rev()
            .filter(|(_, error_only)| !error_only)
            .map(|(block, _)| *block)
            .collect::<Vec<_>>();
        self.lower_defer_blocks(&defers, current, local_ids, give_target)
    }

    pub(super) fn lower_defers_from(
        &mut self,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        start_depth: usize,
        error_exit: bool,
    ) -> Result<BasicBlockId, MirLowerError> {
        let defers = self
            .defer_scopes
            .iter()
            .skip(start_depth)
            .rev()
            .flat_map(|scope| scope.iter().rev())
            .filter(|(_, error_only)| error_exit || !error_only)
            .map(|(block, _)| *block)
            .collect::<Vec<_>>();
        self.lower_defer_blocks(&defers, current, local_ids, None)
    }

    pub(super) fn lower_defer_blocks(
        &mut self,
        defers: &[&'a Block],
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        for block in defers {
            if self.is_terminated(current) {
                break;
            }
            current = self.lower_block_with_give(block, current, local_ids, give_target)?;
        }
        Ok(current)
    }
}
