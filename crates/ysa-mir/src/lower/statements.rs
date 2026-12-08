//! Statement lowering: bindings, assignments, and blocks.

use ysa_sema::{AsmDirection, AsmStmt};

use super::{
    BasicBlockId, Block, Expr, FunctionLowerer, GiveTarget, Local, LocalId, LocalIds,
    MirAsmDirection, MirAsmOperand, MirLowerError, Operand, Place, PlaceProjections, SourceInfo,
    Span, Statement, Stmt, Terminator,
};

impl<'a> FunctionLowerer<'a, '_> {
    pub(super) fn lower_block(
        &mut self,
        block: &'a Block,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        self.lower_block_with_give(block, current, local_ids, None)
    }

    pub(super) fn lower_block_with_give(
        &mut self,
        block: &'a Block,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        self.defer_scopes.push(Vec::new());
        for statement in &block.statements {
            if self.is_terminated(current) {
                break;
            }
            current = self.lower_statement(statement, current, local_ids, give_target)?;
        }
        if !self.is_terminated(current) {
            current = self.lower_current_scope_defers(current, local_ids, give_target)?;
        }
        self.defer_scopes.pop();
        Ok(current)
    }

    pub(super) fn lower_statement(
        &mut self,
        statement: &'a Stmt,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        match statement {
            Stmt::Asm(asm) => self.lower_asm_statement(asm, current, local_ids),
            Stmt::Bind {
                span,
                binding,
                value,
            } => self.lower_binding_statement(*span, binding, value, current, local_ids),
            Stmt::Assign {
                span,
                target,
                value,
            } => self.lower_assignment_statement(*span, target, value, current, local_ids),
            Stmt::Match { span, value, arms } => {
                self.lower_match_statement(*span, value, arms, current, local_ids, give_target)
            }
            Stmt::For(statement) => {
                self.lower_for_statement(statement, current, local_ids, give_target)
            }
            Stmt::While(statement) => {
                self.lower_while_statement(statement, current, local_ids, give_target)
            }
            Stmt::Defer { block, error_only } => {
                self.lower_defer_statement(block, *error_only, current)
            }
            Stmt::Break { label, span } => {
                self.lower_break_statement(label.as_ref(), *span, current, local_ids)
            }
            Stmt::Continue { label, span } => {
                self.lower_continue_statement(label.as_ref(), *span, current, local_ids)
            }
            Stmt::Give { span, value } => {
                self.lower_give_statement(*span, value.as_ref(), current, local_ids, give_target)
            }
            Stmt::Return { span, value } => {
                self.lower_return_statement(*span, value.as_ref(), current, local_ids)
            }
            Stmt::Discard(expr) | Stmt::Expr(expr) => {
                self.lower_eval_statement(expr, current, local_ids)
            }
        }
    }

    pub(super) fn lower_binding_statement(
        &mut self,
        span: Span,
        binding: &'a ysa_sema::Binding,
        value: &'a Expr,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        if binding.ty.is_compile_time_only() {
            return Ok(current);
        }
        self.require_runtime_type(&binding.ty, span)?;
        self.require_runtime_type(&value.ty, value.span)?;
        let local_id = LocalId(self.index_u32(self.locals.len(), "MIR local arena", Some(span))?);
        self.locals.push(Local {
            name: binding.name.clone(),
            definition_span: Some(binding.definition_span),
            ty: binding.ty.clone(),
            mutable: binding.mutable,
        });
        local_ids.insert(binding.name.clone(), local_id);
        let value = self.lower_rvalue_as(value, Some(&binding.ty), &mut current, local_ids)?;
        self.push_statement(
            current,
            Statement::Assign {
                source: SourceInfo { span },
                target: Place {
                    local: local_id,
                    projections: PlaceProjections::new(),
                },
                value,
            },
        );
        Ok(current)
    }

    pub(super) fn lower_assignment_statement(
        &mut self,
        span: Span,
        target: &'a ysa_sema::Place,
        value: &'a Expr,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        self.require_runtime_type(&target.ty, span)?;
        self.require_runtime_type(&value.ty, value.span)?;
        let value = self.lower_rvalue_as(value, Some(&target.ty), &mut current, local_ids)?;
        let target = self.lower_place(target, span, &mut current, local_ids)?;
        self.push_statement(
            current,
            Statement::Assign {
                source: SourceInfo { span },
                target,
                value,
            },
        );
        Ok(current)
    }

    /// Lowers typed inline assembly. `out`/`inout` targets are places; the
    /// resolved MIR place must be a direct local slot.
    fn lower_asm_statement(
        &mut self,
        asm: &'a AsmStmt,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        let mut operands = Vec::with_capacity(asm.operands.len());
        let mut current = current;
        for operand in &asm.operands {
            let direction = match operand.direction {
                AsmDirection::In => MirAsmDirection::In,
                AsmDirection::Out => MirAsmDirection::Out,
                AsmDirection::InOut => MirAsmDirection::InOut,
            };
            let writes = !matches!(direction, MirAsmDirection::In);
            let place = if writes {
                let place = self.lower_expr_place(&operand.value, &mut current, local_ids)?;
                if !place.projections.is_empty() {
                    return Err(self.error(
                        Some(asm.span),
                        "inline-assembly output targets must be simple locals",
                    ));
                }
                Some(place)
            } else {
                None
            };
            let value = match (&place, direction) {
                // Output-only operands name storage without reading its previous value.
                (Some(place), MirAsmDirection::Out) => Operand::Copy(place.clone()),
                _ => self.lower_expr_operand(&operand.value, &mut current, local_ids)?,
            };
            operands.push(MirAsmOperand {
                direction,
                register: operand.register.clone(),
                value,
                place,
            });
        }
        self.push_statement(
            current,
            Statement::Asm {
                source: SourceInfo { span: asm.span },
                template: asm.template.clone(),
                operands,
                clobbers: asm.clobbers.clone(),
                noreturn: asm.noreturn,
                contract: asm.contract,
            },
        );
        if asm.noreturn {
            self.set_terminator(
                current,
                Terminator::Unreachable {
                    source: SourceInfo { span: asm.span },
                },
            )?;
        }
        Ok(current)
    }
}
