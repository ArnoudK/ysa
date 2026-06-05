use crate::*;
use std::collections::HashMap;
use std::sync::Arc;

use ysa_diagnostics::Span;
use ysa_sema::{
    AggregateKind, AggregateType, AllocatorKind, BinaryOp, Block, CompareOp as SemaCompareOp, Decl,
    DeclId, Expr, ExprKind, ForSource, MatchPattern, ModuleKey, ParamMode, SemanticModule, Stmt,
    Type,
};

#[path = "helpers.rs"]
mod helpers;
use helpers::*;

pub fn lower_to_mir(module: &SemanticModule) -> MirModule {
    lower_to_mir_with_imports(module, std::iter::empty())
}

pub fn lower_to_mir_with_imports<'a>(
    module: &'a SemanticModule,
    imported_modules: impl IntoIterator<Item = &'a SemanticModule>,
) -> MirModule {
    let modules = std::iter::once(module)
        .chain(imported_modules)
        .collect::<Vec<_>>();
    let struct_info = build_struct_lowering_info(modules.iter().copied());
    let gc_enabled_procs = collect_gc_enabled_procs(modules.iter().copied());
    let proc_param_types = collect_proc_param_types(modules.iter().copied());
    MirModule {
        source_path: match &module.module_key {
            ysa_sema::ModuleKey::SourcePath(path) => Some(path.to_string()),
            _ => None,
        },
        line_starts: vec![0],
        structs: build_struct_shapes(&struct_info),
        functions: modules
            .iter()
            .copied()
            .flat_map(|module| module.decls.iter())
            .filter_map(|decl| match decl {
                Decl::Proc(proc) if proc_is_runtime_lowerable(proc) => Some(proc),
                Decl::Proc(_) => None,
                Decl::Const(_) => None,
                Decl::Protocol(_) => None,
                Decl::Struct(_) => None,
            })
            .map(|proc| {
                lower_function_to_mir(proc, &struct_info, &gc_enabled_procs, &proc_param_types)
            })
            .collect(),
    }
}

fn proc_ref_constant_from_expr(expr: &Expr) -> Option<Constant> {
    match expr.const_value.as_ref()? {
        ysa_sema::Value::ProcRef { canonical_path, ty } => Some(Constant::ProcRef {
            symbol: canonical_path.mangle(),
            ty: ty.clone(),
        }),
        _ => None,
    }
}

fn place_with_projection(mut place: Place, projection: Projection) -> Place {
    place.projections.push(projection);
    place
}

fn place_clone_with_projection(place: &Place, projection: Projection) -> Place {
    let mut place = place.clone();
    place.projections.push(projection);
    place
}

#[derive(Clone, Debug)]
struct BasicBlockDraft {
    statements: Vec<Statement>,
    terminator: Option<Terminator>,
}

#[derive(Clone, Debug)]
struct StructLoweringInfo {
    name: String,
    kind: AggregateKind,
    field_names: Vec<String>,
    field_types: Vec<Type>,
    field_indices: HashMap<String, u32>,
}

struct FunctionLowerer<'a> {
    struct_info: &'a HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
    gc_enabled_procs: &'a HashMap<String, bool>,
    proc_param_types: &'a HashMap<String, Vec<(ParamMode, Type)>>,
    return_type: Type,
    locals: Vec<Local>,
    blocks: Vec<BasicBlockDraft>,
    defer_scopes: Vec<Vec<Block>>,
    loop_targets: Vec<LoopTarget>,
}

#[derive(Clone, Copy)]
struct GiveTarget {
    local: LocalId,
    block: BasicBlockId,
    defer_depth: usize,
}

#[derive(Clone, Copy)]
struct LoopTarget {
    break_block: BasicBlockId,
    continue_block: BasicBlockId,
    defer_depth: usize,
}

fn lower_function_to_mir(
    proc: &ysa_sema::ProcDecl,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
    gc_enabled_procs: &HashMap<String, bool>,
    proc_param_types: &HashMap<String, Vec<(ParamMode, Type)>>,
) -> MirFunction {
    let mut local_ids = HashMap::new();
    let gc_enabled = gc_enabled_procs
        .get(&proc.canonical_path.mangle())
        .copied()
        .unwrap_or(false);
    let mut lowerer = FunctionLowerer {
        struct_info,
        gc_enabled_procs,
        proc_param_types,
        return_type: proc.return_type.clone(),
        locals: proc
            .params
            .iter()
            .filter(|param| param.mode == ParamMode::Runtime)
            .enumerate()
            .map(|(index, param)| {
                let id = LocalId(index as u32);
                local_ids.insert(param.binding.name.clone(), id);
                Local {
                    name: param.binding.name.clone(),
                    definition_span: Some(param.binding.definition_span),
                    ty: param.binding.ty.clone(),
                    mutable: param.binding.mutable,
                }
            })
            .collect(),
        blocks: vec![BasicBlockDraft {
            statements: Vec::new(),
            terminator: None,
        }],
        defer_scopes: Vec::new(),
        loop_targets: Vec::new(),
    };
    let end_block = lowerer.lower_block(&proc.body, BasicBlockId(0), &mut local_ids);
    if !lowerer.is_terminated(end_block) {
        lowerer.set_terminator(
            end_block,
            Terminator::Return {
                source: None,
                value: None,
            },
        );
    }

    MirFunction {
        name: proc.name.clone(),
        canonical_name: proc.canonical_path.mangle(),
        gc_enabled,
        param_count: proc.params.len(),
        locals: lowerer.locals,
        blocks: lowerer
            .blocks
            .into_iter()
            .enumerate()
            .map(|(index, draft)| BasicBlock {
                id: BasicBlockId(index as u32),
                statements: draft.statements,
                terminator: draft.terminator.unwrap_or(Terminator::Return {
                    source: None,
                    value: None,
                }),
            })
            .collect(),
        return_type: proc.return_type.clone(),
    }
}

