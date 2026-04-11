use std::collections::HashMap;

use ysa_diagnostics::Span;
use ysa_sema::{DeclId, ModuleKey, Type};

use crate::{Statement, Terminator};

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
