use std::collections::HashMap;

use ysa_diagnostics::Span;
use ysa_sema::{DeclId, ModuleKey, Type};

use crate::{Constant, Operand, Place, Rvalue, Statement, Terminator};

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

    pub fn stats(&self) -> MirStats {
        let mut stats = MirStats {
            struct_count: self.structs.len(),
            function_count: self.functions.len(),
            ..MirStats::default()
        };

        for structure in self.structs.values() {
            stats.struct_field_count += structure.field_names.len();
            stats.string_bytes += structure.name.len();
            stats.string_bytes += structure.field_names.iter().map(String::len).sum::<usize>();
        }

        for function in &self.functions {
            stats.local_count += function.locals.len();
            stats.block_count += function.blocks.len();
            stats.string_bytes += function.name.len() + function.canonical_name.len();
            stats.string_bytes += function
                .locals
                .iter()
                .map(|local| local.name.len())
                .sum::<usize>();

            for block in &function.blocks {
                stats.statement_count += block.statements.len();
                for statement in &block.statements {
                    stats.count_statement(statement);
                }
                stats.count_terminator(&block.terminator);
            }
        }

        stats
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MirStats {
    pub struct_count: usize,
    pub struct_field_count: usize,
    pub function_count: usize,
    pub local_count: usize,
    pub block_count: usize,
    pub statement_count: usize,
    pub rvalue_count: usize,
    pub terminator_count: usize,
    pub operand_count: usize,
    pub place_count: usize,
    pub projection_count: usize,
    pub call_count: usize,
    pub call_arg_count: usize,
    pub switch_arm_count: usize,
    pub string_bytes: usize,
}

impl MirStats {
    fn count_statement(&mut self, statement: &Statement) {
        match statement {
            Statement::Assign { target, value, .. } => {
                self.count_place(target);
                self.count_rvalue(value);
            }
            Statement::Eval { value, .. } => self.count_rvalue(value),
        }
    }

    fn count_terminator(&mut self, terminator: &Terminator) {
        self.terminator_count += 1;
        match terminator {
            Terminator::Return { value, .. } => {
                if let Some(value) = value {
                    self.count_operand(value);
                }
            }
            Terminator::Goto { .. } => {}
            Terminator::Switch {
                discr,
                arms,
                otherwise: _,
                ..
            } => {
                self.count_operand(discr);
                self.switch_arm_count += arms.len();
                for (constant, _) in arms {
                    self.count_constant(constant);
                }
            }
        }
    }

    fn count_rvalue(&mut self, value: &Rvalue) {
        self.rvalue_count += 1;
        match value {
            Rvalue::Use { operand, .. } | Rvalue::Not { operand, .. } => {
                self.count_operand(operand);
            }
            Rvalue::Binary { lhs, rhs, .. } | Rvalue::Compare { lhs, rhs, .. } => {
                self.count_operand(lhs);
                self.count_operand(rhs);
            }
            Rvalue::AggregateStruct { fields, .. } => {
                for field in fields {
                    self.count_operand(field);
                }
            }
            Rvalue::Variant { payload, .. } => {
                if let Some(payload) = payload {
                    self.count_operand(payload);
                }
            }
            Rvalue::AddressOf { place, .. } => self.count_place(place),
            Rvalue::Cast { value, .. } => self.count_operand(value),
            Rvalue::SliceIndex { slice, index, .. } => {
                self.count_operand(slice);
                self.count_operand(index);
            }
            Rvalue::SliceRange {
                slice, start, end, ..
            } => {
                self.count_operand(slice);
                self.count_operand(start);
                if let Some(end) = end {
                    self.count_operand(end);
                }
            }
            Rvalue::MemCopy {
                dst, src, count, ..
            } => {
                self.count_operand(dst);
                self.count_operand(src);
                if let Some(count) = count {
                    self.count_operand(count);
                }
            }
            Rvalue::MemSet { dst, value, .. } => {
                self.count_operand(dst);
                self.count_operand(value);
            }
            Rvalue::GcEnable { .. } | Rvalue::InitGc { .. } => {}
            Rvalue::GcAllocator { gc, .. } | Rvalue::Collect { gc, .. } => {
                self.count_operand(gc);
            }
            Rvalue::Alloc {
                allocator_value,
                count,
                ..
            } => {
                self.count_operand(allocator_value);
                self.count_operand(count);
            }
            Rvalue::Realloc {
                allocator_value,
                value,
                count,
                ..
            } => {
                self.count_operand(allocator_value);
                self.count_operand(value);
                self.count_operand(count);
            }
            Rvalue::Free {
                allocator_value,
                value,
                ..
            } => {
                self.count_operand(allocator_value);
                self.count_operand(value);
            }
            Rvalue::Call { callee, args, .. } => {
                self.call_count += 1;
                self.call_arg_count += args.len();
                self.string_bytes += callee.len();
                for arg in args {
                    self.count_operand(arg);
                }
            }
            Rvalue::CallPtr { callee, args, .. } => {
                self.call_count += 1;
                self.call_arg_count += args.len();
                self.count_operand(callee);
                for arg in args {
                    self.count_operand(arg);
                }
            }
        }
    }

    fn count_operand(&mut self, operand: &Operand) {
        self.operand_count += 1;
        match operand {
            Operand::Const(constant) => self.count_constant(constant),
            Operand::Copy(place) => self.count_place(place),
        }
    }

    fn count_constant(&mut self, constant: &Constant) {
        match constant {
            Constant::String(value) => self.string_bytes += value.len(),
            Constant::ProcRef { symbol, .. } => self.string_bytes += symbol.len(),
            Constant::Int(_)
            | Constant::F32(_)
            | Constant::F64(_)
            | Constant::Bool(_)
            | Constant::Allocator(_)
            | Constant::Null(_) => {}
        }
    }

    fn count_place(&mut self, place: &Place) {
        self.place_count += 1;
        self.projection_count += place.projections.len();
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
