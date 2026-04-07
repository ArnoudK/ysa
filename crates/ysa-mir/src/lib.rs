use std::collections::HashMap;
use std::sync::Arc;

use ysa_diagnostics::Span;
use ysa_sema::{
    AggregateKind, AggregateType, AllocatorKind, BinaryOp, Block, CompareOp as SemaCompareOp,
    Decl, DeclId, Expr, ExprKind, ForSource, MatchPattern, ModuleKey, ParamMode, SemanticModule,
    Stmt, Type,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirModule {
    pub source_path: Option<String>,
    pub line_starts: Vec<usize>,
    pub structs: HashMap<(ModuleKey, DeclId), MirStruct>,
    pub functions: Vec<MirFunction>,
}

impl MirModule {
    pub fn line_col(&self, offset: usize) -> (u32, u32) {
        if self.line_starts.is_empty() {
            return (1, 1);
        }

        let line_index = self.line_starts.partition_point(|start| *start <= offset);
        let line_start_index = line_index.saturating_sub(1);
        let line_start = self.line_starts[line_start_index];
        let line = u32::try_from(line_start_index + 1).unwrap_or(u32::MAX);
        let column = u32::try_from(offset.saturating_sub(line_start) + 1).unwrap_or(u32::MAX);
        (line, column)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirStruct {
    pub name: String,
    pub kind: MirAggregateKind,
    pub field_names: Vec<String>,
    pub field_types: Vec<Type>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MirAggregateKind {
    Struct,
    Tag,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirFunction {
    pub name: String,
    pub canonical_name: String,
    pub gc_enabled: bool,
    pub param_count: usize,
    pub locals: Vec<Local>,
    pub blocks: Vec<BasicBlock>,
    pub return_type: Type,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LocalId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BasicBlockId(pub u32);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Local {
    pub name: String,
    pub definition_span: Option<Span>,
    pub ty: Type,
    pub mutable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BasicBlock {
    pub id: BasicBlockId,
    pub statements: Vec<Statement>,
    pub terminator: Terminator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceInfo {
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Statement {
    Assign {
        source: SourceInfo,
        target: Place,
        value: Rvalue,
    },
    Eval {
        source: SourceInfo,
        value: Rvalue,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Terminator {
    Return {
        source: Option<SourceInfo>,
        value: Option<Operand>,
    },
    Goto {
        target: BasicBlockId,
    },
    Switch {
        source: SourceInfo,
        discr: Operand,
        arms: Vec<(Constant, BasicBlockId)>,
        otherwise: Option<BasicBlockId>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub local: LocalId,
    pub projections: Vec<Projection>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Projection {
    Deref,
    Field(u32),
    Index(PlaceIndex),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceIndex {
    Const(i64),
    Local(LocalId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rvalue {
    Use {
        source: SourceInfo,
        ty: Type,
        operand: Operand,
    },
    Binary {
        source: SourceInfo,
        ty: Type,
        lhs: Operand,
        op: BinaryOp,
        rhs: Operand,
    },
    Compare {
        source: SourceInfo,
        ty: Type,
        lhs: Operand,
        op: CompareOp,
        rhs: Operand,
    },
    Not {
        source: SourceInfo,
        operand: Operand,
    },
    AggregateStruct {
        source: SourceInfo,
        ty: Type,
        fields: Vec<Operand>,
    },
    Variant {
        source: SourceInfo,
        ty: Type,
        variant_index: u32,
        payload: Option<Operand>,
    },
    AddressOf {
        source: SourceInfo,
        ty: Type,
        place: Place,
    },
    SliceIndex {
        source: SourceInfo,
        element_ty: Type,
        slice: Operand,
        index: Operand,
    },
    GcEnable {
        source: SourceInfo,
    },
    Alloc {
        source: SourceInfo,
        allocator: AllocatorKind,
        ty: Type,
        element_ty: Type,
        count: Operand,
    },
    Collect {
        source: SourceInfo,
        allocator: AllocatorKind,
    },
    Realloc {
        source: SourceInfo,
        allocator: AllocatorKind,
        ty: Type,
        value: Operand,
        count: Operand,
    },
    Free {
        source: SourceInfo,
        allocator: AllocatorKind,
        value: Operand,
    },
    Call {
        source: SourceInfo,
        ty: Type,
        callee: String,
        safepoint: bool,
        args: Vec<Operand>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operand {
    Const(Constant),
    Copy(Place),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Constant {
    Int(i64),
    Bool(bool),
    String(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareOp {
    Lt,
    Le,
    Eq,
}

pub fn lower_to_mir(module: &SemanticModule) -> MirModule {
    lower_to_mir_with_imports(module, std::iter::empty())
}

pub fn lower_to_mir_with_imports<'a>(
    module: &'a SemanticModule,
    imported_modules: impl IntoIterator<Item = &'a SemanticModule>,
) -> MirModule {
    let imported_modules = imported_modules.into_iter().collect::<Vec<_>>();
    let struct_info =
        build_struct_lowering_info(std::iter::once(module).chain(imported_modules.iter().copied()));
    let gc_enabled_procs = collect_gc_enabled_procs(
        std::iter::once(module).chain(imported_modules.iter().copied()),
    );
    MirModule {
        source_path: match &module.module_key {
            ysa_sema::ModuleKey::SourcePath(path) => Some(path.clone()),
            _ => None,
        },
        line_starts: vec![0],
        structs: build_struct_shapes(&struct_info),
        functions: module
            .decls
            .iter()
            .filter_map(|decl| match decl {
                Decl::Proc(proc) if proc_is_runtime_lowerable(proc) => Some(proc),
                Decl::Proc(_) => None,
                Decl::Const(_) => None,
                Decl::Struct(_) => None,
            })
            .map(|proc| lower_function_to_mir(proc, &struct_info, &gc_enabled_procs))
            .collect(),
    }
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
    field_order: Vec<String>,
    field_indices: HashMap<String, u32>,
    field_types: HashMap<String, Type>,
}

struct FunctionLowerer<'a> {
    struct_info: &'a HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
    gc_enabled_procs: &'a HashMap<String, bool>,
    return_type: Type,
    locals: Vec<Local>,
    blocks: Vec<BasicBlockDraft>,
}

fn lower_function_to_mir(
    proc: &ysa_sema::ProcDecl,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
    gc_enabled_procs: &HashMap<String, bool>,
) -> MirFunction {
    let mut local_ids = HashMap::new();
    let gc_enabled = gc_enabled_procs
        .get(&proc.canonical_path.mangle())
        .copied()
        .unwrap_or(false);
    let mut lowerer = FunctionLowerer {
        struct_info,
        gc_enabled_procs,
        return_type: proc.return_type.clone(),
        locals: proc
            .params
            .iter()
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
        give_target: Option<(LocalId, BasicBlockId)>,
    ) -> BasicBlockId {
        for statement in &block.statements {
            if self.is_terminated(current) {
                break;
            }
            current = self.lower_statement(statement, current, local_ids, give_target);
        }
        current
    }

    fn lower_statement(
        &mut self,
        statement: &Stmt,
        mut current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
        give_target: Option<(LocalId, BasicBlockId)>,
    ) -> BasicBlockId {
        match statement {
            Stmt::Bind {
                span,
                binding,
                value,
            } => {
                if !is_mir_lowerable_type(&binding.ty) || !is_mir_lowerable_type(&value.ty) {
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
                let value = self.lower_rvalue(value, &mut current, local_ids);
                self.push_statement(
                    current,
                    Statement::Assign {
                        source: SourceInfo { span: *span },
                        target: Place {
                            local: local_id,
                            projections: Vec::new(),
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
                let value = self.lower_rvalue(value, &mut current, local_ids);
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
            Stmt::Give { value, .. } => {
                let Some((target_local, join_block)) = give_target else {
                    return current;
                };
                let value = self.lower_rvalue(value, &mut current, local_ids);
                self.push_statement(
                    current,
                    Statement::Assign {
                        source: SourceInfo {
                            span: value_source_span(&value),
                        },
                        target: Place {
                            local: target_local,
                            projections: Vec::new(),
                        },
                        value,
                    },
                );
                self.set_terminator(current, Terminator::Goto { target: join_block });
                current
            }
            Stmt::Return { span, value } => {
                let value = value
                    .as_ref()
                    .filter(|expr| is_mir_lowerable_type(&expr.ty))
                    .map(|expr| self.lower_value_operand(expr, &mut current, local_ids));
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

    fn lower_match(
        &mut self,
        span: Span,
        value: &Expr,
        arms: &[ysa_sema::MatchArm],
        mut current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
        give_target: Option<(LocalId, BasicBlockId)>,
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
        give_target: Option<(LocalId, BasicBlockId)>,
    ) -> BasicBlockId {
        let discr_operand = self.lower_expr_operand(value, &mut current, local_ids);
        let Operand::Copy(option_place) = discr_operand else {
            panic!("option match discr must lower to a place-backed operand");
        };
        let discr = Operand::Copy(Place {
            local: option_place.local,
            projections: [option_place.projections.clone(), vec![Projection::Field(0)]].concat(),
        });
        let payload_place = Place {
            local: option_place.local,
            projections: [option_place.projections, vec![Projection::Field(1)]].concat(),
        };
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
                            projections: Vec::new(),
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
        give_target: Option<(LocalId, BasicBlockId)>,
    ) -> BasicBlockId {
        let discr_operand = self.lower_expr_operand(value, &mut current, local_ids);
        let Operand::Copy(tag_place) = discr_operand else {
            panic!("tag match discr must lower to a place-backed operand");
        };
        let discr = Operand::Copy(Place {
            local: tag_place.local,
            projections: [tag_place.projections.clone(), vec![Projection::Field(0)]].concat(),
        });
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
                            projections: Vec::new(),
                        },
                        value: Rvalue::Use {
                            source: SourceInfo { span },
                            ty: binding.ty.clone(),
                            operand: Operand::Copy(Place {
                                local: tag_place.local,
                                projections: [
                                    tag_place.projections.clone(),
                                    vec![Projection::Field(payload_index)],
                                ]
                                .concat(),
                            }),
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
        give_target: Option<(LocalId, BasicBlockId)>,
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
        let body_end =
            self.lower_block_with_give(&statement.body, body_block, &mut body_locals, give_target);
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
        give_target: Option<(LocalId, BasicBlockId)>,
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
        give_target: Option<(LocalId, BasicBlockId)>,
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
                    projections: Vec::new(),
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
                    projections: Vec::new(),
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
                    projections: Vec::new(),
                },
                value: Rvalue::Compare {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    ty: ty.clone(),
                    lhs: Operand::Copy(Place {
                        local: loop_local,
                        projections: Vec::new(),
                    }),
                    op: if inclusive {
                        CompareOp::Le
                    } else {
                        CompareOp::Lt
                    },
                    rhs: Operand::Copy(Place {
                        local: end_local,
                        projections: Vec::new(),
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
                    projections: Vec::new(),
                }),
                arms: vec![(Constant::Bool(true), body_block)],
                otherwise: Some(join_block),
            },
        );

        let mut body_locals = local_ids.clone();
        body_locals.insert(binding.name.clone(), loop_local);
        let body_end =
            self.lower_block_with_give(&statement.body, body_block, &mut body_locals, give_target);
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
                        projections: Vec::new(),
                    },
                    value: Rvalue::Compare {
                        source: SourceInfo {
                            span: statement.span,
                        },
                        ty: ty.clone(),
                        lhs: Operand::Copy(Place {
                            local: loop_local,
                            projections: Vec::new(),
                        }),
                        op: CompareOp::Lt,
                        rhs: Operand::Copy(Place {
                            local: end_local,
                            projections: Vec::new(),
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
                        projections: Vec::new(),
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
                        projections: Vec::new(),
                    },
                    value: Rvalue::Binary {
                        source: SourceInfo {
                            span: statement.span,
                        },
                        ty: ty.clone(),
                        lhs: Operand::Copy(Place {
                            local: loop_local,
                            projections: Vec::new(),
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
                        projections: Vec::new(),
                    },
                    value: Rvalue::Binary {
                        source: SourceInfo {
                            span: statement.span,
                        },
                        ty: ty.clone(),
                        lhs: Operand::Copy(Place {
                            local: loop_local,
                            projections: Vec::new(),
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
        give_target: Option<(LocalId, BasicBlockId)>,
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
                    projections: Vec::new(),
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
                    projections: Vec::new(),
                },
                value: Rvalue::Compare {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    ty: Type::U64,
                    lhs: Operand::Copy(Place {
                        local: index_local,
                        projections: Vec::new(),
                    }),
                    op: CompareOp::Lt,
                    rhs: Operand::Copy(Place {
                        local: slice_place.local,
                        projections: [slice_place.projections.clone(), vec![Projection::Field(0)]]
                            .concat(),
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
                    projections: Vec::new(),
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
                    projections: Vec::new(),
                },
                value: Rvalue::SliceIndex {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    element_ty: element_ty.clone(),
                    slice: Operand::Copy(slice_place.clone()),
                    index: Operand::Copy(Place {
                        local: index_local,
                        projections: Vec::new(),
                    }),
                },
            },
        );

        let mut body_locals = local_ids.clone();
        if statement.bindings.len() == 2 {
            body_locals.insert(statement.bindings[0].name.clone(), index_local);
        }
        body_locals.insert(item_binding.name.clone(), item_local);
        let body_end =
            self.lower_block_with_give(&statement.body, body_block, &mut body_locals, give_target);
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
                    projections: Vec::new(),
                },
                value: Rvalue::Binary {
                    source: SourceInfo {
                        span: statement.span,
                    },
                    ty: Type::U64,
                    lhs: Operand::Copy(Place {
                        local: index_local,
                        projections: Vec::new(),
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
        let mut projections = Vec::new();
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
                    let Type::Slice { element, .. } = &current_ty else {
                        panic!("TODO: MIR index projection on non-slice place");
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
                            projections: Vec::new(),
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
                projections: Vec::new(),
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
        if expr_can_lower_to_operand(expr) {
            return lower_simple_operand(expr, self.struct_info, local_ids, &self.locals);
        }

        self.lower_expr_operand(expr, current, local_ids)
    }

    fn lower_expr_operand(
        &mut self,
        expr: &Expr,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> Operand {
        if expr_can_lower_to_operand(expr) {
            return lower_simple_operand(expr, self.struct_info, local_ids, &self.locals);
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
            ty: expr.ty.clone(),
            mutable: false,
        });
        let value = self.lower_rvalue(expr, current, local_ids);
        self.push_statement(
            *current,
            Statement::Assign {
                source: SourceInfo { span: expr.span },
                target: Place {
                    local: local_id,
                    projections: Vec::new(),
                },
                value,
            },
        );
        Operand::Copy(Place {
            local: local_id,
            projections: Vec::new(),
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
        match &expr.kind {
            ExprKind::Binary(lhs, op, rhs) => Rvalue::Binary {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                lhs: self.lower_expr_operand(lhs, current, local_ids),
                op: *op,
                rhs: self.lower_expr_operand(rhs, current, local_ids),
            },
            ExprKind::Compare(lhs, op, rhs) => Rvalue::Compare {
                source: SourceInfo { span: expr.span },
                ty: compare_operand_type(lhs, rhs),
                lhs: self.lower_expr_operand(lhs, current, local_ids),
                op: lower_compare_op(*op),
                rhs: self.lower_expr_operand(rhs, current, local_ids),
            },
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
                                panic!(
                                    "TODO: MIR missing struct value field `{}.{field_name}`",
                                    aggregate.name
                                )
                            });
                        self.lower_expr_operand(&field.value, current, local_ids)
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
                payload: value
                    .as_ref()
                    .map(|value| self.lower_expr_operand(value, current, local_ids)),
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
                payload: Some(self.lower_expr_operand(inner, current, local_ids)),
            },
            ExprKind::ErrorUnionErr(inner) => Rvalue::Variant {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                variant_index: 0,
                payload: Some(self.lower_expr_operand(inner, current, local_ids)),
            },
            ExprKind::ErrorUnionOk(inner) => Rvalue::Variant {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                variant_index: 1,
                payload: Some(self.lower_expr_operand(inner, current, local_ids)),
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
            ExprKind::Call(callee, _args)
                if matches!(&callee.kind, ExprKind::Builtin(name) if name == "withGC") =>
            {
                Rvalue::GcEnable {
                    source: SourceInfo { span: expr.span },
                }
            }
            ExprKind::Call(callee, args)
                if matches!(&callee.kind, ExprKind::Builtin(name) if name == "create") =>
            {
                Rvalue::Alloc {
                    source: SourceInfo { span: expr.span },
                    allocator: builtin_allocator_kind(args, "create"),
                    ty: expr.ty.clone(),
                    element_ty: builtin_element_type_at(args, 1, "create"),
                    count: Operand::Const(Constant::Int(1)),
                }
            }
            ExprKind::Call(callee, args)
                if matches!(&callee.kind, ExprKind::Builtin(name) if name == "alloc") =>
            {
                Rvalue::Alloc {
                    source: SourceInfo { span: expr.span },
                    allocator: builtin_allocator_kind(args, "alloc"),
                    ty: expr.ty.clone(),
                    element_ty: builtin_element_type_at(args, 1, "alloc"),
                    count: self.lower_expr_operand(&args[2], current, local_ids),
                }
            }
            ExprKind::Call(callee, args)
                if matches!(&callee.kind, ExprKind::Builtin(name) if name == "collect") =>
            {
                Rvalue::Collect {
                    source: SourceInfo { span: expr.span },
                    allocator: builtin_allocator_kind(args, "collect"),
                }
            }
            ExprKind::Call(callee, args)
                if matches!(&callee.kind, ExprKind::Builtin(name) if name == "realloc") =>
            {
                Rvalue::Realloc {
                    source: SourceInfo { span: expr.span },
                    allocator: builtin_allocator_kind(args, "realloc"),
                    ty: expr.ty.clone(),
                    value: self.lower_expr_operand(&args[1], current, local_ids),
                    count: self.lower_expr_operand(&args[2], current, local_ids),
                }
            }
            ExprKind::Call(callee, args)
                if matches!(&callee.kind, ExprKind::Builtin(name) if name == "free") =>
            {
                Rvalue::Free {
                    source: SourceInfo { span: expr.span },
                    allocator: builtin_allocator_kind(args, "free"),
                    value: self.lower_expr_operand(&args[1], current, local_ids),
                }
            }
            ExprKind::Call(callee, args) => {
                let (callee_name, safepoint) = if let Some(ysa_sema::Value::ExternProc {
                    symbol, ..
                }) = callee.const_value.as_ref()
                {
                    (symbol.clone(), false)
                } else if let Some(canonical_name) = callee
                    .resolved_to
                    .as_ref()
                    .and_then(|resolved| resolved.canonical_path.as_ref())
                    .map(|path| path.mangle())
                {
                    let safepoint = self
                        .gc_enabled_procs
                        .get(&canonical_name)
                        .copied()
                        .unwrap_or(false);
                    (canonical_name, safepoint)
                } else {
                    panic!(
                        "TODO: MIR direct call lowering requires resolved callee canonical path"
                    );
                };
                Rvalue::Call {
                    source: SourceInfo { span: expr.span },
                    ty: expr.ty.clone(),
                    callee: callee_name,
                    safepoint,
                    args: args
                        .iter()
                        .map(|arg| self.lower_expr_operand(arg, current, local_ids))
                        .collect(),
                }
            }
            _ => Rvalue::Use {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                operand: self.lower_expr_operand(expr, current, local_ids),
            },
        }
    }

    fn lower_try_operand(
        &mut self,
        span: Span,
        inner: &Expr,
        payload_ty: Type,
        current: &mut BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> Operand {
        let source = self.lower_expr_operand(inner, current, local_ids);
        let Operand::Copy(source_place) = source else {
            panic!("error union `try` source must lower to a place-backed operand");
        };
        let result_local = self.alloc_temp_local(payload_ty.clone());
        let ok_block = self.alloc_block();
        let err_block = self.alloc_block();
        let join_block = self.alloc_block();
        self.set_terminator(
            *current,
            Terminator::Switch {
                source: SourceInfo { span },
                discr: Operand::Copy(Place {
                    local: source_place.local,
                    projections: [source_place.projections.clone(), vec![Projection::Field(0)]]
                        .concat(),
                }),
                arms: vec![(Constant::Bool(true), ok_block)],
                otherwise: Some(err_block),
            },
        );
        self.push_statement(
            ok_block,
            Statement::Assign {
                source: SourceInfo { span },
                target: Place {
                    local: result_local,
                    projections: Vec::new(),
                },
                value: Rvalue::Use {
                    source: SourceInfo { span },
                    ty: payload_ty,
                    operand: Operand::Copy(Place {
                        local: source_place.local,
                        projections: [source_place.projections.clone(), vec![Projection::Field(2)]]
                            .concat(),
                    }),
                },
            },
        );
        self.set_terminator(ok_block, Terminator::Goto { target: join_block });

        let return_local = self.alloc_temp_local(self.return_type.clone());
        self.push_statement(
            err_block,
            Statement::Assign {
                source: SourceInfo { span },
                target: Place {
                    local: return_local,
                    projections: Vec::new(),
                },
                value: Rvalue::Variant {
                    source: SourceInfo { span },
                    ty: self.return_type.clone(),
                    variant_index: 0,
                    payload: Some(Operand::Copy(Place {
                        local: source_place.local,
                        projections: [source_place.projections, vec![Projection::Field(1)]]
                            .concat(),
                    })),
                },
            },
        );
        self.set_terminator(
            err_block,
            Terminator::Return {
                source: Some(SourceInfo { span }),
                value: Some(Operand::Copy(Place {
                    local: return_local,
                    projections: Vec::new(),
                })),
            },
        );
        *current = join_block;
        Operand::Copy(Place {
            local: result_local,
            projections: Vec::new(),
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
        let source = self.lower_expr_operand(source, current, local_ids);
        let Operand::Copy(source_place) = source else {
            panic!("error union `catch` source must lower to a place-backed operand");
        };
        let result_local = self.alloc_temp_local(payload_ty.clone());
        let ok_block = self.alloc_block();
        let err_block = self.alloc_block();
        let join_block = self.alloc_block();
        self.set_terminator(
            *current,
            Terminator::Switch {
                source: SourceInfo { span },
                discr: Operand::Copy(Place {
                    local: source_place.local,
                    projections: [source_place.projections.clone(), vec![Projection::Field(0)]]
                        .concat(),
                }),
                arms: vec![(Constant::Bool(true), ok_block)],
                otherwise: Some(err_block),
            },
        );
        self.push_statement(
            ok_block,
            Statement::Assign {
                source: SourceInfo { span },
                target: Place {
                    local: result_local,
                    projections: Vec::new(),
                },
                value: Rvalue::Use {
                    source: SourceInfo { span },
                    ty: payload_ty,
                    operand: Operand::Copy(Place {
                        local: source_place.local,
                        projections: [source_place.projections.clone(), vec![Projection::Field(2)]]
                            .concat(),
                    }),
                },
            },
        );
        self.set_terminator(ok_block, Terminator::Goto { target: join_block });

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
                        projections: Vec::new(),
                    },
                    value: Rvalue::Use {
                        source: SourceInfo { span },
                        ty: binding.ty.clone(),
                        operand: Operand::Copy(Place {
                            local: source_place.local,
                            projections: [source_place.projections, vec![Projection::Field(1)]]
                                .concat(),
                        }),
                    },
                },
            );
        }
        let err_end = self.lower_block_with_give(
            block,
            err_block,
            &mut err_locals,
            Some((result_local, join_block)),
        );
        if !self.is_terminated(err_end) {
            self.set_terminator(err_end, Terminator::Goto { target: join_block });
        }
        *current = join_block;
        Operand::Copy(Place {
            local: result_local,
            projections: Vec::new(),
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
        let source = self.lower_expr_operand(source, current, local_ids);
        let Operand::Copy(source_place) = source else {
            panic!("option `orelse` source must lower to a place-backed operand");
        };
        let result_local = self.alloc_temp_local(payload_ty.clone());
        let some_block = self.alloc_block();
        let none_block = self.alloc_block();
        let join_block = self.alloc_block();
        self.set_terminator(
            *current,
            Terminator::Switch {
                source: SourceInfo { span },
                discr: Operand::Copy(Place {
                    local: source_place.local,
                    projections: [source_place.projections.clone(), vec![Projection::Field(0)]]
                        .concat(),
                }),
                arms: vec![(Constant::Bool(true), some_block)],
                otherwise: Some(none_block),
            },
        );
        self.push_statement(
            some_block,
            Statement::Assign {
                source: SourceInfo { span },
                target: Place {
                    local: result_local,
                    projections: Vec::new(),
                },
                value: Rvalue::Use {
                    source: SourceInfo { span },
                    ty: payload_ty.clone(),
                    operand: Operand::Copy(Place {
                        local: source_place.local,
                        projections: [source_place.projections.clone(), vec![Projection::Field(1)]]
                            .concat(),
                    }),
                },
            },
        );
        self.set_terminator(some_block, Terminator::Goto { target: join_block });

        let mut none_current = none_block;
        let fallback_value = self.lower_rvalue(fallback, &mut none_current, local_ids);
        self.push_statement(
            none_current,
            Statement::Assign {
                source: SourceInfo { span },
                target: Place {
                    local: result_local,
                    projections: Vec::new(),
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
            projections: Vec::new(),
        })
    }
}

fn collect_gc_enabled_procs<'a>(
    modules: impl IntoIterator<Item = &'a SemanticModule>,
) -> HashMap<String, bool> {
    let procs = modules
        .into_iter()
        .flat_map(|module| module.decls.iter())
        .filter_map(|decl| match decl {
            ysa_sema::Decl::Proc(proc) if proc_is_runtime_lowerable(proc) => Some(proc),
            _ => None,
        })
        .collect::<Vec<_>>();

    let mut gc_enabled = procs
        .iter()
        .map(|proc| (proc.canonical_path.mangle(), proc_uses_gc_directly(proc)))
        .collect::<HashMap<_, _>>();

    let mut changed = true;
    while changed {
        changed = false;
        for proc in &procs {
            let canonical_name = proc.canonical_path.mangle();
            if gc_enabled.get(&canonical_name).copied().unwrap_or(false) {
                continue;
            }
            if block_calls_gc_enabled(&proc.body, &gc_enabled) {
                gc_enabled.insert(canonical_name, true);
                changed = true;
            }
        }
    }

    gc_enabled
}

fn proc_uses_gc_directly(proc: &ysa_sema::ProcDecl) -> bool {
    proc.params
        .iter()
        .any(|param| param.binding.ty.uses_gc_managed_refs())
        || proc.return_type.uses_gc_managed_refs()
        || block_uses_gc_directly(&proc.body)
}

fn block_uses_gc_directly(block: &Block) -> bool {
    block.statements.iter().any(stmt_uses_gc_directly)
}

fn stmt_uses_gc_directly(statement: &Stmt) -> bool {
    match statement {
        Stmt::Bind { value, .. } | Stmt::Assign { value, .. } | Stmt::Give { value, .. } => {
            expr_uses_gc_directly(value)
        }
        Stmt::Match { value, arms, .. } => {
            expr_uses_gc_directly(value) || arms.iter().any(|arm| block_uses_gc_directly(&arm.block))
        }
        Stmt::For(statement) => match &statement.source {
            ForSource::Slice { value, .. } => {
                expr_uses_gc_directly(value) || block_uses_gc_directly(&statement.body)
            }
            ForSource::Range { start, end, .. } => {
                expr_uses_gc_directly(start)
                    || expr_uses_gc_directly(end)
                    || block_uses_gc_directly(&statement.body)
            }
        },
        Stmt::While(statement) => {
            expr_uses_gc_directly(&statement.condition)
                || block_uses_gc_directly(&statement.body)
        }
        Stmt::Return { value, .. } => value.as_ref().is_some_and(expr_uses_gc_directly),
        Stmt::Expr(expr) => expr_uses_gc_directly(expr),
    }
}

fn block_calls_gc_enabled(block: &Block, gc_enabled: &HashMap<String, bool>) -> bool {
    block.statements
        .iter()
        .any(|statement| stmt_calls_gc_enabled(statement, gc_enabled))
}

fn stmt_calls_gc_enabled(statement: &Stmt, gc_enabled: &HashMap<String, bool>) -> bool {
    match statement {
        Stmt::Bind { value, .. } | Stmt::Assign { value, .. } | Stmt::Give { value, .. } => {
            expr_calls_gc_enabled(value, gc_enabled)
        }
        Stmt::Match { value, arms, .. } => {
            expr_calls_gc_enabled(value, gc_enabled)
                || arms
                    .iter()
                    .any(|arm| block_calls_gc_enabled(&arm.block, gc_enabled))
        }
        Stmt::For(statement) => match &statement.source {
            ForSource::Slice { value, .. } => {
                expr_calls_gc_enabled(value, gc_enabled)
                    || block_calls_gc_enabled(&statement.body, gc_enabled)
            }
            ForSource::Range { start, end, .. } => {
                expr_calls_gc_enabled(start, gc_enabled)
                    || expr_calls_gc_enabled(end, gc_enabled)
                    || block_calls_gc_enabled(&statement.body, gc_enabled)
            }
        },
        Stmt::While(statement) => {
            expr_calls_gc_enabled(&statement.condition, gc_enabled)
                || block_calls_gc_enabled(&statement.body, gc_enabled)
        }
        Stmt::Return { value, .. } => value
            .as_ref()
            .is_some_and(|value| expr_calls_gc_enabled(value, gc_enabled)),
        Stmt::Expr(expr) => expr_calls_gc_enabled(expr, gc_enabled),
    }
}

fn expr_uses_gc_directly(expr: &Expr) -> bool {
    if expr.ty.uses_gc_managed_refs() {
        return true;
    }
    match &expr.kind {
        ExprKind::Call(callee, args) => {
            builtin_call_uses_gc_directly(callee, args)
                || expr_uses_gc_directly(callee)
                || args.iter().any(expr_uses_gc_directly)
        }
        ExprKind::AddressOf(inner)
        | ExprKind::Not(inner)
        | ExprKind::Deref(inner)
        | ExprKind::Try(inner)
        | ExprKind::OptionSome(inner)
        | ExprKind::ErrorUnionOk(inner)
        | ExprKind::ErrorUnionErr(inner) => expr_uses_gc_directly(inner),
        ExprKind::Field(base, _) => expr_uses_gc_directly(base),
        ExprKind::SliceIndex(base, index) => {
            expr_uses_gc_directly(base) || expr_uses_gc_directly(index)
        }
        ExprKind::OrElse(lhs, rhs)
        | ExprKind::Binary(lhs, _, rhs)
        | ExprKind::Compare(lhs, _, rhs) => {
            expr_uses_gc_directly(lhs) || expr_uses_gc_directly(rhs)
        }
        ExprKind::Catch { expr, block, .. } => {
            expr_uses_gc_directly(expr) || block_uses_gc_directly(block)
        }
        ExprKind::StructValueLiteral(fields) => {
            fields.iter().any(|field| expr_uses_gc_directly(&field.value))
        }
        ExprKind::TagValueLiteral { value, .. } => value
            .as_ref()
            .is_some_and(|value| expr_uses_gc_directly(value)),
        ExprKind::Int(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::StructTypeLiteral(_)
        | ExprKind::OptionNone
        | ExprKind::Name(_)
        | ExprKind::InferredMember(_)
        | ExprKind::Builtin(_) => false,
    }
}

fn expr_calls_gc_enabled(expr: &Expr, gc_enabled: &HashMap<String, bool>) -> bool {
    match &expr.kind {
        ExprKind::Call(callee, args) => {
            if let Some(canonical_name) = callee
                .resolved_to
                .as_ref()
                .and_then(|resolved| resolved.canonical_path.as_ref())
                .map(|path| path.mangle())
                && gc_enabled.get(&canonical_name).copied().unwrap_or(false)
            {
                return true;
            }
            expr_calls_gc_enabled(callee, gc_enabled)
                || args.iter().any(|arg| expr_calls_gc_enabled(arg, gc_enabled))
        }
        ExprKind::AddressOf(inner)
        | ExprKind::Not(inner)
        | ExprKind::Deref(inner)
        | ExprKind::Try(inner)
        | ExprKind::OptionSome(inner)
        | ExprKind::ErrorUnionOk(inner)
        | ExprKind::ErrorUnionErr(inner) => expr_calls_gc_enabled(inner, gc_enabled),
        ExprKind::Field(base, _) => expr_calls_gc_enabled(base, gc_enabled),
        ExprKind::SliceIndex(base, index) => {
            expr_calls_gc_enabled(base, gc_enabled) || expr_calls_gc_enabled(index, gc_enabled)
        }
        ExprKind::OrElse(lhs, rhs)
        | ExprKind::Binary(lhs, _, rhs)
        | ExprKind::Compare(lhs, _, rhs) => {
            expr_calls_gc_enabled(lhs, gc_enabled) || expr_calls_gc_enabled(rhs, gc_enabled)
        }
        ExprKind::Catch { expr, block, .. } => {
            expr_calls_gc_enabled(expr, gc_enabled) || block_calls_gc_enabled(block, gc_enabled)
        }
        ExprKind::StructValueLiteral(fields) => fields
            .iter()
            .any(|field| expr_calls_gc_enabled(&field.value, gc_enabled)),
        ExprKind::TagValueLiteral { value, .. } => value
            .as_ref()
            .is_some_and(|value| expr_calls_gc_enabled(value, gc_enabled)),
        ExprKind::Int(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::StructTypeLiteral(_)
        | ExprKind::OptionNone
        | ExprKind::Name(_)
        | ExprKind::InferredMember(_)
        | ExprKind::Builtin(_) => false,
    }
}

fn builtin_call_uses_gc_directly(callee: &Expr, args: &[Expr]) -> bool {
    let ExprKind::Builtin(name) = &callee.kind else {
        return false;
    };
    match name.as_str() {
        "withGC" => true,
        "create" | "alloc" | "collect" | "realloc" => args
            .first()
            .and_then(|allocator| allocator.const_value.as_ref())
            .is_some_and(|value| matches!(value, ysa_sema::Value::Allocator(AllocatorKind::Gc))),
        _ => false,
    }
}

fn lower_match_pattern(
    pattern: &MatchPattern,
    value_ty: &Type,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> Option<Constant> {
    match pattern {
        MatchPattern::Wildcard(_) => None,
        MatchPattern::Int(value, _) => Some(Constant::Int(*value)),
        MatchPattern::Bool(value, _) => Some(Constant::Bool(*value)),
        MatchPattern::String(value, _) => Some(Constant::String(value.clone())),
        MatchPattern::TagVariant { name, .. } => {
            if let Type::ErrorUnion { .. } = value_ty {
                return match name.as_str() {
                    "err" => Some(Constant::Bool(false)),
                    "ok" => Some(Constant::Bool(true)),
                    _ => None,
                };
            }
            if !type_is_tag(value_ty, struct_info) {
                return None;
            }
            Some(Constant::Int(i64::from(tag_variant_index_from_type(
                value_ty,
                name,
                struct_info,
            ))))
        }
        MatchPattern::OptionNone(_) => Some(Constant::Bool(false)),
        MatchPattern::OptionSome { .. } => Some(Constant::Bool(true)),
    }
}

fn value_source_span(value: &Rvalue) -> Span {
    match value {
        Rvalue::Use { source, .. }
        | Rvalue::Binary { source, .. }
        | Rvalue::Compare { source, .. }
        | Rvalue::AggregateStruct { source, .. }
        | Rvalue::Variant { source, .. }
        | Rvalue::AddressOf { source, .. }
        | Rvalue::Not { source, .. }
        | Rvalue::GcEnable { source }
        | Rvalue::Alloc { source, .. }
        | Rvalue::Collect { source, .. }
        | Rvalue::Realloc { source, .. }
        | Rvalue::Free { source, .. }
        | Rvalue::SliceIndex { source, .. }
        | Rvalue::Call { source, .. } => source.span,
    }
}

fn builtin_element_type_at(args: &[Expr], index: usize, builtin_name: &str) -> Type {
    match args.get(index).and_then(|arg| arg.const_value.as_ref()) {
        Some(ysa_sema::Value::Type(ty)) => ty.clone(),
        _ => panic!("builtin `@{builtin_name}` missing type argument during MIR lowering"),
    }
}

fn builtin_allocator_kind(args: &[Expr], builtin_name: &str) -> AllocatorKind {
    match args.first().and_then(|arg| arg.const_value.as_ref()) {
        Some(ysa_sema::Value::Allocator(allocator)) => *allocator,
        _ => panic!("builtin `@{builtin_name}` missing allocator argument during MIR lowering"),
    }
}

fn exhaustive_bool_switch_default(arms: &[(Constant, BasicBlockId)]) -> Option<BasicBlockId> {
    let mut true_target = None;
    let mut false_target = None;
    for (constant, target) in arms {
        match constant {
            Constant::Bool(true) => true_target = Some(*target),
            Constant::Bool(false) => false_target = Some(*target),
            Constant::Int(_) | Constant::String(_) => return None,
        }
    }
    true_target
        .or(false_target)
        .filter(|_| true_target.is_some() && false_target.is_some())
}

fn expr_can_lower_to_operand(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Int(_)
            | ExprKind::Bool(_)
            | ExprKind::String(_)
            | ExprKind::Name(_)
            | ExprKind::Deref(_)
            | ExprKind::Field(_, _)
    )
}

#[cfg(test)]
mod tests {
    use ysa_diagnostics::Span;
    use ysa_sema::{ModuleKey, Stmt, Type, analyze, analyze_with_module_key};
    use ysa_syntax::parse;

    use super::{
        CompareOp, Constant, Operand, Place, Projection, Rvalue, Statement, Terminator,
        lower_to_mir,
    };

    #[test]
    fn lower_to_mir_preserves_source_path_and_binary_span() {
        let source = "main :: proc() i32 {\n    value := 1 + 2\n    return value\n}\n";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);

        assert_eq!(mir.source_path.as_deref(), Some("<memory>"));
        let statement = &mir.functions[0].blocks[0].statements[0];
        let Statement::Assign { value, .. } = statement else {
            panic!("expected assign");
        };
        let Rvalue::Binary { source, .. } = value else {
            panic!("expected binary");
        };
        assert_ne!(source.span, Span::new(0, 0));

        let Stmt::Bind { value: expr, .. } = &analysis
            .module
            .decls
            .iter()
            .find_map(|decl| {
                if let ysa_sema::Decl::Proc(proc) = decl {
                    proc.body.statements.first()
                } else {
                    None
                }
            })
            .expect("expected stmt")
        else {
            panic!("expected bind");
        };
        assert_eq!(source.span, expr.span);
    }

    #[test]
    fn lowers_struct_field_accesses_to_projected_places() {
        let source = r#"
            Vec2 :: struct {
                x : isize,
                y : isize,
            }

            main :: proc(input: mut Vec2) isize {
                point : Vec2 = input
                value :: point.x
                point.x = value
                return value
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let block = &mir.functions[0].blocks[0];

        let Statement::Assign { value, .. } = &block.statements[1] else {
            panic!("expected value binding assignment");
        };
        let Rvalue::Use {
            operand: Operand::Copy(place),
            ..
        } = value
        else {
            panic!("expected projected copy operand");
        };
        assert_eq!(place.projections, vec![Projection::Field(0)]);

        let Statement::Assign { target, .. } = &block.statements[2] else {
            panic!("expected field assignment");
        };
        assert_eq!(target.projections, vec![Projection::Field(0)]);
    }

    #[test]
    fn lowers_typed_struct_value_literals_to_aggregate_rvalues() {
        let source = r#"
            Vec2 :: struct {
                x : i32,
                y : i32,
            }

            main :: proc() i32 {
                point : Vec2 : Vec2.{
                    y: 2,
                    x: 1,
                }
                return point.y
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let block = &mir.functions[0].blocks[0];

        let Statement::Assign { value, .. } = &block.statements[0] else {
            panic!("expected point binding assignment");
        };
        let Rvalue::AggregateStruct { fields, .. } = value else {
            panic!("expected aggregate struct rvalue");
        };
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0], Operand::Const(super::Constant::Int(1)));
        assert_eq!(fields[1], Operand::Const(super::Constant::Int(2)));
    }

    #[test]
    fn lowers_match_statements_to_switch_terminators() {
        let source = r#"
            main :: proc(value: bool) i32 {
                match value {
                    true => {
                        return 1
                    }
                    _ => {
                        return 0
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);

        assert_eq!(mir.functions[0].blocks.len(), 3);
        let Terminator::Switch {
            discr,
            arms,
            otherwise,
            ..
        } = &mir.functions[0].blocks[0].terminator
        else {
            panic!("expected switch terminator");
        };
        assert!(matches!(discr, Operand::Copy(_)));
        assert_eq!(arms.len(), 1);
        assert_eq!(arms[0].0, super::Constant::Bool(true));
        assert_eq!(otherwise, &Some(super::BasicBlockId(2)));
    }

    #[test]
    fn does_not_emit_join_block_when_all_match_arms_return() {
        let source = r#"
            main :: proc() i32 {
                value :: "yes"
                match value {
                    "yes" => {
                        return 7
                    }
                    _ => {
                        return 0
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);

        assert_eq!(mir.functions[0].blocks.len(), 3);
        assert!(
            mir.functions[0]
                .blocks
                .iter()
                .all(|block| !matches!(block.terminator, Terminator::Return { value: None, .. }))
        );
    }

    #[test]
    fn lowers_direct_proc_calls() {
        let source = r#"
            add_one :: proc(value: i32) i32 {
                return value + 1
            }

            main :: proc() i32 {
                result : i32 : add_one(4)
                return result
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let block = &mir.functions[1].blocks[0];

        let Statement::Assign { value, .. } = &block.statements[0] else {
            panic!("expected call assignment");
        };
        let Rvalue::Call {
            callee,
            safepoint,
            args,
            ..
        } = value
        else {
            panic!("expected call rvalue");
        };
        assert_eq!(callee, "<memory>::add_one");
        assert!(!safepoint);
        assert_eq!(args, &vec![Operand::Const(super::Constant::Int(4))]);
    }

    #[test]
    fn lowers_extern_proc_calls_to_symbol_name() {
        let source = r#"
            abs :: @extern(.c, "abs", proc(value: i32) i32)

            main :: proc() i32 {
                result : i32 : abs(-7)
                return result
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let block = &mir.functions[0].blocks[0];

        let Statement::Assign { value, .. } = &block.statements[0] else {
            panic!("expected call assignment");
        };
        let Rvalue::Call {
            callee,
            safepoint,
            args,
            ..
        } = value
        else {
            panic!("expected call rvalue");
        };
        assert_eq!(callee, "abs");
        assert!(!safepoint);
        assert_eq!(args, &vec![Operand::Const(super::Constant::Int(-7))]);
    }

    #[test]
    fn marks_calls_to_gc_enabled_callees_as_safepoints() {
        let source = r#"
            bump :: proc() i32 {
                @withGC()
                return 1
            }

            main :: proc() i32 {
                @withGC()
                result : i32 : bump()
                return result
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let block = &mir.functions[1].blocks[0];

        let Some(Statement::Assign { value, .. }) = block
            .statements
            .iter()
            .find(|statement| matches!(statement, Statement::Assign { .. }))
        else {
            panic!("expected call assignment");
        };
        let Rvalue::Call { safepoint, .. } = value else {
            panic!("expected call rvalue");
        };
        assert!(*safepoint);
    }

    #[test]
    fn marks_gc_enabled_callees_as_safepoints_without_local_with_gc() {
        let source = r#"
            bump :: proc() i32 {
                @withGC()
                return 1
            }

            main :: proc() i32 {
                result : i32 : bump()
                return result
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let block = &mir.functions[1].blocks[0];

        let Some(Statement::Assign { value, .. }) = block
            .statements
            .iter()
            .find(|statement| matches!(statement, Statement::Assign { .. }))
        else {
            panic!("expected call assignment");
        };
        let Rvalue::Call { safepoint, .. } = value else {
            panic!("expected call rvalue");
        };
        assert!(*safepoint);
    }

    #[test]
    fn infers_gc_enabled_callees_from_gc_alloc_without_with_gc() {
        let source = r#"
            make_value :: proc() ^mut i32 {
                value := @create(.gc_alloc, i32)
                return value
            }

            main :: proc() ^mut i32 {
                return make_value()
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);

        assert!(mir.functions[0].gc_enabled);
        let block = &mir.functions[1].blocks[0];
        let Some(Statement::Assign { value, .. }) = block
            .statements
            .iter()
            .find(|statement| matches!(statement, Statement::Assign { .. }))
        else {
            panic!("expected call assignment");
        };
        let Rvalue::Call { safepoint, .. } = value else {
            panic!("expected call rvalue");
        };
        assert!(*safepoint);
    }

    #[test]
    fn lowers_for_range_to_counted_cfg() {
        let source = r#"
            main :: proc() isize {
                sum : isize = 0
                for 0..<5 |index| {
                    sum = sum + index
                }
                return sum
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert_eq!(function.blocks.len(), 5);
        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Compare {
                            op: CompareOp::Lt,
                            ..
                        },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_for_slice_to_index_and_element_access() {
        let source = r#"
            main :: proc(args: []string) u64 {
                count : u64 = 0
                for args |index, item| {
                    count = index + 1
                }
                return count
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert_eq!(function.blocks.len(), 5);
        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::SliceIndex { .. },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_inclusive_for_range_without_unconditional_terminal_increment() {
        let source = r#"
            main :: proc() u8 {
                start : u8 = 255
                seen : bool = false
                for start..=start |value| {
                    seen = true
                }
                match seen {
                    true => {
                        return 0
                    }
                    _ => {
                        return 1
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert!(function.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                Terminator::Switch {
                    otherwise: Some(_),
                    ..
                }
            ) && block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Compare {
                            op: CompareOp::Lt,
                            ..
                        },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_while_to_loop_cfg() {
        let source = r#"
            main :: proc() i32 {
                count : i32 = 0
                keep_going : bool = true
                while keep_going {
                    count = count + 1
                    keep_going = false
                }
                return count
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert!(function.blocks.len() >= 4);
        assert!(function.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                Terminator::Switch {
                    ref arms,
                    otherwise: Some(_),
                    ..
                } if arms.len() == 1 && arms[0].0 == Constant::Bool(true)
            )
        }));
    }

    #[test]
    fn lowers_option_match_to_tag_switch_and_payload_binding() {
        let source = r#"
            Node :: struct {
                value : i32,
                next : ?^Node,
            }

            main :: proc() i32 {
                tail : Node = Node.{
                    value: 32,
                    next: None,
                }
                head : Node = Node.{
                    value: 10,
                    next: Some(^tail),
                }
                match head.next {
                    Some(node) => {
                        return node^.value
                    }
                    None => {
                        return 0
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert!(function.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                Terminator::Switch {
                    ref arms,
                    otherwise: Some(_),
                    ..
                } if arms.iter().any(|(constant, _)| *constant == Constant::Bool(true))
                    && arms.iter().any(|(constant, _)| *constant == Constant::Bool(false))
            )
        }));
        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Use {
                            operand: Operand::Copy(Place {
                                projections,
                                ..
                            }),
                            ..
                        },
                        ..
                    } if projections.last() == Some(&Projection::Field(1))
                )
            })
        }));
    }

    #[test]
    fn lowers_tag_constructor_and_match() {
        let source = r#"
            MyTag :: tag {
                num : i32,
                flag : bool,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.num{7}
                match value {
                    .num |item| => {
                        return item
                    }
                    .flag |_| => {
                        return 0
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert!(matches!(
            function.blocks[0].statements[0],
            Statement::Assign {
                value: Rvalue::Variant {
                    variant_index: 0,
                    ..
                },
                ..
            }
        ));
        assert!(function.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                Terminator::Switch {
                    ref arms,
                    otherwise: Some(_),
                    ..
                } if arms.iter().any(|(constant, _)| *constant == Constant::Int(0))
                    && arms.iter().any(|(constant, _)| *constant == Constant::Int(1))
            )
        }));
    }

    #[test]
    fn lowers_tag_constructor_with_struct_payload() {
        let source = r#"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            MyTag :: tag {
                pair : Pair,
                flag : bool,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.pair{Pair.{
                    left: 10,
                    right: 32,
                }}
                match value {
                    .pair |item| => {
                        return item.right
                    }
                    .flag |_| => {
                        return 0
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Variant {
                            variant_index: 0,
                            ..
                        },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_empty_tag_variant() {
        let source = r#"
            MyTag :: tag {
                empty : void,
                int : i32,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.empty{}
                match value {
                    .empty => {
                        return 0
                    }
                    .int |item| => {
                        return item
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Variant {
                            variant_index: 0,
                            payload: None,
                            ..
                        },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_error_union_match_binding() {
        let source = r#"
            MyError :: error {
                not_found,
            }

            parse :: proc(flag: bool) MyError!i32 {
                match flag {
                    true => {
                        return 7
                    }
                    false => {
                        return MyError.not_found
                    }
                }
            }

            main :: proc() i32 {
                result : MyError!i32 = parse(false)
                match result {
                    .err |err| => {
                        match err {
                            .not_found => {
                                return 42
                            }
                        }
                    }
                    .ok |value| => {
                        return value
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[1];

        assert!(function.locals.iter().any(|local| local.name == "err"));
        assert!(function.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                Terminator::Switch {
                    ref arms,
                    otherwise: Some(_),
                    ..
                } if arms.iter().any(|(constant, _)| *constant == Constant::Bool(false))
                    && arms.iter().any(|(constant, _)| *constant == Constant::Bool(true))
            )
        }));
    }

    #[test]
    fn widens_large_tag_discriminants() {
        let mut source = String::from("Big :: tag {\n");
        for index in 0..260 {
            source.push_str(&format!("    v{index} : void,\n"));
        }
        source.push_str("}\n");

        let parsed = parse(&source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let big = mir
            .structs
            .values()
            .find(|shape| shape.name == "Big")
            .expect("Big shape");
        assert_eq!(big.field_types[0], Type::U16);
    }

    #[test]
    fn lowers_generated_struct_methods_with_anonymous_struct_members() {
        let source = r#"
            ArrayList :: comptime proc(T: type) type {
                return struct {
                    size : usize,
                    items : [](.c_alloc)T,
                    set_first :: proc(self: ArrayList(T), value: T) void {
                        self.items[0] = value
                    }
                    first :: proc(self: ArrayList(T)) T {
                        return self.items[0]
                    }
                }
            }

            main :: proc() i32 {
                list : ArrayList(i32) = ArrayList(i32).{
                    size: 0,
                    items: @alloc(.c_alloc, i32, 1),
                }
                list.set_first(20)
                return list.first()
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze_with_module_key(
            &parsed.module,
            ModuleKey::SourcePath("src/main.ysa".to_string()),
        );
        assert!(analysis.diagnostics.is_empty(), "{:?}", analysis.diagnostics);
        let _mir = lower_to_mir(&analysis.module);
    }

    #[test]
    fn lowers_slice_index_expressions_to_slice_index_rvalues() {
        let source = r#"
            main :: proc(items: []i32) i32 {
                value :: items[0]
                return value
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        assert!(analysis.diagnostics.is_empty(), "{:?}", analysis.diagnostics);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];
        assert!(function.blocks[0].statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::SliceIndex { .. },
                    ..
                }
            )
        }));
    }

    #[test]
    fn lowers_slice_index_assignment_targets_to_index_projections() {
        let source = r#"
            main :: proc(items: []i32) void {
                items[0] = 7
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        assert!(analysis.diagnostics.is_empty(), "{:?}", analysis.diagnostics);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];
        assert!(function.blocks[0].statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    target: Place { projections, .. },
                    ..
                } if matches!(projections.as_slice(), [Projection::Index(_)])
            )
        }));
    }

    #[test]
    fn lowers_address_of_slice_index_places_to_index_projections() {
        let source = r#"
            main :: proc(items: []i32) ^mut i32 {
                return ^items[0]
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        assert!(analysis.diagnostics.is_empty(), "{:?}", analysis.diagnostics);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];
        assert!(function.blocks[0].statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::AddressOf {
                        place: Place { projections, .. },
                        ..
                    },
                    ..
                } if matches!(projections.as_slice(), [Projection::Index(_)])
            )
        }));
    }

    #[test]
    fn lowers_logical_not_rvalues() {
        let source = r#"
            main :: proc() bool {
                value :: not false
                return value
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        assert!(analysis.diagnostics.is_empty(), "{:?}", analysis.diagnostics);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];
        assert!(function.blocks[0].statements.iter().any(|statement| {
            matches!(statement, Statement::Assign { value: Rvalue::Not { .. }, .. })
        }));
    }
}

fn lower_simple_operand(
    expr: &Expr,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
    local_ids: &HashMap<String, LocalId>,
    locals: &[Local],
) -> Operand {
    if let Some(constant) = constant_from_expr(expr) {
        return Operand::Const(constant);
    }

    match &expr.kind {
        ExprKind::Int(value) => Operand::Const(Constant::Int(*value)),
        ExprKind::Bool(value) => Operand::Const(Constant::Bool(*value)),
        ExprKind::String(value) => Operand::Const(Constant::String(value.clone())),
        ExprKind::StructTypeLiteral(_) => {
            unreachable!("compile-time-only struct type literals must not lower into MIR")
        }
        ExprKind::StructValueLiteral(_) => {
            panic!("TODO: MIR struct value literals must lower through Rvalue::AggregateStruct")
        }
        ExprKind::TagValueLiteral { .. } => {
            panic!("TODO: MIR tag value literals must lower through Rvalue::Variant")
        }
        ExprKind::OptionNone => {
            panic!("TODO: MIR option none operands must lower through Rvalue::Variant")
        }
        ExprKind::OptionSome(_) => {
            panic!("TODO: MIR option some operands must lower through Rvalue::Variant")
        }
        ExprKind::ErrorUnionErr(_) | ExprKind::ErrorUnionOk(_) => {
            panic!("TODO: MIR error unions must lower through Rvalue::Variant")
        }
        ExprKind::Try(_) | ExprKind::OrElse(_, _) | ExprKind::Catch { .. } => {
            panic!("TODO: MIR try/orelse/catch must lower through control-flow operand lowering")
        }
        ExprKind::Name(name) => Operand::Copy(Place {
            local: *local_ids
                .get(name)
                .unwrap_or_else(|| panic!("TODO: MIR local `{name}` not found")),
            projections: Vec::new(),
        }),
        ExprKind::InferredMember(name) => {
            unreachable!("compile-time-only inferred member `.{name}` must not lower into MIR")
        }
        ExprKind::Builtin(name) => {
            unreachable!("compile-time-only builtin `@{name}` must not lower into MIR")
        }
        ExprKind::AddressOf(_) => {
            panic!("TODO: MIR address-of operands must lower through Rvalue::AddressOf")
        }
        ExprKind::Not(_) => {
            panic!("TODO: MIR logical not operands must lower through Rvalue::Not")
        }
        ExprKind::SliceIndex(_, _) => {
            panic!("TODO: MIR slice index operands must lower through Rvalue::SliceIndex")
        }
        ExprKind::Deref(base) => {
            let mut place = lower_expr_place(base, struct_info, local_ids, locals);
            place.projections.push(Projection::Deref);
            Operand::Copy(place)
        }
        ExprKind::Field(base, field) => {
            let mut place = lower_expr_place(base, struct_info, local_ids, locals);
            let index = field_projection_index(&base.ty, field, struct_info);
            place.projections.push(Projection::Field(index));
            Operand::Copy(place)
        }
        ExprKind::Call(_, _) => {
            panic!("TODO: MIR call operands must lower through Rvalue::Call")
        }
        ExprKind::Binary(_, _, _) => {
            panic!("TODO: MIR binary operands must lower through Rvalue::Binary")
        }
        ExprKind::Compare(_, _, _) => {
            panic!("TODO: MIR compare operands must lower through Rvalue::Compare")
        }
    }
}

fn lower_compare_op(op: SemaCompareOp) -> CompareOp {
    match op {
        SemaCompareOp::Eq => CompareOp::Eq,
    }
}

fn compare_operand_type(lhs: &Expr, rhs: &Expr) -> Type {
    if lhs.ty == Type::ConstInt && rhs.ty == Type::ConstInt {
        Type::ConstInt
    } else if lhs.ty == Type::ConstInt {
        rhs.ty.clone()
    } else {
        lhs.ty.clone()
    }
}

fn constant_from_expr(expr: &Expr) -> Option<Constant> {
    if matches!(
        expr.resolved_to.as_ref().map(|resolved| &resolved.kind),
        Some(ysa_sema::ResolvedKind::Local)
    ) {
        return None;
    }

    expr.const_value.as_ref().and_then(constant_from_sema_value)
}

fn constant_from_sema_value(value: &ysa_sema::Value) -> Option<Constant> {
    match value {
        ysa_sema::Value::Int(value) => Some(Constant::Int(*value)),
        ysa_sema::Value::Bool(value) => Some(Constant::Bool(*value)),
        ysa_sema::Value::String(value) => Some(Constant::String(value.clone())),
        ysa_sema::Value::OptionNone
        | ysa_sema::Value::OptionSome(_)
        | ysa_sema::Value::Allocator(_)
        | ysa_sema::Value::Abi(_)
        | ysa_sema::Value::Builtin(_)
        | ysa_sema::Value::ExternProc { .. }
        | ysa_sema::Value::Type(_) => None,
    }
}

fn lower_expr_place(
    expr: &Expr,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
    local_ids: &HashMap<String, LocalId>,
    locals: &[Local],
) -> Place {
    match &expr.kind {
        ExprKind::Name(name) => Place {
            local: *local_ids
                .get(name)
                .unwrap_or_else(|| panic!("TODO: MIR local `{name}` not found")),
            projections: Vec::new(),
        },
        ExprKind::Deref(base) => {
            let mut place = lower_expr_place(base, struct_info, local_ids, locals);
            place.projections.push(Projection::Deref);
            place
        }
        ExprKind::Field(base, field) => {
            let mut place = lower_expr_place(base, struct_info, local_ids, locals);
            let index = field_projection_index(&base.ty, field, struct_info);
            place.projections.push(Projection::Field(index));
            place
        }
        _ => panic!("TODO: MIR place lowering requires a place expression"),
    }
}

fn current_field_type(
    ty: &Type,
    field: &str,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> Type {
    match ty {
        Type::Aggregate(aggregate) => struct_info
            .get(&aggregate_key(aggregate))
            .and_then(|info| info.field_types.get(field))
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "TODO: MIR field type missing for `{}.{field}`",
                    aggregate.name
                )
            }),
        Type::Slice {
            element,
            zero_terminated: _,
            gc_managed,
            allocator,
        } => match field {
            "len" => Type::U64,
            "ptr" => Type::Pointer {
                pointee: element.clone(),
                mutable: true,
                gc_managed: *gc_managed,
                allocator: *allocator,
            },
            _ => panic!("TODO: MIR slice field type missing for `{field}`"),
        },
        Type::String => match field {
            "len" => Type::U64,
            "ptr" => Type::Pointer {
                pointee: Arc::new(Type::U8),
                mutable: false,
                gc_managed: false,
                allocator: None,
            },
            _ => panic!("TODO: MIR string field type missing for `{field}`"),
        },
        _ => panic!("TODO: MIR field type propagation for non-aggregate field access `{field}`"),
    }
}

fn aggregate_key(aggregate: &AggregateType) -> (ModuleKey, DeclId) {
    (
        aggregate.module_key.clone().unwrap_or_else(|| {
            panic!(
                "TODO: MIR aggregate `{}` missing module identity",
                aggregate.name
            )
        }),
        aggregate.decl_id,
    )
}

fn field_projection_index(
    ty: &Type,
    field: &str,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> u32 {
    match ty {
        Type::Aggregate(aggregate) => struct_info
            .get(&aggregate_key(aggregate))
            .and_then(|info| info.field_indices.get(field))
            .copied()
            .unwrap_or_else(|| {
                panic!(
                    "TODO: MIR field index missing for `{}.{field}`",
                    aggregate.name
                )
            }),
        Type::Slice { .. } | Type::String => match field {
            "len" => 0,
            "ptr" => 1,
            _ => panic!("TODO: MIR builtin aggregate field index missing for `{field}`"),
        },
        _ => panic!("TODO: MIR field projection requires aggregate base for `{field}`"),
    }
}

fn build_struct_lowering_info<'a>(
    modules: impl IntoIterator<Item = &'a SemanticModule>,
) -> HashMap<(ModuleKey, DeclId), StructLoweringInfo> {
    modules
        .into_iter()
        .flat_map(|module| module.decls.iter())
        .filter_map(|decl| match decl {
            Decl::Struct(item) => Some((
                (item.canonical_path.module.clone(), item.decl_id),
                StructLoweringInfo {
                    name: item.name.clone(),
                    kind: item.kind,
                    field_order: item.fields.iter().map(|field| field.name.clone()).collect(),
                    field_indices: item
                        .fields
                        .iter()
                        .enumerate()
                        .map(|(index, field)| (field.name.clone(), index as u32))
                        .collect(),
                    field_types: item
                        .fields
                        .iter()
                        .map(|field| (field.name.clone(), field.ty.clone()))
                        .collect(),
                },
            )),
            Decl::Const(_) => None,
            Decl::Proc(_) => None,
        })
        .collect()
}

fn proc_is_runtime_lowerable(proc: &ysa_sema::ProcDecl) -> bool {
    !proc.comptime
        && proc
            .params
            .iter()
            .all(|param| matches!(param.mode, ParamMode::Runtime))
        && is_mir_lowerable_type(&proc.return_type)
}

fn is_compile_time_only_type(ty: &Type) -> bool {
    matches!(ty, Type::Type | Type::Allocator | Type::Module(_))
}

fn is_mir_lowerable_type(ty: &Type) -> bool {
    match ty {
        Type::Unknown => false,
        Type::Slice { element, .. } | Type::Option(element) => is_mir_lowerable_type(element),
        Type::ErrorUnion { error, payload } => {
            is_mir_lowerable_type(error) && is_mir_lowerable_type(payload)
        }
        Type::Pointer { pointee, .. } => is_mir_lowerable_type(pointee),
        other => !is_compile_time_only_type(other),
    }
}

fn for_stmt_is_mir_lowerable(statement: &ysa_sema::ForStmt) -> bool {
    match &statement.source {
        ForSource::Slice { value, element_ty } => {
            is_mir_lowerable_type(&value.ty)
                && is_mir_lowerable_type(element_ty)
                && statement
                    .bindings
                    .iter()
                    .all(|binding| is_mir_lowerable_type(&binding.ty))
        }
        ForSource::Range { start, end, ty, .. } => {
            is_mir_lowerable_type(&start.ty)
                && is_mir_lowerable_type(&end.ty)
                && is_mir_lowerable_type(ty)
                && statement
                    .bindings
                    .iter()
                    .all(|binding| is_mir_lowerable_type(&binding.ty))
        }
    }
}

fn build_struct_shapes(
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> HashMap<(ModuleKey, DeclId), MirStruct> {
    struct_info
        .iter()
        .map(|(decl_id, info)| {
            let (field_names, field_types, kind) = match info.kind {
                AggregateKind::Struct => (
                    info.field_order.clone(),
                    info.field_order
                        .iter()
                        .map(|field| {
                            info.field_types.get(field).cloned().unwrap_or_else(|| {
                                panic!("TODO: MIR field type missing for `{}.{field}`", info.name)
                            })
                        })
                        .collect(),
                    MirAggregateKind::Struct,
                ),
                AggregateKind::Tag => {
                    let mut field_names = vec!["$tag".to_string()];
                    field_names.extend(info.field_order.clone());
                    let mut field_types = vec![tag_discriminant_type(info.field_order.len())];
                    field_types.extend(
                        info.field_order
                            .iter()
                            .map(|field| {
                                info.field_types.get(field).cloned().unwrap_or_else(|| {
                                    panic!(
                                        "TODO: MIR field type missing for `{}.{field}`",
                                        info.name
                                    )
                                })
                            })
                            .collect::<Vec<_>>(),
                    );
                    (field_names, field_types, MirAggregateKind::Tag)
                }
            };
            (
                decl_id.clone(),
                MirStruct {
                    name: info.name.clone(),
                    kind,
                    field_names,
                    field_types,
                },
            )
        })
        .collect()
}

fn tag_discriminant_type(variant_count: usize) -> Type {
    if u8::try_from(variant_count.saturating_sub(1)).is_ok() {
        Type::U8
    } else if u16::try_from(variant_count.saturating_sub(1)).is_ok() {
        Type::U16
    } else if u32::try_from(variant_count.saturating_sub(1)).is_ok() {
        Type::U32
    } else {
        Type::U64
    }
}

fn struct_field_order<'a>(
    struct_info: &'a HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
    aggregate: &AggregateType,
) -> &'a [String] {
    let Some(fields) = struct_info.get(&aggregate_key(aggregate)) else {
        panic!("TODO: MIR struct shape missing for `{}`", aggregate.name);
    };
    &fields.field_order
}

fn type_is_tag(ty: &Type, struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>) -> bool {
    match ty {
        Type::Aggregate(aggregate) => struct_info
            .get(&aggregate_key(aggregate))
            .map(|info| matches!(info.kind, AggregateKind::Tag))
            .unwrap_or(false),
        _ => false,
    }
}

fn type_uses_variant_match(
    ty: &Type,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> bool {
    matches!(ty, Type::ErrorUnion { .. }) || type_is_tag(ty, struct_info)
}

fn tag_variant_index_from_type(
    ty: &Type,
    variant_name: &str,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> u32 {
    if let Type::ErrorUnion { .. } = ty {
        return match variant_name {
            "err" => 0,
            "ok" => 1,
            _ => panic!("TODO: MIR error union has no variant `{variant_name}`"),
        };
    }
    let Type::Aggregate(aggregate) = ty else {
        panic!("TODO: MIR tag variant index requires tag type");
    };
    struct_info
        .get(&aggregate_key(aggregate))
        .and_then(|info| info.field_indices.get(variant_name))
        .copied()
        .unwrap_or_else(|| {
            panic!(
                "TODO: MIR tag variant index missing for `{}.{}`",
                aggregate.name, variant_name
            )
        })
}

fn tag_variant_payload_index(
    ty: &Type,
    variant_name: &str,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> u32 {
    if let Type::ErrorUnion { .. } = ty {
        return match variant_name {
            "err" => 1,
            "ok" => 2,
            _ => panic!("TODO: MIR error union has no payload slot `{variant_name}`"),
        };
    }
    1 + tag_variant_index_from_type(ty, variant_name, struct_info)
}
