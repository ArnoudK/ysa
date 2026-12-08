use ysa_sema::{BinaryOp, Expr, ExprKind, ForSource, Type};

use crate::{
    BasicBlockId, CompareOp, Constant, Local, LocalId, Operand, Place, PlaceProjections,
    Projection, Rvalue, SourceInfo, Statement, Terminator,
};

use super::{
    ForRangeLowering, FunctionLowerer, GiveTarget, LocalIds, LoopTarget, MirLowerError,
    place_clone_with_projection,
};

struct SliceLoopLocals {
    current: BasicBlockId,
    slice_place: Place,
    index_local: LocalId,
    item_local: LocalId,
    item_name: String,
    cond_local: LocalId,
}

impl<'a> FunctionLowerer<'a, '_> {
    fn initialize_slice_loop(
        &mut self,
        statement: &'a ysa_sema::ForStmt,
        value: &'a Expr,
        current: BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<SliceLoopLocals, MirLowerError> {
        let mut current = current;
        let source_operand = self.lower_value_operand(value, &mut current, local_ids)?;
        let Operand::Copy(slice_place) = source_operand else {
            return Err(self.error(
                Some(value.span),
                "slice for source must lower to a place-backed operand",
            ));
        };

        let index_local =
            LocalId(self.index_u32(self.locals.len(), "MIR local arena", Some(statement.span))?);
        self.locals.push(Local {
            name: if statement.bindings.len() == 2 {
                statement.bindings[0].name.clone()
            } else {
                format!("tmp{}", index_local.0)
            },
            definition_span: statement
                .bindings
                .first()
                .map(|binding| binding.definition_span),
            ty: Type::U64,
            mutable: false,
        });
        self.push_statement(
            current,
            Statement::Assign {
                source: SourceInfo {
                    span: statement.span,
                },
                target: Place {
                    local: index_local,
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Use {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    ty: Type::U64,
                    operand: Operand::Const(Constant::Int(0)),
                },
            },
        );

        let Some(item_binding) = statement.bindings.last() else {
            return Err(self.error(
                Some(statement.span),
                "slice for must have an item binding before MIR lowering",
            ));
        };
        let item_local = LocalId(self.index_u32(
            self.locals.len(),
            "MIR local arena",
            Some(item_binding.definition_span),
        )?);
        self.locals.push(Local {
            name: item_binding.name.clone(),
            definition_span: Some(item_binding.definition_span),
            ty: item_binding.ty.clone(),
            mutable: false,
        });

        let cond_local = self.try_alloc_temp_local(Type::Bool, Some(statement.span))?;
        Ok(SliceLoopLocals {
            current,
            slice_place,
            index_local,
            item_local,
            item_name: item_binding.name.clone(),
            cond_local,
        })
    }

    fn build_slice_loop_blocks(
        &mut self,
        statement: &'a ysa_sema::ForStmt,
        element_ty: &'a Type,
        locals: &SliceLoopLocals,
    ) -> Result<LoopBlocks, MirLowerError> {
        let SliceLoopLocals {
            current,
            slice_place,
            index_local,
            item_local,
            item_name: _,
            cond_local,
        } = locals;
        let update_block = self.try_alloc_block(Some(statement.span))?;
        let condition_block = self.try_alloc_block(Some(statement.span))?;
        let body_block = self.try_alloc_block(Some(statement.span))?;
        let join_block = self.try_alloc_block(Some(statement.span))?;

        self.set_terminator(
            *current,
            Terminator::Goto {
                target: condition_block,
            },
        )?;
        self.push_statement(
            condition_block,
            Statement::Assign {
                source: SourceInfo {
                    span: statement.span,
                },
                target: Place {
                    local: *cond_local,
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Compare {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    ty: Type::U64,
                    lhs: Operand::Copy(Place {
                        local: *index_local,
                        projections: PlaceProjections::new(),
                    }),
                    op: CompareOp::Lt,
                    rhs: Operand::Copy(place_clone_with_projection(
                        slice_place,
                        Projection::Field(0),
                    )),
                },
            },
        );
        self.set_terminator(
            condition_block,
            Terminator::Switch {
                source: SourceInfo {
                    span: statement.span,
                },
                discr: Operand::Copy(Place {
                    local: *cond_local,
                    projections: PlaceProjections::new(),
                }),
                arms: vec![(Constant::Bool(true), body_block)],
                otherwise: Some(join_block),
            },
        )?;
        self.push_statement(
            body_block,
            Statement::Assign {
                source: SourceInfo {
                    span: statement.span,
                },
                target: Place {
                    local: *item_local,
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::SliceIndex {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    element_ty: element_ty.clone(),
                    slice: Operand::Copy(slice_place.clone()),
                    index: Operand::Copy(Place {
                        local: *index_local,
                        projections: PlaceProjections::new(),
                    }),
                },
            },
        );
        Ok(LoopBlocks {
            update: update_block,
            condition: condition_block,
            body: body_block,
            join: join_block,
        })
    }
}

struct LoopBlocks {
    update: BasicBlockId,
    condition: BasicBlockId,
    body: BasicBlockId,
    join: BasicBlockId,
}

struct RangeLocals {
    current: BasicBlockId,
    loop_local: LocalId,
    end_local: LocalId,
    cond_local: LocalId,
    binding_name: String,
}

#[derive(Clone, Copy)]
struct RangeUpdateState {
    loop_local: LocalId,
    end_local: LocalId,
    cond_local: LocalId,
    update: BasicBlockId,
    condition: BasicBlockId,
    body: BasicBlockId,
    join: BasicBlockId,
    increment: Option<BasicBlockId>,
}

impl<'a> FunctionLowerer<'a, '_> {
    fn allocate_range_update_state(
        &mut self,
        span: ysa_diagnostics::Span,
        locals: (LocalId, LocalId, LocalId),
        inclusive: bool,
    ) -> Result<RangeUpdateState, MirLowerError> {
        let (loop_local, end_local, cond_local) = locals;
        Ok(RangeUpdateState {
            loop_local,
            end_local,
            cond_local,
            update: self.try_alloc_block(Some(span))?,
            condition: self.try_alloc_block(Some(span))?,
            body: self.try_alloc_block(Some(span))?,
            join: self.try_alloc_block(Some(span))?,
            increment: if inclusive {
                Some(self.try_alloc_block(Some(span))?)
            } else {
                None
            },
        })
    }

    pub(super) fn lower_while(
        &mut self,
        statement: &'a ysa_sema::WhileStmt,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        let condition_block = self.try_alloc_block(Some(statement.span))?;
        let body_block = self.try_alloc_block(Some(statement.span))?;
        let join_block = self.try_alloc_block(Some(statement.span))?;
        self.set_terminator(
            current,
            Terminator::Goto {
                target: condition_block,
            },
        )?;

        if matches!(statement.condition.kind, ExprKind::Bool(true)) {
            // `while true` leaves only through `break`, as sema assumes when it
            // reports code after such a loop as unreachable, so only `break`
            // edges enter the join block.
            self.set_terminator(condition_block, Terminator::Goto { target: body_block })?;
        } else {
            let mut condition_current = condition_block;
            let discr =
                self.lower_expr_operand(&statement.condition, &mut condition_current, local_ids)?;
            // The condition can add blocks (`and`/`or` branch), so the switch goes
            // on the block where the condition finished, not on its first block.
            self.set_terminator(
                condition_current,
                Terminator::Switch {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    discr,
                    arms: vec![(Constant::Bool(true), body_block)],
                    otherwise: Some(join_block),
                },
            )?;
        }

        let mut body_locals = local_ids.clone();
        self.loop_targets.push(LoopTarget {
            label: statement.label.as_ref().map(|(name, _)| name.clone()),
            break_block: join_block,
            continue_block: condition_block,
            defer_depth: self.defer_scopes.len(),
        });
        let body_end =
            self.lower_block_with_give(&statement.body, body_block, &mut body_locals, give_target)?;
        self.loop_targets.pop();
        if !self.is_terminated(body_end) {
            self.set_terminator(
                body_end,
                Terminator::Goto {
                    target: condition_block,
                },
            )?;
        }
        Ok(join_block)
    }

    pub(super) fn lower_for(
        &mut self,
        statement: &'a ysa_sema::ForStmt,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        match &statement.source {
            ForSource::Range {
                start,
                end,
                inclusive,
                ty,
            } => self.lower_for_range(
                ForRangeLowering {
                    statement,
                    start,
                    end,
                    inclusive: *inclusive,
                    ty,
                },
                current,
                local_ids,
                give_target,
            ),
            ForSource::Slice { value, element_ty } => self.lower_for_slice(
                statement,
                value,
                element_ty,
                current,
                local_ids,
                give_target,
            ),
        }
    }
}

impl<'a> FunctionLowerer<'a, '_> {
    fn initialize_range_loop(
        &mut self,
        statement: &'a ysa_sema::ForStmt,
        start: &'a Expr,
        end: &'a Expr,
        ty: &'a Type,
        current: BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<RangeLocals, MirLowerError> {
        let Some(binding) = statement.bindings.first() else {
            return Err(self.error(
                Some(statement.span),
                "range for must have a binding before MIR lowering",
            ));
        };
        let loop_local = LocalId(self.index_u32(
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
        let mut current = current;
        let start_operand = self.lower_value_operand(start, &mut current, local_ids)?;
        self.push_statement(
            current,
            Statement::Assign {
                source: SourceInfo {
                    span: statement.span,
                },
                target: Place {
                    local: loop_local,
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Use {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    ty: binding.ty.clone(),
                    operand: start_operand,
                },
            },
        );
        let end_local = self.try_alloc_temp_local(ty.clone(), Some(statement.span))?;
        let end_operand = self.lower_value_operand(end, &mut current, local_ids)?;
        self.push_statement(
            current,
            Statement::Assign {
                source: SourceInfo {
                    span: statement.span,
                },
                target: Place {
                    local: end_local,
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Use {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    ty: ty.clone(),
                    operand: end_operand,
                },
            },
        );
        let cond_local = self.try_alloc_temp_local(Type::Bool, Some(statement.span))?;
        Ok(RangeLocals {
            current,
            loop_local,
            end_local,
            cond_local,
            binding_name: binding.name.clone(),
        })
    }

    fn lower_range_update(
        &mut self,
        statement: &'a ysa_sema::ForStmt,
        ty: &'a Type,
        state: &RangeUpdateState,
    ) -> Result<(), MirLowerError> {
        if let Some(increment_block) = state.increment {
            self.push_statement(
                state.update,
                Statement::Assign {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    target: Place {
                        local: state.cond_local,
                        projections: PlaceProjections::new(),
                    },
                    value: Rvalue::Compare {
                        source: SourceInfo {
                            span: statement.span,
                        },
                        ty: ty.clone(),
                        lhs: Operand::Copy(Place {
                            local: state.loop_local,
                            projections: PlaceProjections::new(),
                        }),
                        op: CompareOp::Lt,
                        rhs: Operand::Copy(Place {
                            local: state.end_local,
                            projections: PlaceProjections::new(),
                        }),
                    },
                },
            );
            self.set_terminator(
                state.update,
                Terminator::Switch {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    discr: Operand::Copy(Place {
                        local: state.cond_local,
                        projections: PlaceProjections::new(),
                    }),
                    arms: vec![(Constant::Bool(true), increment_block)],
                    otherwise: Some(state.join),
                },
            )?;
        }
        let increment_target = state.increment.unwrap_or(state.update);
        self.push_statement(
            increment_target,
            Statement::Assign {
                source: SourceInfo {
                    span: statement.span,
                },
                target: Place {
                    local: state.loop_local,
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Binary {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    ty: ty.clone(),
                    lhs: Operand::Copy(Place {
                        local: state.loop_local,
                        projections: PlaceProjections::new(),
                    }),
                    op: BinaryOp::AddWrap,
                    rhs: Operand::Const(Constant::Int(1)),
                },
            },
        );
        self.set_terminator(
            increment_target,
            Terminator::Goto {
                target: state.condition,
            },
        )?;
        Ok(())
    }
    pub(super) fn lower_for_range(
        &mut self,
        range: ForRangeLowering<'a>,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        let ForRangeLowering {
            statement,
            start,
            end,
            inclusive,
            ty,
        } = range;
        let locals = self.initialize_range_loop(statement, start, end, ty, current, local_ids)?;
        let RangeLocals {
            current,
            loop_local,
            end_local,
            cond_local,
            binding_name,
        } = locals;
        let update_state = self.allocate_range_update_state(
            statement.span,
            (loop_local, end_local, cond_local),
            inclusive,
        )?;
        let RangeUpdateState {
            update: update_block,
            condition: condition_block,
            body: body_block,
            join: join_block,
            ..
        } = update_state;

        self.set_terminator(
            current,
            Terminator::Goto {
                target: condition_block,
            },
        )?;
        self.push_statement(
            condition_block,
            Statement::Assign {
                source: SourceInfo {
                    span: statement.span,
                },
                target: Place {
                    local: cond_local,
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Compare {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    ty: ty.clone(),
                    lhs: Operand::Copy(Place {
                        local: loop_local,
                        projections: PlaceProjections::new(),
                    }),
                    op: Self::range_compare_op(inclusive),
                    rhs: Operand::Copy(Place {
                        local: end_local,
                        projections: PlaceProjections::new(),
                    }),
                },
            },
        );
        self.set_terminator(
            condition_block,
            Terminator::Switch {
                source: SourceInfo {
                    span: statement.span,
                },
                discr: Operand::Copy(Place {
                    local: cond_local,
                    projections: PlaceProjections::new(),
                }),
                arms: vec![(Constant::Bool(true), body_block)],
                otherwise: Some(join_block),
            },
        )?;

        let mut body_locals = local_ids.clone();
        body_locals.insert(binding_name, loop_local);
        self.loop_targets.push(LoopTarget {
            label: statement.label.as_ref().map(|(name, _)| name.clone()),
            break_block: join_block,
            continue_block: update_block,
            defer_depth: self.defer_scopes.len(),
        });
        let body_end =
            self.lower_block_with_give(&statement.body, body_block, &mut body_locals, give_target)?;
        self.loop_targets.pop();
        if !self.is_terminated(body_end) {
            self.set_terminator(
                body_end,
                Terminator::Goto {
                    target: update_block,
                },
            )?;
        }
        self.lower_range_update(statement, ty, &update_state)?;
        Ok(join_block)
    }

    fn range_compare_op(inclusive: bool) -> CompareOp {
        if inclusive {
            CompareOp::Le
        } else {
            CompareOp::Lt
        }
    }

    pub(super) fn lower_for_slice(
        &mut self,
        statement: &'a ysa_sema::ForStmt,
        value: &'a Expr,
        element_ty: &'a Type,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        let locals = self.initialize_slice_loop(statement, value, current, local_ids)?;
        let blocks = self.build_slice_loop_blocks(statement, element_ty, &locals)?;
        let SliceLoopLocals {
            index_local,
            item_local,
            item_name,
            ..
        } = locals;
        let LoopBlocks {
            update: update_block,
            condition: condition_block,
            body: body_block,
            join: join_block,
        } = blocks;

        let mut body_locals = local_ids.clone();
        if statement.bindings.len() == 2 {
            body_locals.insert(statement.bindings[0].name.clone(), index_local);
        }
        body_locals.insert(item_name, item_local);
        self.loop_targets.push(LoopTarget {
            label: statement.label.as_ref().map(|(name, _)| name.clone()),
            break_block: join_block,
            continue_block: update_block,
            defer_depth: self.defer_scopes.len(),
        });
        let body_end =
            self.lower_block_with_give(&statement.body, body_block, &mut body_locals, give_target)?;
        self.loop_targets.pop();
        if !self.is_terminated(body_end) {
            self.set_terminator(
                body_end,
                Terminator::Goto {
                    target: update_block,
                },
            )?;
        }
        self.push_statement(
            update_block,
            Statement::Assign {
                source: SourceInfo {
                    span: statement.span,
                },
                target: Place {
                    local: index_local,
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Binary {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    ty: Type::U64,
                    lhs: Operand::Copy(Place {
                        local: index_local,
                        projections: PlaceProjections::new(),
                    }),
                    op: BinaryOp::AddWrap,
                    rhs: Operand::Const(Constant::Int(1)),
                },
            },
        );
        self.set_terminator(
            update_block,
            Terminator::Goto {
                target: condition_block,
            },
        )?;

        Ok(join_block)
    }
}
