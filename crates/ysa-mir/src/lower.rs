use crate::{
    BasicBlock, BasicBlockId, CompareOp, Constant, FunctionId, Local, LocalId, MirAggregateKind,
    MirFunction, MirModule, MirStruct, MirStructTable, Operand, Place, PlaceIndex,
    PlaceProjections, Projection, Rvalue, SourceInfo, Statement, Terminator,
};
use std::collections::HashMap;
use std::sync::Arc;

use ysa_diagnostics::Span;
use ysa_sema::{
    AggregateKey, AggregateKind, AggregateType, AllocatorKind, Block, CompareOp as SemaCompareOp,
    Expr, ExprKind, ForSource, MatchPattern, ParamMode, SemanticModule, Stmt, Type,
};

mod calls;
mod cfg;
mod control;
mod error;
mod finish;
mod gc_threads;
#[path = "helpers.rs"]
mod helpers;
mod payloads;
mod state;
mod values;
pub use error::MirLowerError;
use error::{lower_error, try_index_u32};
use finish::finish_lowered_function;
use helpers::{
    build_struct_shapes, collect_function_ids, collect_gc_enabled_procs,
    collect_mir_lowering_inputs, collect_runtime_proc_param_types, compare_operand_type,
    constant_from_expr, constant_from_expr_with_hint, contextual_operand_type, current_field_type,
    expr_can_lower_to_operand, field_projection_index, for_stmt_is_mir_lowerable,
    is_mir_lowerable_type, local_id_for_name, lower_compare_op, lower_simple_operand_with_hint,
    struct_field_order, tag_variant_index_from_type, tag_variant_payload_index, value_source_span,
};
use state::{
    BasicBlockDraft, CatchOperandLowering, ForRangeLowering, FunctionIds, FunctionLowerer,
    GiveTarget, LocalIds, LoopTarget, PayloadSwitchLowering, RuntimeProc, StructLoweringInfo,
    StructLoweringTable, place_clone_with_projection, place_with_projection,
    proc_ref_constant_from_expr,
};

fn source_info_or_default(span: Option<Span>) -> SourceInfo {
    span.map_or(
        SourceInfo {
            span: Span::new(0, 0),
        },
        |span| SourceInfo { span },
    )
}

fn match_pattern_source_span(pattern: &MatchPattern) -> Span {
    match pattern {
        MatchPattern::Wildcard(span)
        | MatchPattern::Int(_, span)
        | MatchPattern::Bool(_, span)
        | MatchPattern::String(_, span)
        | MatchPattern::OptionNone(span)
        | MatchPattern::OptionSome { span, .. }
        | MatchPattern::TagVariant { span, .. }
        | MatchPattern::Struct { span, .. }
        | MatchPattern::IntRange { span, .. } => *span,
        MatchPattern::Binding(binding) => binding.definition_span,
    }
}

#[derive(Clone, Copy)]
struct PatternTargets {
    matched: BasicBlockId,
    otherwise: Option<BasicBlockId>,
}

#[derive(Clone, Copy)]
struct PatternTestContext<'a> {
    place: &'a Place,
    ty: &'a Type,
    targets: PatternTargets,
    local_ids: &'a LocalIds,
}

fn proc_ref_rvalue(
    expr: &Expr,
    expected_ty: Option<&Type>,
    function_ids: &FunctionIds,
) -> Option<Rvalue> {
    proc_ref_constant_from_expr(expr, function_ids).map(|constant| Rvalue::Use {
        source: SourceInfo { span: expr.span },
        ty: contextual_operand_type(expr, expected_ty),
        operand: Operand::Const(constant),
    })
}

/// Performs the MIR `lower_to_mir` operation.
///
/// # Errors
///
/// Returns a structured, source-associated error when semantic input cannot be represented in MIR.
pub fn lower_to_mir(module: &SemanticModule) -> Result<MirModule, MirLowerError> {
    lower_to_mir_with_imports(module, std::iter::empty())
}

