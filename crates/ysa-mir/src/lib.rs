use std::collections::HashMap;
use std::sync::Arc;

use ysa_diagnostics::Span;
use ysa_sema::{
    BinaryOp, Block, Decl, Expr, ExprKind, ForSource, MatchPattern, ParamMode, SemanticModule,
    Stmt, Type,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirModule {
    pub source_path: Option<String>,
    pub structs: HashMap<String, MirStruct>,
    pub functions: Vec<MirFunction>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirStruct {
    pub field_names: Vec<String>,
    pub field_types: Vec<Type>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirFunction {
    pub name: String,
    pub canonical_name: String,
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
    AggregateStruct {
        source: SourceInfo,
        ty: Type,
        fields: Vec<Operand>,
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
    Call {
        source: SourceInfo,
        ty: Type,
        callee: String,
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
}

pub fn lower_to_mir(module: &SemanticModule) -> MirModule {
    let struct_info = build_struct_lowering_info(module);
    MirModule {
        source_path: match &module.module_key {
            ysa_sema::ModuleKey::SourcePath(path) => Some(path.clone()),
            _ => None,
        },
        structs: build_struct_shapes(&struct_info),
        functions: module
            .decls
            .iter()
            .filter_map(|decl| match decl {
                Decl::Proc(proc) if proc_is_runtime_lowerable(proc) => Some(proc),
                Decl::Proc(_) => None,
                Decl::Struct(_) => None,
            })
            .map(|proc| lower_function_to_mir(proc, &struct_info))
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
    field_order: Vec<String>,
    field_indices: HashMap<String, u32>,
    field_types: HashMap<String, Type>,
}

struct FunctionLowerer<'a> {
    struct_info: &'a HashMap<String, StructLoweringInfo>,
    locals: Vec<Local>,
    blocks: Vec<BasicBlockDraft>,
}

fn lower_function_to_mir(
    proc: &ysa_sema::ProcDecl,
    struct_info: &HashMap<String, StructLoweringInfo>,
) -> MirFunction {
    let mut local_ids = HashMap::new();
    let mut lowerer = FunctionLowerer {
        struct_info,
        locals: proc
            .params
            .iter()
            .enumerate()
            .map(|(index, param)| {
                let id = LocalId(index as u32);
                local_ids.insert(param.binding.name.clone(), id);
                Local {
                    name: param.binding.name.clone(),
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
        mut current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
    ) -> BasicBlockId {
        for statement in &block.statements {
            if self.is_terminated(current) {
                break;
            }
            current = self.lower_statement(statement, current, local_ids);
        }
        current
    }

    fn lower_statement(
        &mut self,
        statement: &Stmt,
        current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
    ) -> BasicBlockId {
        match statement {
            Stmt::Bind {
                span,
                binding,
                value,
            } => {
                if is_compile_time_only_type(&binding.ty) || is_compile_time_only_type(&value.ty) {
                    return current;
                }
                let local_id = LocalId(self.locals.len() as u32);
                self.locals.push(Local {
                    name: binding.name.clone(),
                    ty: binding.ty.clone(),
                    mutable: binding.mutable,
                });
                local_ids.insert(binding.name.clone(), local_id);
                let value = self.lower_rvalue(value, current, local_ids);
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
                if is_compile_time_only_type(&target.ty) || is_compile_time_only_type(&value.ty) {
                    return current;
                }
                let value = self.lower_rvalue(value, current, local_ids);
                self.push_statement(
                    current,
                    Statement::Assign {
                        source: SourceInfo { span: *span },
                        target: lower_place(
                            target.root.as_str(),
                            &target.projections,
                            self.struct_info,
                            local_ids,
                            &self.locals,
                        ),
                        value,
                    },
                );
                current
            }
            Stmt::Match { span, value, arms } => {
                if is_compile_time_only_type(&value.ty) {
                    return current;
                }
                self.lower_match(*span, value, arms, current, local_ids)
            }
            Stmt::For(statement) => self.lower_for(statement, current, local_ids),
            Stmt::While(statement) => {
                if is_compile_time_only_type(&statement.condition.ty) {
                    return current;
                }
                self.lower_while(statement, current, local_ids)
            }
            Stmt::Return { span, value } => {
                let value = value
                    .as_ref()
                    .filter(|expr| !is_compile_time_only_type(&expr.ty))
                    .map(|expr| self.lower_value_operand(expr, current, local_ids));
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
                if is_compile_time_only_type(&expr.ty) {
                    return current;
                }
                let value = self.lower_rvalue(expr, current, local_ids);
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
        current: BasicBlockId,
        local_ids: &mut HashMap<String, LocalId>,
    ) -> BasicBlockId {
        let discr = self.lower_expr_operand(value, current, local_ids);
        let mut join = None;
        let mut switch_arms = Vec::new();
        let mut otherwise = None;

        for arm in arms {
            let arm_block = self.alloc_block();
            let mut arm_locals = local_ids.clone();
            let arm_end = self.lower_block(&arm.block, arm_block, &mut arm_locals);
            if !self.is_terminated(arm_end) {
                let join_block = *join.get_or_insert_with(|| self.alloc_block());
                self.set_terminator(arm_end, Terminator::Goto { target: join_block });
            }
            match lower_match_pattern(&arm.pattern) {
                Some(constant) => switch_arms.push((constant, arm_block)),
                None => otherwise = Some(arm_block),
            }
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

        let discr = self.lower_expr_operand(&statement.condition, condition_block, local_ids);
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
        let body_end = self.lower_block(&statement.body, body_block, &mut body_locals);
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
    ) -> BasicBlockId {
        match &statement.source {
            ForSource::Range {
                start,
                end,
                inclusive,
                ty,
            } => self.lower_for_range(statement, start, end, *inclusive, ty, current, local_ids),
            ForSource::Slice { value, element_ty } => {
                self.lower_for_slice(statement, value, element_ty, current, local_ids)
            }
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
    ) -> BasicBlockId {
        let binding = statement
            .bindings
            .first()
            .expect("range for must have a binding");
        let loop_local = LocalId(self.locals.len() as u32);
        self.locals.push(Local {
            name: binding.name.clone(),
            ty: binding.ty.clone(),
            mutable: false,
        });
        let start_operand = self.lower_value_operand(start, current, local_ids);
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
        let end_operand = self.lower_value_operand(end, current, local_ids);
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
        let body_end = self.lower_block(&statement.body, body_block, &mut body_locals);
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
    ) -> BasicBlockId {
        let source_operand = self.lower_value_operand(value, current, local_ids);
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
        let body_end = self.lower_block(&statement.body, body_block, &mut body_locals);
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
            ty,
            mutable: false,
        });
        local_id
    }

    fn push_statement(&mut self, block: BasicBlockId, statement: Statement) {
        self.blocks[block.0 as usize].statements.push(statement);
    }

    fn lower_value_operand(
        &mut self,
        expr: &Expr,
        current: BasicBlockId,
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
        current: BasicBlockId,
        local_ids: &HashMap<String, LocalId>,
    ) -> Operand {
        if expr_can_lower_to_operand(expr) {
            return lower_simple_operand(expr, self.struct_info, local_ids, &self.locals);
        }

        let local_id = LocalId(self.locals.len() as u32);
        self.locals.push(Local {
            name: format!("tmp{}", local_id.0),
            ty: expr.ty.clone(),
            mutable: false,
        });
        let value = self.lower_rvalue(expr, current, local_ids);
        self.push_statement(
            current,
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
        current: BasicBlockId,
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
            ExprKind::StructTypeLiteral(_) => {
                unreachable!("compile-time-only struct type literals must not lower into MIR")
            }
            ExprKind::StructValueLiteral(fields) => {
                let Type::Struct(struct_name) = &expr.ty else {
                    panic!("TODO: MIR struct value literal without struct type");
                };
                let shape = struct_field_order(self.struct_info, struct_name);
                let operands = shape
                    .iter()
                    .map(|field_name| {
                        let field = fields
                            .iter()
                            .find(|field| field.name == *field_name)
                            .unwrap_or_else(|| {
                                panic!(
                                    "TODO: MIR missing struct value field `{struct_name}.{field_name}`"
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
            ExprKind::AddressOf(inner) => Rvalue::AddressOf {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                place: lower_expr_place(inner, self.struct_info, local_ids, &self.locals),
            },
            ExprKind::Call(callee, args) => {
                let Some(canonical_name) = callee
                    .resolved_to
                    .as_ref()
                    .and_then(|resolved| resolved.canonical_path.as_ref())
                    .map(|path| path.mangle())
                else {
                    panic!(
                        "TODO: MIR direct call lowering requires resolved callee canonical path"
                    );
                };
                Rvalue::Call {
                    source: SourceInfo { span: expr.span },
                    ty: expr.ty.clone(),
                    callee: canonical_name,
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
}

fn lower_match_pattern(pattern: &MatchPattern) -> Option<Constant> {
    match pattern {
        MatchPattern::Wildcard(_) => None,
        MatchPattern::Int(value, _) => Some(Constant::Int(*value)),
        MatchPattern::Bool(value, _) => Some(Constant::Bool(*value)),
        MatchPattern::String(value, _) => Some(Constant::String(value.clone())),
    }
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
    use ysa_sema::{Stmt, analyze};
    use ysa_syntax::parse;

    use super::{
        CompareOp, Constant, Operand, Projection, Rvalue, Statement, Terminator, lower_to_mir,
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
        let Rvalue::Call { callee, args, .. } = value else {
            panic!("expected call rvalue");
        };
        assert_eq!(callee, "<memory>::add_one");
        assert_eq!(args, &vec![Operand::Const(super::Constant::Int(4))]);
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
            matches!(block.terminator, Terminator::Switch { otherwise: Some(_), .. })
                && block.statements.iter().any(|statement| {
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
}

fn lower_simple_operand(
    expr: &Expr,
    struct_info: &HashMap<String, StructLoweringInfo>,
    local_ids: &HashMap<String, LocalId>,
    locals: &[Local],
) -> Operand {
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
        ExprKind::Name(name) => Operand::Copy(Place {
            local: *local_ids
                .get(name)
                .unwrap_or_else(|| panic!("TODO: MIR local `{name}` not found")),
            projections: Vec::new(),
        }),
        ExprKind::Builtin(name) => {
            unreachable!("compile-time-only builtin `@{name}` must not lower into MIR")
        }
        ExprKind::AddressOf(_) => {
            panic!("TODO: MIR address-of operands must lower through Rvalue::AddressOf")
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
    }
}

fn lower_place(
    root: &str,
    sema_projections: &[ysa_sema::PlaceProjection],
    struct_info: &HashMap<String, StructLoweringInfo>,
    local_ids: &HashMap<String, LocalId>,
    locals: &[Local],
) -> Place {
    let local = *local_ids
        .get(root)
        .unwrap_or_else(|| panic!("TODO: MIR local `{root}` not found"));
    let mut projections = Vec::new();
    let mut current_ty = locals[local.0 as usize].ty.clone();

    for projection in sema_projections {
        match projection {
            ysa_sema::PlaceProjection::Deref => {
                projections.push(Projection::Deref);
                let Type::Pointer { pointee, .. } = &current_ty else {
                    panic!("TODO: MIR deref projection on non-pointer place");
                };
                current_ty = pointee.as_ref().clone();
            }
            ysa_sema::PlaceProjection::Field(field) => {
                let index = field_projection_index(&current_ty, field.as_str(), struct_info);
                projections.push(Projection::Field(index));
                current_ty = current_field_type(&current_ty, field.as_str(), struct_info);
            }
        }
    }

    Place { local, projections }
}

fn lower_expr_place(
    expr: &Expr,
    struct_info: &HashMap<String, StructLoweringInfo>,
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
    struct_info: &HashMap<String, StructLoweringInfo>,
) -> Type {
    match ty {
        Type::Struct(name) => struct_info
            .get(name)
            .and_then(|info| info.field_types.get(field))
            .cloned()
            .unwrap_or_else(|| panic!("TODO: MIR field type missing for `{name}.{field}`")),
        Type::Slice(element) => match field {
            "len" => Type::U64,
            "ptr" => Type::Pointer {
                pointee: element.clone(),
                mutable: false,
            },
            _ => panic!("TODO: MIR slice field type missing for `{field}`"),
        },
        Type::String => match field {
            "len" => Type::U64,
            "ptr" => Type::Pointer {
                pointee: Arc::new(Type::U8),
                mutable: false,
            },
            _ => panic!("TODO: MIR string field type missing for `{field}`"),
        },
        _ => panic!("TODO: MIR field type propagation for non-aggregate field access `{field}`"),
    }
}

fn field_projection_index(
    ty: &Type,
    field: &str,
    struct_info: &HashMap<String, StructLoweringInfo>,
) -> u32 {
    match ty {
        Type::Struct(name) => struct_info
            .get(name)
            .and_then(|info| info.field_indices.get(field))
            .copied()
            .unwrap_or_else(|| panic!("TODO: MIR field index missing for `{name}.{field}`")),
        Type::Slice(_) | Type::String => match field {
            "len" => 0,
            "ptr" => 1,
            _ => panic!("TODO: MIR builtin aggregate field index missing for `{field}`"),
        },
        _ => panic!("TODO: MIR field projection requires aggregate base for `{field}`"),
    }
}

fn build_struct_lowering_info(module: &SemanticModule) -> HashMap<String, StructLoweringInfo> {
    module
        .decls
        .iter()
        .filter_map(|decl| match decl {
            Decl::Struct(item) => Some((
                item.name.clone(),
                StructLoweringInfo {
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
        && !is_compile_time_only_type(&proc.return_type)
}

fn is_compile_time_only_type(ty: &Type) -> bool {
    matches!(ty, Type::Type | Type::Module(_))
}

fn build_struct_shapes(
    struct_info: &HashMap<String, StructLoweringInfo>,
) -> HashMap<String, MirStruct> {
    struct_info
        .iter()
        .map(|(name, info)| {
            (
                name.clone(),
                MirStruct {
                    field_names: info.field_order.clone(),
                    field_types: info
                        .field_order
                        .iter()
                        .map(|field| {
                            info.field_types.get(field).cloned().unwrap_or_else(|| {
                                panic!("TODO: MIR field type missing for `{name}.{field}`")
                            })
                        })
                        .collect(),
                },
            )
        })
        .collect()
}

fn struct_field_order<'a>(
    struct_info: &'a HashMap<String, StructLoweringInfo>,
    struct_name: &str,
) -> &'a [String] {
    let Some(fields) = struct_info.get(struct_name) else {
        panic!("TODO: MIR struct shape missing for `{struct_name}`");
    };
    &fields.field_order
}
