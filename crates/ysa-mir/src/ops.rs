use smallvec::SmallVec;
use ysa_diagnostics::Span;
use ysa_sema::{AllocatorKind, BinaryOp, Type};

use crate::{BasicBlockId, LocalId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceInfo {
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallAbi {
    Ysa,
    NativeC,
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
    pub projections: PlaceProjections,
}

pub type PlaceProjections = SmallVec<[Projection; 2]>;
pub type CallOperands = SmallVec<[Operand; 4]>;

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
        op: crate::CompareOp,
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
    Cast {
        source: SourceInfo,
        kind: CastKind,
        ty: Type,
        source_ty: Type,
        value: Operand,
    },
    SliceIndex {
        source: SourceInfo,
        element_ty: Type,
        slice: Operand,
        index: Operand,
    },
    SliceRange {
        source: SourceInfo,
        ty: Type,
        slice: Operand,
        start: Operand,
        end: Option<Operand>,
    },
    MemCopy {
        source: SourceInfo,
        dst: Operand,
        src: Operand,
        count: Option<Operand>,
    },
    MemSet {
        source: SourceInfo,
        dst: Operand,
        value: Operand,
    },
    GcEnable {
        source: SourceInfo,
    },
    InitGc {
        source: SourceInfo,
    },
    GcAllocator {
        source: SourceInfo,
        gc: Operand,
    },
    Alloc {
        source: SourceInfo,
        allocator_value: Operand,
        ty: Type,
        element_ty: Type,
        count: Operand,
    },
    Collect {
        source: SourceInfo,
        gc: Operand,
    },
    Realloc {
        source: SourceInfo,
        allocator_value: Operand,
        ty: Type,
        value: Operand,
        count: Operand,
    },
    Free {
        source: SourceInfo,
        allocator_value: Operand,
        value: Operand,
    },
    Call {
        source: SourceInfo,
        ty: Type,
        callee: String,
        abi: CallAbi,
        safepoint: bool,
        args: CallOperands,
    },
    CallPtr {
        source: SourceInfo,
        ty: Type,
        callee: Operand,
        params: ysa_sema::ProcTypeParams,
        return_type: Type,
        args: CallOperands,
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
    F32(u32),
    F64(u64),
    Bool(bool),
    String(String),
    Allocator(AllocatorKind),
    Null(Type),
    ProcRef { symbol: String, ty: Type },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CastKind {
    Int,
    Truncate,
    Ptr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareOp {
    Lt,
    Le,
    Eq,
    FloatLt,
    FloatLe,
    FloatEq,
}