/// Performs the MIR `lower_to_mir_with_imports` operation.
///
/// # Errors
///
/// Returns a structured, source-associated error when any reachable procedure cannot be lowered.
pub fn lower_to_mir_with_imports<'a>(
    module: &'a SemanticModule,
    imported_modules: impl IntoIterator<Item = &'a SemanticModule>,
) -> Result<MirModule, MirLowerError> {
    let source_path = match &module.module_key {
        ysa_sema::ModuleKey::SourcePath(path) => Some(path.to_string()),
        _ => None,
    };
    let (struct_info, procs) =
        collect_mir_lowering_inputs(std::iter::once(module).chain(imported_modules))?;
    let function_ids = collect_function_ids(&procs, source_path.as_deref())?;
    let gc_enabled_procs = collect_gc_enabled_procs(&procs, &function_ids);
    let runtime_proc_param_types = collect_runtime_proc_param_types(&procs);
    let functions = procs
        .iter()
        .map(|proc| {
            lower_function_to_mir(
                *proc,
                source_path.as_deref(),
                &struct_info,
                &gc_enabled_procs,
                &runtime_proc_param_types,
                &function_ids,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(MirModule {
        source_path,
        line_starts: vec![0],
        structs: build_struct_shapes(struct_info),
        functions,
    })
}

fn lower_function_to_mir(
    runtime_proc: RuntimeProc<'_>,
    source_path: Option<&str>,
    struct_info: &StructLoweringTable,
    gc_enabled_procs: &[bool],
    runtime_proc_param_types: &[Vec<&Type>],
    function_ids: &FunctionIds,
) -> Result<MirFunction, MirLowerError> {
    let RuntimeProc {
        module_id,
        proc,
        export: _,
    } = runtime_proc;
    let mut local_ids = LocalIds::new();
    let function = proc.canonical_path.mangle();
    let function_span = Some(proc.source_name.span);
    let function_id = function_ids
        .get_proc(
            module_id,
            proc.decl_id,
            proc.canonical_path.instantiation.as_ref(),
        )
        .ok_or_else(|| {
            lower_error(
                source_path,
                function_span,
                Some(function.as_str()),
                "procedure has no registered MIR function identifier",
            )
        })?;
    let gc_enabled = gc_enabled_procs
        .get(function_id.0 as usize)
        .copied()
        .ok_or_else(|| {
            lower_error(
                source_path,
                function_span,
                Some(function.as_str()),
                "procedure GC classification is missing for its function identity",
            )
        })?;
    let mut lowerer = FunctionLowerer {
        source_path,
        function: &function,
        struct_info,
        gc_enabled_procs,
        runtime_proc_param_types,
        function_ids,
        return_type: proc.return_type.clone(),
        locals: proc
            .params
            .iter()
            .filter(|param| param.mode == ParamMode::Runtime)
            .enumerate()
            .map(|(index, param)| {
                let id = LocalId(try_index_u32(
                    index,
                    "MIR local arena",
                    source_path,
                    Some(param.binding.definition_span),
                    Some(function.as_str()),
                )?);
                local_ids.insert(param.binding.name.clone(), id);
                Ok(Local {
                    name: param.binding.name.clone(),
                    definition_span: Some(param.binding.definition_span),
                    ty: param.binding.ty.clone(),
                    mutable: param.binding.mutable,
                })
            })
            .collect::<Result<Vec<_>, MirLowerError>>()?,
        blocks: vec![BasicBlockDraft {
            statements: Vec::new(),
            terminator: None,
        }],
        defer_scopes: Vec::new(),
        loop_targets: Vec::new(),
    };
    let end_block = lowerer.lower_block(&proc.body, BasicBlockId(0), &mut local_ids)?;
    finish_lowered_function(
        runtime_proc,
        source_path,
        &function,
        function_span,
        gc_enabled,
        lowerer,
        end_block,
    )
}

impl<'a> FunctionLowerer<'a, '_> {
    fn lower_block(
        &mut self,
        block: &'a Block,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        self.lower_block_with_give(block, current, local_ids, None)
    }

    fn lower_block_with_give(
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

    fn lower_statement(
        &mut self,
        statement: &'a Stmt,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        match statement {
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
            Stmt::Defer(block) => Ok(self.lower_defer_statement(block, current)),
            Stmt::Break { .. } => self.lower_break_statement(current, local_ids),
            Stmt::Continue { .. } => self.lower_continue_statement(current, local_ids),
            Stmt::Give { value, .. } => {
                self.lower_give_statement(value, current, local_ids, give_target)
            }
            Stmt::Return { span, value } => {
                self.lower_return_statement(*span, value.as_ref(), current, local_ids)
            }
            Stmt::Discard(expr) | Stmt::Expr(expr) => {
                self.lower_eval_statement(expr, current, local_ids)
            }
        }
    }

    fn lower_binding_statement(
        &mut self,
        span: Span,
        binding: &'a ysa_sema::Binding,
        value: &'a Expr,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        if !is_mir_lowerable_type(&binding.ty) {
            return Ok(current);
        }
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

    fn lower_assignment_statement(
        &mut self,
        span: Span,
        target: &'a ysa_sema::Place,
        value: &'a Expr,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        if !is_mir_lowerable_type(&target.ty) || !is_mir_lowerable_type(&value.ty) {
            return Ok(current);
        }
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

    fn lower_match_statement(
        &mut self,
        span: Span,
        value: &'a Expr,
        arms: &'a [ysa_sema::MatchArm],
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        if !is_mir_lowerable_type(&value.ty) {
            return Ok(current);
        }
        self.lower_ordered_match(span, value, arms, current, local_ids, give_target)
    }

    fn lower_for_statement(
        &mut self,
        for_statement: &'a ysa_sema::ForStmt,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        if !for_stmt_is_mir_lowerable(for_statement) {
            return Ok(current);
        }
        self.lower_for(for_statement, current, local_ids, give_target)
    }

    fn lower_while_statement(
        &mut self,
        while_statement: &'a ysa_sema::WhileStmt,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        if !is_mir_lowerable_type(&while_statement.condition.ty) {
            return Ok(current);
        }
        self.lower_while(while_statement, current, local_ids, give_target)
    }

    fn lower_defer_statement(&mut self, block: &'a Block, current: BasicBlockId) -> BasicBlockId {
        if let Some(scope) = self.defer_scopes.last_mut() {
            scope.push(block);
        }
        current
    }

    fn lower_break_statement(
        &mut self,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        let Some(target) = self.loop_targets.last().copied() else {
            return Ok(current);
        };
        current = self.lower_defers_from(current, local_ids, target.defer_depth)?;
        self.set_terminator(
            current,
            Terminator::Goto {
                target: target.break_block,
            },
        );
        Ok(current)
    }

    fn lower_continue_statement(
        &mut self,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        let Some(target) = self.loop_targets.last().copied() else {
            return Ok(current);
        };
        current = self.lower_defers_from(current, local_ids, target.defer_depth)?;
        self.set_terminator(
            current,
            Terminator::Goto {
                target: target.continue_block,
            },
        );
        Ok(current)
    }

    fn lower_give_statement(
        &mut self,
        value: &'a Expr,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        let Some(give_target) = give_target else {
            return Ok(current);
        };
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
        current = self.lower_defers_from(current, local_ids, give_target.defer_depth)?;
        self.set_terminator(
            current,
            Terminator::Goto {
                target: give_target.block,
            },
        );
        Ok(current)
    }

    fn lower_return_statement(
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
                .filter(|expr| is_mir_lowerable_type(&expr.ty))
                .map(|expr| {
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
        current = self.lower_defers_from(current, local_ids, 0)?;
        self.set_terminator(
            current,
            Terminator::Return {
                source: span.map(|span| SourceInfo { span }),
                value,
            },
        );
        Ok(current)
    }

    fn lower_eval_statement(
        &mut self,
        expr: &'a Expr,
        mut current: BasicBlockId,
        local_ids: &mut LocalIds,
    ) -> Result<BasicBlockId, MirLowerError> {
        if !is_mir_lowerable_type(&expr.ty) {
            return Ok(current);
        }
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

    fn lower_current_scope_defers(
        &mut self,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        give_target: Option<GiveTarget>,
    ) -> Result<BasicBlockId, MirLowerError> {
        let Some(scope) = self.defer_scopes.last() else {
            return Ok(current);
        };
        let defers = scope.iter().rev().copied().collect::<Vec<_>>();
        self.lower_defer_blocks(&defers, current, local_ids, give_target)
    }

    fn lower_defers_from(
        &mut self,
        current: BasicBlockId,
        local_ids: &mut LocalIds,
        start_depth: usize,
    ) -> Result<BasicBlockId, MirLowerError> {
        let defers = self
            .defer_scopes
            .iter()
            .skip(start_depth)
            .rev()
            .flat_map(|scope| scope.iter().rev().copied())
            .collect::<Vec<_>>();
        self.lower_defer_blocks(&defers, current, local_ids, None)
    }

    fn lower_defer_blocks(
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

    fn lower_ordered_match(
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
        );
        let mut next = Some(unmatched);
        for arm in arms.iter().rev() {
            let arm_block = self.try_alloc_block(Some(span))?;
            let mut arm_locals = local_ids.clone();
            self.register_pattern_locals(&arm.pattern, &mut arm_locals)?;
            let arm_end =
                self.lower_block_with_give(&arm.block, arm_block, &mut arm_locals, give_target)?;
            if !self.is_terminated(arm_end) {
                let join_block = self.ensure_join_block(&mut join, span)?;
                self.set_terminator(arm_end, Terminator::Goto { target: join_block });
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
                );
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
            self.set_terminator(current, Terminator::Goto { target: entry });
        }
        Ok(join.unwrap_or(current))
    }

    fn register_pattern_locals(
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

    fn lower_pattern_test(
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
                );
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

    fn lower_binding_pattern_test(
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
        );
        Ok(entry)
    }

    fn lower_tag_pattern_test(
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

    fn lower_struct_pattern_test(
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

    fn lower_constant_pattern_test(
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
        );
        Ok(entry)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "range-test lowering carries both boundaries and its two CFG successors"
    )]
    fn lower_integer_range_test(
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
        );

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
        );
        Ok(lower_test)
    }

    fn lower_place(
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

    fn lower_place_index(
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

    fn lower_expr_place(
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

    fn lower_value_operand(
        &mut self,
        expr: &'a Expr,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Operand, MirLowerError> {
        self.lower_value_operand_as(expr, None, current, local_ids)
    }

    fn lower_value_operand_as(
        &mut self,
        expr: &'a Expr,
        expected_ty: Option<&Type>,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Operand, MirLowerError> {
        if let Some(constant) = constant_from_expr_with_hint(expr, expected_ty) {
            return Ok(Operand::Const(constant));
        }
        if expr_can_lower_to_operand(expr) {
            return lower_simple_operand_with_hint(expr, expected_ty, self.struct_info, local_ids)
                .map_err(|message| self.error(Some(expr.span), message));
        }

        self.lower_expr_operand_as(expr, expected_ty, current, local_ids)
    }

    fn lower_expr_operand(
        &mut self,
        expr: &'a Expr,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Operand, MirLowerError> {
        self.lower_expr_operand_as(expr, None, current, local_ids)
    }

    fn lower_expr_operand_as(
        &mut self,
        expr: &'a Expr,
        expected_ty: Option<&Type>,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Operand, MirLowerError> {
        if let Some(constant) = proc_ref_constant_from_expr(expr, self.function_ids) {
            return Ok(Operand::Const(constant));
        }
        if expr_can_lower_to_operand(expr) {
            return lower_simple_operand_with_hint(expr, expected_ty, self.struct_info, local_ids)
                .map_err(|message| self.error(Some(expr.span), message));
        }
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
        let value = self.lower_rvalue_as(expr, expected_ty, current, local_ids)?;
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

    fn lower_rvalue(
        &mut self,
        expr: &'a Expr,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        self.lower_rvalue_as(expr, None, current, local_ids)
    }

    fn lower_rvalue_as(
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
                Rvalue::Compare {
                    source: SourceInfo { span: expr.span },
                    ty: operand_ty.clone(),
                    lhs: self.lower_expr_operand_as(lhs, Some(&operand_ty), current, local_ids)?,
                    op: lower_compare_op(*op),
                    rhs: self.lower_expr_operand_as(rhs, Some(&operand_ty), current, local_ids)?,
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

    fn lower_protocol_object(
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

    fn lower_place_rvalue(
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