impl FunctionLowerer<'_> {
    fn lower_block(
        &mut self,
        block: &Block,
        current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
    ) -> BasicBlockId {
        self.lower_block_with_give(block, current, local_ids, None)
    }

    fn lower_block_with_give(
        &mut self,
        block: &Block,
        mut current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
        give_target: Option<GiveTarget>,
    ) -> BasicBlockId {
        self.defer_scopes.push(Vec::new());
        for statement in &block.statements {
            if self.is_terminated(current) {
                break;
            }
            current = self.lower_statement(statement, current, local_ids, give_target);
        }
        if !self.is_terminated(current) {
            current = self.lower_current_scope_defers(current, local_ids, give_target);
        }
        self.defer_scopes.pop();
        current
    }

    fn lower_statement(
        &mut self,
        statement: &Stmt,
        mut current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
        give_target: Option<GiveTarget>,
    ) -> BasicBlockId {
        match statement {
            Stmt::Bind {
                span,
                binding,
                value,
            } => {
                if !is_mir_lowerable_type(&binding.ty) {
                    return current;
                }
                let local_id = LocalId(self.locals.len() as u32);
                self.locals.push(Local {
                    name: binding.name.clone(),
                    definition_span: Some(binding.definition_span),
                    ty: binding.ty.clone(),
                    mutable: binding.mutable,
                });
                local_ids.insert(binding.name.clone(), local_id);
                let value = self.lower_rvalue_as(value, Some(&binding.ty), &mut current, local_ids);
                self.push_statement(
                    current,
                    Statement::Assign {
                        source: SourceInfo { span: *span },
                        target: Place {
                            local: local_id,
                            projections: PlaceProjections::new(),
                        },
                        value,
                    },
                );
                current
            }
            Stmt::Assign {
                span,
                target,
                value,
            } => {
                if !is_mir_lowerable_type(&target.ty) || !is_mir_lowerable_type(&value.ty) {
                    return current;
                }
                let value = self.lower_rvalue_as(value, Some(&target.ty), &mut current, local_ids);
                let target = self.lower_place(target, &mut current, local_ids);
                self.push_statement(
                    current,
                    Statement::Assign {
                        source: SourceInfo { span: *span },
                        target,
                        value,
                    },
                );
                current
            }
            Stmt::Match { span, value, arms } => {
                if !is_mir_lowerable_type(&value.ty) {
                    return current;
                }
                if type_uses_variant_match(&value.ty, self.struct_info) {
                    return self.lower_tag_match(
                        *span,
                        value,
                        arms,
                        current,
                        local_ids,
                        give_target,
                    );
                }
                self.lower_match(*span, value, arms, current, local_ids, give_target)
            }
            Stmt::For(statement) => {
                if !for_stmt_is_mir_lowerable(statement) {
                    return current;
                }
                self.lower_for(statement, current, local_ids, give_target)
            }
            Stmt::While(statement) => {
                if !is_mir_lowerable_type(&statement.condition.ty) {
                    return current;
                }
                self.lower_while(statement, current, local_ids, give_target)
            }
            Stmt::Defer(block) => {
                if let Some(scope) = self.defer_scopes.last_mut() {
                    scope.push(block.clone());
                }
                current
            }
            Stmt::Break { .. } => {
                let Some(target) = self.loop_targets.last().copied() else {
                    return current;
                };
                current = self.lower_defers_from(current, local_ids, target.defer_depth);
                self.set_terminator(
                    current,
                    Terminator::Goto {
                        target: target.break_block,
                    },
                );
                current
            }
            Stmt::Continue { .. } => {
                let Some(target) = self.loop_targets.last().copied() else {
                    return current;
                };
                current = self.lower_defers_from(current, local_ids, target.defer_depth);
                self.set_terminator(
                    current,
                    Terminator::Goto {
                        target: target.continue_block,
                    },
                );
                current
            }
            Stmt::Give { value, .. } => {
                let Some(give_target) = give_target else {
                    return current;
                };
                let target_local = give_target.local;
                let target_ty = self.locals[target_local.0 as usize].ty.clone();
                let value = self.lower_rvalue_as(value, Some(&target_ty), &mut current, local_ids);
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
                current = self.lower_defers_from(current, local_ids, give_target.defer_depth);
                self.set_terminator(
                    current,
                    Terminator::Goto {
                        target: give_target.block,
                    },
                );
                current
            }
            Stmt::Return { span, value } => {
                let return_type = self.return_type.clone();
                let value = if value.is_none()
                    && let Type::ErrorUnion { payload, .. } = &return_type
                    && payload.as_ref() == &Type::Unit
                {
                    let ok_local = self.alloc_temp_local(return_type.clone());
                    let variant = Rvalue::Variant {
                        source: span.map(|span| SourceInfo { span }).unwrap_or(SourceInfo {
                            span: Span::new(0, 0),
                        }),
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
                        .as_ref()
                        .filter(|expr| is_mir_lowerable_type(&expr.ty))
                        .map(|expr| {
                            self.lower_value_operand_as(
                                expr,
                                Some(&return_type),
                                &mut current,
                                local_ids,
                            )
                        })
                };
                let value = value.map(|operand| {
                    let return_local = self.alloc_temp_local(return_type.clone());
                    self.push_statement(
                        current,
                        Statement::Assign {
                            source: span.map(|span| SourceInfo { span }).unwrap_or(SourceInfo {
                                span: Span::new(0, 0),
                            }),
                            target: Place {
                                local: return_local,
                                projections: PlaceProjections::new(),
                            },
                            value: Rvalue::Use {
                                source: span.map(|span| SourceInfo { span }).unwrap_or(
                                    SourceInfo {
                                        span: Span::new(0, 0),
                                    },
                                ),
                                ty: return_type.clone(),
                                operand,
                            },
                        },
                    );
                    Operand::Copy(Place {
                        local: return_local,
                        projections: PlaceProjections::new(),
                    })
                });
                current = self.lower_defers_from(current, local_ids, 0);
                self.set_terminator(
                    current,
                    Terminator::Return {
                        source: span.map(|span| SourceInfo { span }),
                        value,
                    },
                );
                current
            }
            Stmt::Expr(expr) => {
                if !is_mir_lowerable_type(&expr.ty) {
                    return current;
                }
                let value = self.lower_rvalue(expr, &mut current, local_ids);
                self.push_statement(
                    current,
                    Statement::Eval {
                        source: SourceInfo { span: expr.span },
                        value,
                    },
                );
                current
            }
        }
    }

    fn lower_current_scope_defers(
        &mut self,
        current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
        give_target: Option<GiveTarget>,
    ) -> BasicBlockId {
        let Some(scope) = self.defer_scopes.last() else {
            return current;
        };
        let defers = scope.iter().rev().cloned().collect::<Vec<_>>();
        self.lower_defer_blocks(&defers, current, local_ids, give_target)
    }

    fn lower_defers_from(
        &mut self,
        current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
        start_depth: usize,
    ) -> BasicBlockId {
        let defers = self
            .defer_scopes
            .iter()
            .skip(start_depth)
            .rev()
            .flat_map(|scope| scope.iter().rev().cloned())
            .collect::<Vec<_>>();
        self.lower_defer_blocks(&defers, current, local_ids, None)
    }

    fn lower_defer_blocks(
        &mut self,
        defers: &[Block],
        mut current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
        give_target: Option<GiveTarget>,
    ) -> BasicBlockId {
        for block in defers {
            if self.is_terminated(current) {
                break;
            }
            current = self.lower_block_with_give(block, current, local_ids, give_target);
        }
        current
    }

    fn lower_match(
        &mut self,
        span: Span,
        value: &Expr,
        arms: &[ysa_sema::MatchArm],
        mut current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
        give_target: Option<GiveTarget>,
    ) -> BasicBlockId {
        if matches!(value.ty, Type::Option(_)) {
            return self.lower_option_match(span, value, arms, current, local_ids, give_target);
        }
        let discr = self.lower_expr_operand(value, &mut current, local_ids);
        let mut join = None;
        let mut switch_arms = Vec::new();
        let mut otherwise = None;

        for arm in arms {
            let arm_block = self.alloc_block();
            let mut arm_locals = local_ids.clone();
            let arm_end =
                self.lower_block_with_give(&arm.block, arm_block, &mut arm_locals, give_target);
            if !self.is_terminated(arm_end) {
                let join_block = *join.get_or_insert_with(|| self.alloc_block());
                self.set_terminator(arm_end, Terminator::Goto { target: join_block });
            }
            match lower_match_pattern(&arm.pattern, &value.ty, self.struct_info) {
                Some(constant) => switch_arms.push((constant, arm_block)),
                None => otherwise = Some(arm_block),
            }
        }
        if otherwise.is_none() {
            otherwise = exhaustive_bool_switch_default(&switch_arms);
        }

        self.set_terminator(
            current,
            Terminator::Switch {
                source: SourceInfo { span },
                discr,
                arms: switch_arms,
                otherwise,
            },
        );
        join.unwrap_or(current)
    }

    fn lower_option_match(
        &mut self,
        span: Span,
        value: &Expr,
        arms: &[ysa_sema::MatchArm],
        mut current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
        give_target: Option<GiveTarget>,
    ) -> BasicBlockId {
        let discr_operand = self.lower_expr_operand(value, &mut current, local_ids);
        let Operand::Copy(option_place) = discr_operand else {
            panic!("option match discr must lower to a place-backed operand");
        };
        let discr = Operand::Copy(place_clone_with_projection(
            &option_place,
            Projection::Field(0),
        ));
        let payload_place = place_with_projection(option_place, Projection::Field(1));
        let mut join = None;
        let mut switch_arms = Vec::new();
        let mut otherwise = None;

        for arm in arms {
            let arm_block = self.alloc_block();
            let mut arm_locals = local_ids.clone();
            if let MatchPattern::OptionSome {
                binding: Some(binding),
                ..
            } = &arm.pattern
            {
                let local_id = LocalId(self.locals.len() as u32);
                self.locals.push(Local {
                    name: binding.name.clone(),
                    definition_span: Some(binding.definition_span),
                    ty: binding.ty.clone(),
                    mutable: false,
                });
                arm_locals.insert(binding.name.clone(), local_id);
                self.push_statement(
                    arm_block,
                    Statement::Assign {
                        source: SourceInfo { span },
                        target: Place {
                            local: local_id,
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::Use {
                            source: SourceInfo { span },
                            ty: binding.ty.clone(),
                            operand: Operand::Copy(payload_place.clone()),
                        },
                    },
                );
            }
            let arm_end =
                self.lower_block_with_give(&arm.block, arm_block, &mut arm_locals, give_target);
            if !self.is_terminated(arm_end) {
                let join_block = *join.get_or_insert_with(|| self.alloc_block());
                self.set_terminator(arm_end, Terminator::Goto { target: join_block });
            }
            match lower_match_pattern(&arm.pattern, &value.ty, self.struct_info) {
                Some(constant) => switch_arms.push((constant, arm_block)),
                None => otherwise = Some(arm_block),
            }
        }
        if otherwise.is_none() {
            otherwise = exhaustive_bool_switch_default(&switch_arms);
        }

        self.set_terminator(
            current,
            Terminator::Switch {
                source: SourceInfo { span },
                discr,
                arms: switch_arms,
                otherwise,
            },
        );
        join.unwrap_or(current)
    }

    fn lower_tag_match(
        &mut self,
        span: Span,
        value: &Expr,
        arms: &[ysa_sema::MatchArm],
        mut current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
        give_target: Option<GiveTarget>,
    ) -> BasicBlockId {
        let discr_operand = self.lower_expr_operand(value, &mut current, local_ids);
        let Operand::Copy(tag_place) = discr_operand else {
            panic!("tag match discr must lower to a place-backed operand");
        };
        let discr = Operand::Copy(place_clone_with_projection(
            &tag_place,
            Projection::Field(0),
        ));
        let mut join = None;
        let mut switch_arms = Vec::new();
        let mut otherwise = None;

        for arm in arms {
            let arm_block = self.alloc_block();
            let mut arm_locals = local_ids.clone();
            if let MatchPattern::TagVariant {
                name,
                binding: Some(binding),
                ..
            } = &arm.pattern
            {
                let local_id = LocalId(self.locals.len() as u32);
                self.locals.push(Local {
                    name: binding.name.clone(),
                    definition_span: Some(binding.definition_span),
                    ty: binding.ty.clone(),
                    mutable: false,
                });
                arm_locals.insert(binding.name.clone(), local_id);
                let payload_index = tag_variant_payload_index(&value.ty, name, self.struct_info);
                self.push_statement(
                    arm_block,
                    Statement::Assign {
                        source: SourceInfo { span },
                        target: Place {
                            local: local_id,
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::Use {
                            source: SourceInfo { span },
                            ty: binding.ty.clone(),
                            operand: Operand::Copy(place_clone_with_projection(
                                &tag_place,
                                Projection::Field(payload_index),
                            )),
                        },
                    },
                );
            }
            let arm_end =
                self.lower_block_with_give(&arm.block, arm_block, &mut arm_locals, give_target);
            if !self.is_terminated(arm_end) {
                let join_block = *join.get_or_insert_with(|| self.alloc_block());
                self.set_terminator(arm_end, Terminator::Goto { target: join_block });
            }
            match lower_match_pattern(&arm.pattern, &value.ty, self.struct_info) {
                Some(constant) => switch_arms.push((constant, arm_block)),
                None => otherwise = Some(arm_block),
            }
        }
        if otherwise.is_none() && !switch_arms.is_empty() {
            otherwise = Some(switch_arms[0].1);
        }

        self.set_terminator(
            current,
            Terminator::Switch {
                source: SourceInfo { span },
                discr,
                arms: switch_arms,
                otherwise,
            },
        );
        join.unwrap_or(current)
    }

    fn lower_while(
        &mut self,
        statement: &ysa_sema::WhileStmt,
        current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
        give_target: Option<GiveTarget>,
    ) -> BasicBlockId {
        let condition_block = self.alloc_block();
        let body_block = self.alloc_block();
        let join_block = self.alloc_block();

        self.set_terminator(
            current,
            Terminator::Goto {
                target: condition_block,
            },
        );

        let mut condition_current = condition_block;
        let discr =
            self.lower_expr_operand(&statement.condition, &mut condition_current, local_ids);
        self.set_terminator(
            condition_block,
            Terminator::Switch {
                source: SourceInfo {
                    span: statement.span,
                },
                discr,
                arms: vec![(Constant::Bool(true), body_block)],
                otherwise: Some(join_block),
            },
        );

        let mut body_locals = local_ids.clone();
        self.loop_targets.push(LoopTarget {
            break_block: join_block,
            continue_block: condition_block,
            defer_depth: self.defer_scopes.len(),
        });
        let body_end =
            self.lower_block_with_give(&statement.body, body_block, &mut body_locals, give_target);
        self.loop_targets.pop();
        if !self.is_terminated(body_end) {
            self.set_terminator(
                body_end,
                Terminator::Goto {
                    target: condition_block,
                },
            );
        }

        join_block
    }

    fn lower_for(
        &mut self,
        statement: &ysa_sema::ForStmt,
        current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
        give_target: Option<GiveTarget>,
    ) -> BasicBlockId {
        match &statement.source {
            ForSource::Range {
                start,
                end,
                inclusive,
                ty,
            } => self.lower_for_range(
                statement,
                start,
                end,
                *inclusive,
                ty,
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

    fn lower_for_range(
        &mut self,
        statement: &ysa_sema::ForStmt,
        start: &Expr,
        end: &Expr,
        inclusive: bool,
        ty: &Type,
        current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
        give_target: Option<GiveTarget>,
    ) -> BasicBlockId {
        let binding = statement
            .bindings
            .first()
            .expect("range for must have a binding");
        let loop_local = LocalId(self.locals.len() as u32);
        self.locals.push(Local {
            name: binding.name.clone(),
            definition_span: Some(binding.definition_span),
            ty: binding.ty.clone(),
            mutable: false,
        });
        let mut current = current;
        let start_operand = self.lower_value_operand(start, &mut current, local_ids);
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
        let end_local = self.alloc_temp_local(ty.clone());
        let end_operand = self.lower_value_operand(end, &mut current, local_ids);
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
        let cond_local = self.alloc_temp_local(Type::Bool);
        let update_block = self.alloc_block();
        let condition_block = self.alloc_block();
        let body_block = self.alloc_block();
        let join_block = self.alloc_block();
        let increment_block = inclusive.then(|| self.alloc_block());

        self.set_terminator(
            current,
            Terminator::Goto {
                target: condition_block,
            },
        );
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
                    op: if inclusive {
                        CompareOp::Le
                    } else {
                        CompareOp::Lt
                    },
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
        );

        let mut body_locals = local_ids.clone();
        body_locals.insert(binding.name.clone(), loop_local);
        self.loop_targets.push(LoopTarget {
            break_block: join_block,
            continue_block: update_block,
            defer_depth: self.defer_scopes.len(),
        });
        let body_end =
            self.lower_block_with_give(&statement.body, body_block, &mut body_locals, give_target);
        self.loop_targets.pop();
        if !self.is_terminated(body_end) {
            self.set_terminator(
                body_end,
                Terminator::Goto {
                    target: update_block,
                },
            );
        }
        if let Some(increment_block) = increment_block {
            self.push_statement(
                update_block,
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
                        op: CompareOp::Lt,
                        rhs: Operand::Copy(Place {
                            local: end_local,
                            projections: PlaceProjections::new(),
                        }),
                    },
                },
            );
            self.set_terminator(
                update_block,
                Terminator::Switch {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    discr: Operand::Copy(Place {
                        local: cond_local,
                        projections: PlaceProjections::new(),
                    }),
                    arms: vec![(Constant::Bool(true), increment_block)],
                    otherwise: Some(join_block),
                },
            );
            self.push_statement(
                increment_block,
                Statement::Assign {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    target: Place {
                        local: loop_local,
                        projections: PlaceProjections::new(),
                    },
                    value: Rvalue::Binary {
                        source: SourceInfo {
                            span: statement.span,
                        },
                        ty: ty.clone(),
                        lhs: Operand::Copy(Place {
                            local: loop_local,
                            projections: PlaceProjections::new(),
                        }),
                        op: BinaryOp::AddWrap,
                        rhs: Operand::Const(Constant::Int(1)),
                    },
                },
            );
            self.set_terminator(
                increment_block,
                Terminator::Goto {
                    target: condition_block,
                },
            );
        } else {
            self.push_statement(
                update_block,
                Statement::Assign {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    target: Place {
                        local: loop_local,
                        projections: PlaceProjections::new(),
                    },
                    value: Rvalue::Binary {
                        source: SourceInfo {
                            span: statement.span,
                        },
                        ty: ty.clone(),
                        lhs: Operand::Copy(Place {
                            local: loop_local,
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
            );
        }

        join_block
    }

    fn lower_for_slice(
        &mut self,
        statement: &ysa_sema::ForStmt,
        value: &Expr,
        element_ty: &Type,
        current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
        give_target: Option<GiveTarget>,
    ) -> BasicBlockId {
        let mut current = current;
        let source_operand = self.lower_value_operand(value, &mut current, local_ids);
        let Operand::Copy(slice_place) = source_operand else {
            panic!("slice for source must lower to a place-backed operand");
        };

        let index_local = LocalId(self.locals.len() as u32);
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

        let item_binding = statement
            .bindings
            .last()
            .expect("slice for must have an item binding");
        let item_local = LocalId(self.locals.len() as u32);
        self.locals.push(Local {
            name: item_binding.name.clone(),
            definition_span: Some(item_binding.definition_span),
            ty: item_binding.ty.clone(),
            mutable: false,
        });

        let cond_local = self.alloc_temp_local(Type::Bool);
        let update_block = self.alloc_block();
        let condition_block = self.alloc_block();
        let body_block = self.alloc_block();
        let join_block = self.alloc_block();

        self.set_terminator(
            current,
            Terminator::Goto {
                target: condition_block,
            },
        );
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
                    ty: Type::U64,
                    lhs: Operand::Copy(Place {
                        local: index_local,
                        projections: PlaceProjections::new(),
                    }),
                    op: CompareOp::Lt,
                    rhs: Operand::Copy(place_clone_with_projection(
                        &slice_place,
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
                    local: cond_local,
                    projections: PlaceProjections::new(),
                }),
                arms: vec![(Constant::Bool(true), body_block)],
                otherwise: Some(join_block),
            },
        );
        self.push_statement(
            body_block,
            Statement::Assign {
                source: SourceInfo {
                    span: statement.span,
                },
                target: Place {
                    local: item_local,
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::SliceIndex {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    element_ty: element_ty.clone(),
                    slice: Operand::Copy(slice_place.clone()),
                    index: Operand::Copy(Place {
                        local: index_local,
                        projections: PlaceProjections::new(),
                    }),
                },
            },
        );

        let mut body_locals = local_ids.clone();
        if statement.bindings.len() == 2 {
            body_locals.insert(statement.bindings[0].name.clone(), index_local);
        }
        body_locals.insert(item_binding.name.clone(), item_local);
        self.loop_targets.push(LoopTarget {
            break_block: join_block,
            continue_block: update_block,
            defer_depth: self.defer_scopes.len(),
        });
        let body_end =
            self.lower_block_with_give(&statement.body, body_block, &mut body_locals, give_target);
        self.loop_targets.pop();
        if !self.is_terminated(body_end) {
            self.set_terminator(
                body_end,
                Terminator::Goto {
                    target: update_block,
                },
            );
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
        );

        join_block
    }

    fn alloc_block(&mut self) -> BasicBlockId {
        let id = BasicBlockId(self.blocks.len() as u32);
        self.blocks.push(BasicBlockDraft {
            statements: Vec::new(),
            terminator: None,
        });
        id
    }

    fn alloc_temp_local(&mut self, ty: Type) -> LocalId {
        let local_id = LocalId(self.locals.len() as u32);
        self.locals.push(Local {
            name: format!("tmp{}", local_id.0),
            definition_span: None,
            ty,
            mutable: false,
        });
        local_id
    }

    fn push_statement(&mut self, block: BasicBlockId, statement: Statement) {
        self.blocks[block.0 as usize].statements.push(statement);
    }

    fn lower_place(
        &mut self,
        place: &ysa_sema::Place,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> Place {
        let local = *local_ids
            .get(place.root.as_str())
            .unwrap_or_else(|| panic!("TODO: MIR local `{}` not found", place.root));
        let mut projections = PlaceProjections::new();
        let mut current_ty = self.locals[local.0 as usize].ty.clone();

        for projection in &place.projections {
            match projection {
                ysa_sema::PlaceProjection::Deref => {
                    projections.push(Projection::Deref);
                    let Type::Pointer { pointee, .. } = &current_ty else {
                        panic!("TODO: MIR deref projection on non-pointer place");
                    };
                    current_ty = pointee.as_ref().clone();
                }
                ysa_sema::PlaceProjection::Field(field) => {
                    let index =
                        field_projection_index(&current_ty, field.as_str(), self.struct_info);
                    projections.push(Projection::Field(index));
                    current_ty = current_field_type(&current_ty, field.as_str(), self.struct_info);
                }
                ysa_sema::PlaceProjection::Index(index) => {
                    let index = self.lower_place_index(index, current, local_ids);
                    let element = match &current_ty {
                        Type::Slice { element, .. }
                        | Type::UnknownArray { element, .. }
                        | Type::FixedArray { element, .. } => element.clone(),
                        _ => panic!("TODO: MIR index projection on non-indexable place"),
                    };
                    projections.push(Projection::Index(index));
                    current_ty = element.as_ref().clone();
                }
            }
        }

        Place { local, projections }
    }

    fn lower_place_index(
        &mut self,
        expr: &Expr,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> PlaceIndex {
        if let Some(Constant::Int(value)) = constant_from_expr(expr) {
            return PlaceIndex::Const(value);
        }

        let operand = self.lower_expr_operand(expr, current, local_ids);
        match operand {
            Operand::Copy(Place { local, projections }) if projections.is_empty() => {
                PlaceIndex::Local(local)
            }
            operand => {
                let local = self.alloc_temp_local(expr.ty.clone());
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
        }
    }

    fn lower_expr_place(
        &mut self,
        expr: &Expr,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> Place {
        match &expr.kind {
            ExprKind::Name(name) => Place {
                local: *local_ids
                    .get(name)
                    .unwrap_or_else(|| panic!("TODO: MIR local `{name}` not found")),
                projections: PlaceProjections::new(),
            },
            ExprKind::Deref(base) => {
                let mut place = self.lower_expr_place(base, current, local_ids);
                place.projections.push(Projection::Deref);
                place
            }
            ExprKind::Field(base, field) => {
                let mut place = self.lower_expr_place(base, current, local_ids);
                let index = field_projection_index(&base.ty, field, self.struct_info);
                place.projections.push(Projection::Field(index));
                place
            }
            ExprKind::SliceIndex(base, index) => {
                let mut place = self.lower_expr_place(base, current, local_ids);
                let index = self.lower_place_index(index, current, local_ids);
                place.projections.push(Projection::Index(index));
                place
            }
            _ => panic!("TODO: MIR place lowering requires a place expression"),
        }
    }

    fn lower_value_operand(
        &mut self,
        expr: &Expr,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> Operand {
        self.lower_value_operand_as(expr, None, current, local_ids)
    }

    fn lower_value_operand_as(
        &mut self,
        expr: &Expr,
        expected_ty: Option<&Type>,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> Operand {
        if let Some(constant) = constant_from_expr_with_hint(expr, expected_ty) {
            return Operand::Const(constant);
        }
        if expr_can_lower_to_operand(expr) {
            return lower_simple_operand_with_hint(
                expr,
                expected_ty,
                self.struct_info,
                local_ids,
                &self.locals,
            );
        }

        self.lower_expr_operand_as(expr, expected_ty, current, local_ids)
    }

    fn lower_expr_operand(
        &mut self,
        expr: &Expr,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> Operand {
        self.lower_expr_operand_as(expr, None, current, local_ids)
    }

    fn lower_expr_operand_as(
        &mut self,
        expr: &Expr,
        expected_ty: Option<&Type>,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> Operand {
        if let Some(constant) = proc_ref_constant_from_expr(expr) {
            return Operand::Const(constant);
        }
        if expr_can_lower_to_operand(expr) {
            return lower_simple_operand_with_hint(
                expr,
                expected_ty,
                self.struct_info,
                local_ids,
                &self.locals,
            );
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
                    expr.span,
                    inner,
                    fallback,
                    expr.ty.clone(),
                    current,
                    local_ids,
                );
            }
            ExprKind::Catch {
                expr: source,
                binding,
                block,
            } => {
                return self.lower_catch_operand(
                    expr.span,
                    source,
                    binding.as_ref(),
                    block,
                    expr.ty.clone(),
                    current,
                    local_ids,
                );
            }
            _ => {}
        }

        let local_id = LocalId(self.locals.len() as u32);
        self.locals.push(Local {
            name: format!("tmp{}", local_id.0),
            definition_span: None,
            ty: contextual_operand_type(expr, expected_ty),
            mutable: false,
        });
        let value = self.lower_rvalue_as(expr, expected_ty, current, local_ids);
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
        Operand::Copy(Place {
            local: local_id,
            projections: PlaceProjections::new(),
        })
    }

    fn set_terminator(&mut self, block: BasicBlockId, terminator: Terminator) {
        self.blocks[block.0 as usize].terminator = Some(terminator);
    }

    fn is_terminated(&self, block: BasicBlockId) -> bool {
        self.blocks[block.0 as usize].terminator.is_some()
    }

    fn lower_rvalue(
        &mut self,
        expr: &Expr,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> Rvalue {
        self.lower_rvalue_as(expr, None, current, local_ids)
    }

    fn lower_rvalue_as(
        &mut self,
        expr: &Expr,
        expected_ty: Option<&Type>,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> Rvalue {
        if let Some(constant) = proc_ref_constant_from_expr(expr) {
            return Rvalue::Use {
                source: SourceInfo { span: expr.span },
                ty: contextual_operand_type(expr, expected_ty),
                operand: Operand::Const(constant),
            };
        }
        match &expr.kind {
            ExprKind::Binary(lhs, op, rhs) => Rvalue::Binary {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                lhs: self.lower_expr_operand_as(lhs, Some(&expr.ty), current, local_ids),
                op: *op,
                rhs: self.lower_expr_operand_as(rhs, Some(&expr.ty), current, local_ids),
            },
            ExprKind::Compare(lhs, op, rhs) => {
                let operand_ty = compare_operand_type(lhs, rhs);
                Rvalue::Compare {
                    source: SourceInfo { span: expr.span },
                    ty: operand_ty.clone(),
                    lhs: self.lower_expr_operand_as(lhs, Some(&operand_ty), current, local_ids),
                    op: lower_compare_op(*op),
                    rhs: self.lower_expr_operand_as(rhs, Some(&operand_ty), current, local_ids),
                }
            }
            ExprKind::StructTypeLiteral(_) => {
                unreachable!("compile-time-only struct type literals must not lower into MIR")
            }
            ExprKind::StructValueLiteral(fields) => {
                let Type::Aggregate(aggregate) = &expr.ty else {
                    panic!("TODO: MIR struct value literal without struct type");
                };
                let shape = struct_field_order(self.struct_info, aggregate);
                let operands = shape
                    .iter()
                    .map(|field_name| {
                        let field = fields
                            .iter()
                            .find(|field| field.name == *field_name)
                            .unwrap_or_else(|| {
                                let available_fields = fields
                                    .iter()
                                    .map(|field| field.name.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                panic!(
                                    "TODO: MIR missing struct value field `{}.{field_name}`; available fields: [{}]",
                                    aggregate.name, available_fields
                                )
                            });
                        let field_ty =
                            current_field_type(&expr.ty, field_name, self.struct_info);
                        self.lower_expr_operand_as(
                            &field.value,
                            Some(&field_ty),
                            current,
                            local_ids,
                        )
                    })
                    .collect();
                Rvalue::AggregateStruct {
                    source: SourceInfo { span: expr.span },
                    ty: expr.ty.clone(),
                    fields: operands,
                }
            }
            ExprKind::ArrayValueLiteral(values) => {
                let Type::FixedArray { element, .. } = &expr.ty else {
                    panic!("TODO: MIR array literal must carry fixed array type");
                };
                let operands = values
                    .iter()
                    .map(|value| {
                        self.lower_expr_operand_as(value, Some(element), current, local_ids)
                    })
                    .collect();
                Rvalue::AggregateStruct {
                    source: SourceInfo { span: expr.span },
                    ty: expr.ty.clone(),
                    fields: operands,
                }
            }
            ExprKind::TagValueLiteral {
                tag_name: _,
                variant_name,
                value,
            } => Rvalue::Variant {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                variant_index: tag_variant_index_from_type(
                    &expr.ty,
                    variant_name,
                    self.struct_info,
                ),
                payload: value.as_ref().map(|value| {
                    let payload_ty = current_field_type(&expr.ty, variant_name, self.struct_info);
                    self.lower_expr_operand_as(value, Some(&payload_ty), current, local_ids)
                }),
            },
            ExprKind::OptionNone => Rvalue::Variant {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                variant_index: 0,
                payload: None,
            },
            ExprKind::OptionSome(inner) => Rvalue::Variant {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                variant_index: 1,
                payload: match &expr.ty {
                    Type::Option(payload_ty) => Some(self.lower_expr_operand_as(
                        inner,
                        Some(payload_ty),
                        current,
                        local_ids,
                    )),
                    _ => panic!("TODO: MIR option payload lowering requires option type"),
                },
            },
            ExprKind::ErrorUnionErr(inner) => Rvalue::Variant {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                variant_index: 0,
                payload: match &expr.ty {
                    Type::ErrorUnion { error, .. } => {
                        Some(self.lower_expr_operand_as(inner, Some(error), current, local_ids))
                    }
                    _ => panic!("TODO: MIR error payload lowering requires error union type"),
                },
            },
            ExprKind::ErrorUnionOk(inner) => Rvalue::Variant {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                variant_index: 1,
                payload: match &expr.ty {
                    Type::ErrorUnion { payload, .. } => {
                        Some(self.lower_expr_operand_as(inner, Some(payload), current, local_ids))
                    }
                    _ => panic!("TODO: MIR ok payload lowering requires error union type"),
                },
            },
            ExprKind::AddressOf(inner) => Rvalue::AddressOf {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                place: self.lower_expr_place(inner, current, local_ids),
            },
            ExprKind::Not(inner) => Rvalue::Not {
                source: SourceInfo { span: expr.span },
                operand: self.lower_expr_operand(inner, current, local_ids),
            },
            ExprKind::SliceIndex(slice, index) => Rvalue::SliceIndex {
                source: SourceInfo { span: expr.span },
                element_ty: expr.ty.clone(),
                slice: self.lower_expr_operand(slice, current, local_ids),
                index: self.lower_expr_operand(index, current, local_ids),
            },
            ExprKind::SliceRange { base, start, end } => Rvalue::SliceRange {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                slice: self.lower_expr_operand(base, current, local_ids),
                start: self.lower_expr_operand(start, current, local_ids),
                end: end
                    .as_ref()
                    .map(|end| self.lower_expr_operand(end, current, local_ids)),
            },
            ExprKind::Call(callee, _args)
                if matches!(
                    &callee.kind,
                    ExprKind::Builtin(ysa_syntax::BuiltinKind::WithGc)
                ) =>
            {
                Rvalue::GcEnable {
                    source: SourceInfo { span: expr.span },
                }
            }
            ExprKind::Call(callee, _args)
                if matches!(
                    &callee.kind,
                    ExprKind::Builtin(ysa_syntax::BuiltinKind::CreateGc)
                ) =>
            {
                Rvalue::InitGc {
                    source: SourceInfo { span: expr.span },
                }
            }
            ExprKind::Call(callee, args)
                if matches!(
                    &callee.kind,
                    ExprKind::Builtin(ysa_syntax::BuiltinKind::GcAllocator)
                ) =>
            {
                Rvalue::GcAllocator {
                    source: SourceInfo { span: expr.span },
                    gc: self.lower_expr_operand(&args[0], current, local_ids),
                }
            }
            ExprKind::Call(callee, args)
                if matches!(
                    &callee.kind,
                    ExprKind::Builtin(ysa_syntax::BuiltinKind::CreateAlloc)
                ) =>
            {
                Rvalue::Use {
                    source: SourceInfo { span: expr.span },
                    ty: expr.ty.clone(),
                    operand: self.lower_expr_operand(&args[0], current, local_ids),
                }
            }
            ExprKind::Call(callee, args)
                if matches!(
                    &callee.kind,
                    ExprKind::Builtin(
                        ysa_syntax::BuiltinKind::IntCast
                            | ysa_syntax::BuiltinKind::Truncate
                            | ysa_syntax::BuiltinKind::PtrCast
                    )
                ) =>
            {
                let kind = match &callee.kind {
                    ExprKind::Builtin(ysa_syntax::BuiltinKind::IntCast) => CastKind::Int,
                    ExprKind::Builtin(ysa_syntax::BuiltinKind::Truncate) => CastKind::Truncate,
                    ExprKind::Builtin(ysa_syntax::BuiltinKind::PtrCast) => CastKind::Ptr,
                    _ => unreachable!("matched cast builtin"),
                };
                Rvalue::Cast {
                    source: SourceInfo { span: expr.span },
                    kind,
                    ty: expr.ty.clone(),
                    source_ty: args[1].ty.clone(),
                    value: self.lower_expr_operand(&args[1], current, local_ids),
                }
            }
            ExprKind::Call(callee, args)
                if matches!(
                    &callee.kind,
                    ExprKind::Builtin(
                        ysa_syntax::BuiltinKind::MemCopy | ysa_syntax::BuiltinKind::MemCopyN
                    )
                ) =>
            {
                Rvalue::MemCopy {
                    source: SourceInfo { span: expr.span },
                    dst: self.lower_expr_operand(&args[0], current, local_ids),
                    src: self.lower_expr_operand(&args[1], current, local_ids),
                    count: args
                        .get(2)
                        .map(|count| self.lower_expr_operand(count, current, local_ids)),
                }
            }
            ExprKind::Call(callee, args)
                if matches!(
                    &callee.kind,
                    ExprKind::Builtin(ysa_syntax::BuiltinKind::MemSet)
                ) =>
            {
                let value_ty = match &args[0].ty {
                    Type::Slice { element, .. } => Some(element.as_ref()),
                    _ => None,
                };
                Rvalue::MemSet {
                    source: SourceInfo { span: expr.span },
                    dst: self.lower_expr_operand(&args[0], current, local_ids),
                    value: self.lower_value_operand_as(&args[1], value_ty, current, local_ids),
                }
            }
            ExprKind::Call(callee, args)
                if matches!(
                    &callee.kind,
                    ExprKind::Builtin(ysa_syntax::BuiltinKind::AllocatorCreate)
                ) =>
            {
                let allocator_value = self.lower_expr_operand(&args[0], current, local_ids);
                Rvalue::Alloc {
                    source: SourceInfo { span: expr.span },
                    allocator_value,
                    ty: expr.ty.clone(),
                    element_ty: builtin_element_type_at(args, 1, "create"),
                    count: Operand::Const(Constant::Int(1)),
                }
            }
            ExprKind::Call(callee, args)
                if matches!(
                    &callee.kind,
                    ExprKind::Builtin(ysa_syntax::BuiltinKind::AllocatorAlloc)
                ) =>
            {
                let allocator_value = self.lower_expr_operand(&args[0], current, local_ids);
                Rvalue::Alloc {
                    source: SourceInfo { span: expr.span },
                    allocator_value,
                    ty: expr.ty.clone(),
                    element_ty: builtin_element_type_at(args, 1, "alloc"),
                    count: self.lower_expr_operand(&args[2], current, local_ids),
                }
            }
            ExprKind::Call(callee, args)
                if matches!(
                    &callee.kind,
                    ExprKind::Builtin(ysa_syntax::BuiltinKind::GcCollect)
                ) =>
            {
                Rvalue::Collect {
                    source: SourceInfo { span: expr.span },
                    gc: self.lower_expr_operand(&args[0], current, local_ids),
                }
            }
            ExprKind::Call(callee, args)
                if matches!(
                    &callee.kind,
                    ExprKind::Builtin(ysa_syntax::BuiltinKind::AllocatorRealloc)
                ) =>
            {
                let allocator_value = self.lower_expr_operand(&args[0], current, local_ids);
                Rvalue::Realloc {
                    source: SourceInfo { span: expr.span },
                    allocator_value,
                    ty: expr.ty.clone(),
                    value: self.lower_expr_operand(&args[1], current, local_ids),
                    count: self.lower_expr_operand(&args[2], current, local_ids),
                }
            }
            ExprKind::Call(callee, args)
                if matches!(
                    &callee.kind,
                    ExprKind::Builtin(ysa_syntax::BuiltinKind::AllocatorFree)
                ) =>
            {
                Rvalue::Free {
                    source: SourceInfo { span: expr.span },
                    allocator_value: self.lower_expr_operand(&args[0], current, local_ids),
                    value: self.lower_expr_operand(&args[1], current, local_ids),
                }
            }
            ExprKind::Call(callee, args)
                if matches!(
                    &callee.kind,
                    ExprKind::Builtin(ysa_syntax::BuiltinKind::Null)
                ) =>
            {
                let Some(ysa_sema::Value::Type(target_ty)) =
                    args.first().and_then(|arg| arg.const_value.as_ref())
                else {
                    unreachable!("sema requires @null to receive a type argument");
                };
                Rvalue::Use {
                    source: SourceInfo { span: expr.span },
                    ty: target_ty.clone(),
                    operand: Operand::Const(Constant::Null(target_ty.clone())),
                }
            }
            ExprKind::Call(callee, args) => {
                let resolved_canonical_name = expr
                    .resolved_to
                    .as_ref()
                    .and_then(|resolved| resolved.canonical_path.as_ref())
                    .or_else(|| {
                        callee
                            .resolved_to
                            .as_ref()
                            .and_then(|resolved| resolved.canonical_path.as_ref())
                    })
                    .map(|path| path.mangle());
                let (callee_name, safepoint) = if let Some(ysa_sema::Value::ExternProc {
                    symbol,
                    ..
                }) = callee.const_value.as_ref()
                {
                    (symbol.clone(), false)
                } else if let Some(canonical_name) = resolved_canonical_name.clone() {
                    let safepoint = self
                        .gc_enabled_procs
                        .get(&canonical_name)
                        .copied()
                        .unwrap_or(false);
                    (canonical_name, safepoint)
                } else {
                    let Type::Proc {
                        params,
                        return_type,
                    } = &callee.ty
                    else {
                        panic!(
                            "TODO: MIR direct call lowering requires resolved callee canonical path"
                        );
                    };
                    return Rvalue::CallPtr {
                        source: SourceInfo { span: expr.span },
                        ty: expr.ty.clone(),
                        callee: self.lower_expr_operand(callee, current, local_ids),
                        params: params.clone(),
                        return_type: return_type.as_ref().clone(),
                        args: args
                            .iter()
                            .zip(params.iter())
                            .map(|(arg, param)| {
                                self.lower_expr_operand_as(arg, Some(&param.ty), current, local_ids)
                            })
                            .collect(),
                    };
                };
                Rvalue::Call {
                    source: SourceInfo { span: expr.span },
                    ty: expr.ty.clone(),
                    callee: callee_name,
                    abi: if matches!(
                        callee.const_value.as_ref(),
                        Some(ysa_sema::Value::ExternProc { .. })
                    ) {
                        crate::CallAbi::NativeC
                    } else {
                        crate::CallAbi::Ysa
                    },
                    safepoint,
                    args: if let Some(param_types) = resolved_canonical_name
                        .as_ref()
                        .and_then(|name| self.proc_param_types.get(name))
                    {
                        args.iter()
                            .filter(|arg| arg.ty != Type::Type)
                            .zip(param_types.iter())
                            .filter(|(_, (mode, _))| *mode == ParamMode::Runtime)
                            .map(|(arg, (_, param_ty))| {
                                self.lower_expr_operand_as(arg, Some(param_ty), current, local_ids)
                            })
                            .collect()
                    } else {
                        match &callee.ty {
                            Type::Proc { params, .. } => args
                                .iter()
                                .zip(params.iter())
                                .filter(|(_, param)| param.ty != Type::Type)
                                .map(|(arg, param)| {
                                    self.lower_expr_operand_as(
                                        arg,
                                        Some(&param.ty),
                                        current,
                                        local_ids,
                                    )
                                })
                                .collect(),
                            _ => args
                                .iter()
                                .map(|arg| self.lower_expr_operand(arg, current, local_ids))
                                .collect(),
                        }
                    },
                }
            }
            _ => Rvalue::Use {
                source: SourceInfo { span: expr.span },
                ty: contextual_operand_type(expr, expected_ty),
                operand: self.lower_expr_operand_as(expr, expected_ty, current, local_ids),
            },
        }
    }

    fn lower_payload_switch(
        &mut self,
        span: Span,
        source: &Expr,
        payload_ty: Type,
        payload_field: u32,
        source_description: &str,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> (Place, LocalId, BasicBlockId, BasicBlockId) {
        let source = self.lower_expr_operand(source, current, local_ids);
        let Operand::Copy(source_place) = source else {
            panic!("{source_description} source must lower to a place-backed operand");
        };
        let result_local = self.alloc_temp_local(payload_ty.clone());
        let success_block = self.alloc_block();
        let fallback_block = self.alloc_block();
        let join_block = self.alloc_block();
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
        );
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
        self.set_terminator(success_block, Terminator::Goto { target: join_block });
        (source_place, result_local, fallback_block, join_block)
    }

    fn lower_try_operand(
        &mut self,
        span: Span,
        inner: &Expr,
        payload_ty: Type,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> Operand {
        let (source_place, result_local, err_block, join_block) = self.lower_payload_switch(
            span,
            inner,
            payload_ty,
            2,
            "error union `try`",
            current,
            local_ids,
        );

        let return_local = self.alloc_temp_local(self.return_type.clone());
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
        self.set_terminator(
            err_block,
            Terminator::Return {
                source: Some(SourceInfo { span }),
                value: Some(Operand::Copy(Place {
                    local: return_local,
                    projections: PlaceProjections::new(),
                })),
            },
        );
        *current = join_block;
        Operand::Copy(Place {
            local: result_local,
            projections: PlaceProjections::new(),
        })
    }

    fn lower_catch_operand(
        &mut self,
        span: Span,
        source: &Expr,
        binding: Option<&ysa_sema::Binding>,
        block: &Block,
        payload_ty: Type,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> Operand {
        let (source_place, result_local, err_block, join_block) = self.lower_payload_switch(
            span,
            source,
            payload_ty,
            2,
            "error union `catch`",
            current,
            local_ids,
        );

        let mut err_locals = local_ids.clone();
        if let Some(binding) = binding {
            let local_id = LocalId(self.locals.len() as u32);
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
        );
        if !self.is_terminated(err_end) {
            self.set_terminator(err_end, Terminator::Goto { target: join_block });
        }
        *current = join_block;
        Operand::Copy(Place {
            local: result_local,
            projections: PlaceProjections::new(),
        })
    }

    fn lower_orelse_operand(
        &mut self,
        span: Span,
        source: &Expr,
        fallback: &Expr,
        payload_ty: Type,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> Operand {
        let (_source_place, result_local, none_block, join_block) = self.lower_payload_switch(
            span,
            source,
            payload_ty.clone(),
            1,
            "option `orelse`",
            current,
            local_ids,
        );

        let mut none_current = none_block;
        let fallback_value =
            self.lower_rvalue_as(fallback, Some(&payload_ty), &mut none_current, local_ids);
        self.push_statement(
            none_current,
            Statement::Assign {
                source: SourceInfo { span },
                target: Place {
                    local: result_local,
                    projections: PlaceProjections::new(),
                },
                value: fallback_value,
            },
        );
        if !self.is_terminated(none_current) {
            self.set_terminator(none_current, Terminator::Goto { target: join_block });
        }
        *current = join_block;
        Operand::Copy(Place {
            local: result_local,
            projections: PlaceProjections::new(),
        })
    }
}
