//! Match-pattern lowering and pattern CFG tests.

use super::{
    BasicBlockId, CompareOp, Constant, Expr, FunctionLowerer, GiveTarget, Local, LocalId, LocalIds,
    MatchPattern, MirLowerError, Operand, PatternTargets, PatternTestContext, Place,
    PlaceProjections, Projection, Rvalue, SourceInfo, Span, Statement, Terminator, Type,
    current_field_type, field_projection_index, match_pattern_source_span,
    place_clone_with_projection, tag_variant_index_from_type, tag_variant_payload_index,
};

impl<'a> FunctionLowerer<'a, '_> {
    pub(super) fn lower_ordered_match(
        &mut self,
        span: Span,
        value: &'a Expr,
        arms: &'a [ysa_sema::MatchArm],
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        let value_operand = self.lower_expr_operand(value, &mut current, local_ids)?;
        let value_place = match value_operand {
            Operand::Copy(place) => place,
            operand @ Operand::Const(_) => {
                let local = self.try_alloc_temp_local(value.ty.clone(), Some(span))?;
                let place = Place {
                    local,
                    projections: PlaceProjections::new(),
                };
                self.push_statement(
                    current,
                    Statement::Assign {
                        source: SourceInfo { span },
                        target: place.clone(),
                        value: Rvalue::Use {
                            source: SourceInfo { span },
                            ty: value.ty.clone(),
                            operand,
                        },
                    },
                );
                place
            }
        };
        let mut join = None;
        let unmatched = self.try_alloc_block(Some(span))?;
        self.set_terminator(
            unmatched,
            Terminator::Unreachable {
                source: SourceInfo { span },
            },
        )?;
        let mut next = Some(unmatched);
        for arm in arms.iter().rev() {
            let arm_block = self.try_alloc_block(Some(span))?;
            let mut arm_locals = local_ids.clone();
            self.register_pattern_locals(&arm.pattern, &mut arm_locals)?;
            let arm_end =
                self.lower_block_with_give(&arm.block, arm_block, &mut arm_locals, give_target)?;
            if !self.is_terminated(arm_end) {
                let join_block = self.ensure_join_block(&mut join, span)?;
                self.set_terminator(arm_end, Terminator::Goto { target: join_block })?;
            }
            let matched = if let Some(guard) = &arm.guard {
                let guard_entry = self.try_alloc_block(Some(guard.span))?;
                let mut guard_end = guard_entry;
                let guard_value = self.lower_expr_operand(guard, &mut guard_end, &arm_locals)?;
                self.set_terminator(
                    guard_end,
                    Terminator::Switch {
                        source: SourceInfo { span: guard.span },
                        discr: guard_value,
                        arms: vec![(Constant::Bool(true), arm_block)],
                        otherwise: next,
                    },
                )?;
                guard_entry
            } else {
                arm_block
            };
            next = Some(self.lower_pattern_test(
                &arm.pattern,
                value_place.clone(),
                &value.ty,
                PatternTargets {
                    matched,
                    otherwise: next,
                },
                &arm_locals,
            )?);
        }
        if let Some(entry) = next {
            self.set_terminator(current, Terminator::Goto { target: entry })?;
        }
        Ok(join.unwrap_or(current))
    }

    pub(super) fn register_pattern_locals(
        &mut self,
        pattern: &MatchPattern,
        local_ids: &mut LocalIds,
    ) -> Result<(), MirLowerError> {
        match pattern {
            MatchPattern::Binding(binding) => {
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
                local_ids.insert(binding.name.clone(), local_id);
            }
            MatchPattern::OptionSome { payload, .. } => {
                self.register_pattern_locals(payload, local_ids)?;
            }
            MatchPattern::TagVariant {
                payload: Some(payload),
                ..
            } => self.register_pattern_locals(payload, local_ids)?,
            MatchPattern::Struct { fields, .. } => {
                for field in fields {
                    self.register_pattern_locals(&field.pattern, local_ids)?;
                }
            }
            MatchPattern::Wildcard(_)
            | MatchPattern::Int(_, _)
            | MatchPattern::IntRange { .. }
            | MatchPattern::Bool(_, _)
            | MatchPattern::String(_, _)
            | MatchPattern::TagVariant { payload: None, .. }
            | MatchPattern::OptionNone(_) => {}
        }
        Ok(())
    }

    pub(super) fn lower_pattern_test(
        &mut self,
        pattern: &MatchPattern,
        place: Place,
        ty: &Type,
        targets: PatternTargets,
        local_ids: &LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        let span = match_pattern_source_span(pattern);
        match pattern {
            MatchPattern::Wildcard(_) => {
                let entry = self.try_alloc_block(Some(span))?;
                self.set_terminator(
                    entry,
                    Terminator::Goto {
                        target: targets.matched,
                    },
                )?;
                Ok(entry)
            }
            MatchPattern::Binding(binding) => {
                self.lower_binding_pattern_test(binding, place, span, targets, local_ids)
            }
            MatchPattern::Int(value, _) => self.lower_constant_pattern_test(
                span,
                Operand::Copy(place),
                Constant::Int(*value),
                targets.matched,
                targets.otherwise,
            ),
            MatchPattern::Bool(value, _) => self.lower_constant_pattern_test(
                span,
                Operand::Copy(place),
                Constant::Bool(*value),
                targets.matched,
                targets.otherwise,
            ),
            MatchPattern::String(value, _) => self.lower_constant_pattern_test(
                span,
                Operand::Copy(place),
                Constant::String(value.clone()),
                targets.matched,
                targets.otherwise,
            ),
            MatchPattern::IntRange {
                start,
                end,
                inclusive,
                ..
            } => self.lower_integer_range_test(
                span,
                ty,
                Operand::Copy(place),
                *start,
                *end,
                *inclusive,
                targets.matched,
                targets.otherwise,
            ),
            MatchPattern::OptionNone(_) => self.lower_constant_pattern_test(
                span,
                Operand::Copy(place_clone_with_projection(&place, Projection::Field(0))),
                Constant::Bool(false),
                targets.matched,
                targets.otherwise,
            ),
            MatchPattern::OptionSome { payload, .. } => {
                let Type::Option(inner) = ty else {
                    return Err(self.error(Some(span), "option pattern has non-option MIR type"));
                };
                let payload_entry = self.lower_pattern_test(
                    payload,
                    place_clone_with_projection(&place, Projection::Field(1)),
                    inner,
                    targets,
                    local_ids,
                )?;
                self.lower_constant_pattern_test(
                    span,
                    Operand::Copy(place_clone_with_projection(&place, Projection::Field(0))),
                    Constant::Bool(true),
                    payload_entry,
                    targets.otherwise,
                )
            }
            MatchPattern::TagVariant { name, payload, .. } => self.lower_tag_pattern_test(
                name,
                payload.as_deref(),
                span,
                PatternTestContext {
                    place: &place,
                    ty,
                    targets,
                    local_ids,
                },
            ),
            MatchPattern::Struct { fields, .. } => self.lower_struct_pattern_test(
                fields,
                PatternTestContext {
                    place: &place,
                    ty,
                    targets,
                    local_ids,
                },
            ),
        }
    }

    pub(super) fn lower_binding_pattern_test(
        &mut self,
        binding: &ysa_sema::Binding,
        place: Place,
        span: Span,
        targets: PatternTargets,
        local_ids: &LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        let entry = self.try_alloc_block(Some(span))?;
        let local = local_ids.get(&binding.name).ok_or_else(|| {
            self.error(
                Some(binding.definition_span),
                format!("pattern binding `{}` has no MIR local", binding.name),
            )
        })?;
        self.push_statement(
            entry,
            Statement::Assign {
                source: SourceInfo { span },
                target: Place {
                    local,
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Use {
                    source: SourceInfo { span },
                    ty: binding.ty.clone(),
                    operand: Operand::Copy(place),
                },
            },
        );
        self.set_terminator(
            entry,
            Terminator::Goto {
                target: targets.matched,
            },
        )?;
        Ok(entry)
    }

    pub(super) fn lower_tag_pattern_test(
        &mut self,
        name: &str,
        payload: Option<&MatchPattern>,
        span: Span,
        context: PatternTestContext<'_>,
    ) -> Result<BasicBlockId, MirLowerError> {
        let constant = match (context.ty, name) {
            (Type::ErrorUnion { .. }, "err") => Constant::Bool(false),
            (Type::ErrorUnion { .. }, "ok") => Constant::Bool(true),
            (Type::ErrorUnion { .. }, _) => {
                return Err(self.error(
                    Some(span),
                    format!(
                        "variant `{name}` is not defined on `{}`",
                        context.ty.display()
                    ),
                ));
            }
            _ => Constant::Int(i64::from(
                tag_variant_index_from_type(context.ty, name, self.struct_info)
                    .map_err(|message| self.error(Some(span), message))?,
            )),
        };
        let payload_entry = if let Some(payload) = payload {
            let payload_index = tag_variant_payload_index(context.ty, name, self.struct_info)
                .map_err(|message| self.error(Some(span), message))?;
            let payload_ty = match (context.ty, name) {
                (Type::ErrorUnion { error, .. }, "err") => error.as_ref().clone(),
                (Type::ErrorUnion { payload, .. }, "ok") => payload.as_ref().clone(),
                _ => current_field_type(context.ty, name, self.struct_info)
                    .map_err(|message| self.error(Some(span), message))?,
            };
            self.lower_pattern_test(
                payload,
                place_clone_with_projection(context.place, Projection::Field(payload_index)),
                &payload_ty,
                context.targets,
                context.local_ids,
            )?
        } else {
            context.targets.matched
        };
        self.lower_constant_pattern_test(
            span,
            Operand::Copy(place_clone_with_projection(
                context.place,
                Projection::Field(0),
            )),
            constant,
            payload_entry,
            context.targets.otherwise,
        )
    }

    pub(super) fn lower_struct_pattern_test(
        &mut self,
        fields: &[ysa_sema::StructPatternField],
        context: PatternTestContext<'_>,
    ) -> Result<BasicBlockId, MirLowerError> {
        let mut success = context.targets.matched;
        for field in fields.iter().rev() {
            let index = field_projection_index(context.ty, &field.name, self.struct_info)
                .map_err(|message| self.error(Some(field.name_span), message))?;
            let field_ty = current_field_type(context.ty, &field.name, self.struct_info)
                .map_err(|message| self.error(Some(field.name_span), message))?;
            success = self.lower_pattern_test(
                &field.pattern,
                place_clone_with_projection(context.place, Projection::Field(index)),
                &field_ty,
                PatternTargets {
                    matched: success,
                    otherwise: context.targets.otherwise,
                },
                context.local_ids,
            )?;
        }
        Ok(success)
    }

    pub(super) fn lower_constant_pattern_test(
        &mut self,
        span: Span,
        discr: Operand,
        constant: Constant,
        matched: BasicBlockId,
        otherwise: Option<BasicBlockId>,
    ) -> Result<BasicBlockId, MirLowerError> {
        let entry = self.try_alloc_block(Some(span))?;
        self.set_terminator(
            entry,
            Terminator::Switch {
                source: SourceInfo { span },
                discr,
                arms: vec![(constant, matched)],
                otherwise,
            },
        )?;
        Ok(entry)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "range-test lowering carries both boundaries and its two CFG successors"
    )]
    pub(super) fn lower_integer_range_test(
        &mut self,
        span: Span,
        value_ty: &Type,
        discr: Operand,
        start: i64,
        end: i64,
        inclusive: bool,
        matched: BasicBlockId,
        otherwise: Option<BasicBlockId>,
    ) -> Result<BasicBlockId, MirLowerError> {
        let lower_test = self.try_alloc_block(Some(span))?;
        let upper_test = self.try_alloc_block(Some(span))?;
        let lower_result = self.try_alloc_temp_local(Type::Bool, Some(span))?;
        let upper_result = self.try_alloc_temp_local(Type::Bool, Some(span))?;
        let bool_place = |local| Place {
            local,
            projections: PlaceProjections::new(),
        };

        self.push_statement(
            lower_test,
            Statement::Assign {
                source: SourceInfo { span },
                target: bool_place(lower_result),
                value: Rvalue::Compare {
                    source: SourceInfo { span },
                    ty: value_ty.clone(),
                    lhs: Operand::Const(Constant::Int(start)),
                    op: CompareOp::Le,
                    rhs: discr.clone(),
                },
            },
        );
        self.set_terminator(
            lower_test,
            Terminator::Switch {
                source: SourceInfo { span },
                discr: Operand::Copy(bool_place(lower_result)),
                arms: vec![(Constant::Bool(true), upper_test)],
                otherwise,
            },
        )?;

        self.push_statement(
            upper_test,
            Statement::Assign {
                source: SourceInfo { span },
                target: bool_place(upper_result),
                value: Rvalue::Compare {
                    source: SourceInfo { span },
                    ty: value_ty.clone(),
                    lhs: discr,
                    op: if inclusive {
                        CompareOp::Le
                    } else {
                        CompareOp::Lt
                    },
                    rhs: Operand::Const(Constant::Int(end)),
                },
            },
        );
        self.set_terminator(
            upper_test,
            Terminator::Switch {
                source: SourceInfo { span },
                discr: Operand::Copy(bool_place(upper_result)),
                arms: vec![(Constant::Bool(true), matched)],
                otherwise,
            },
        )?;
        Ok(lower_test)
    }
}
