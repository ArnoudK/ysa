use smallvec::SmallVec;
use ysa_diagnostics::Span;
use ysa_sema::{BinaryOp, RecursionContract, Type};

use crate::{AssertionInfo, BasicBlockId, FunctionId, LocalId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// MIR representation of `SourceInfo`.
pub struct SourceInfo {
    /// The `span` component.
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// MIR alternatives for `CallAbi`.
pub enum CallAbi {
    /// The `Ysa` alternative.
    Ysa,
    /// The `NativeC` alternative.
    NativeC,
    /// Native C call borrowing GC-managed values while collection is excluded.
    NativeCUnsafe,
}

/// Direction of one inline-assembly operand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MirAsmDirection {
    /// Register is read by the assembly.
    In,
    /// Register is written into `place` after the assembly.
    Out,
    /// Register is read and written back into `place`.
    InOut,
}

/// One register-bound inline-assembly operand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirAsmOperand {
    /// Read, written, or updated direction.
    pub direction: MirAsmDirection,
    /// Architecture register name without braces.
    pub register: String,
    /// Input value for `in`/`inout`.
    pub value: Operand,
    /// Target place for `out`/`inout` writes; `None` for `in` operands.
    pub place: Option<Place>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR alternatives for `Statement`.
pub enum Statement {
    /// Typed inline assembly with explicit register-bound operands.
    Asm {
        /// Source span of the statement.
        source: SourceInfo,
        /// Assembly template referencing `$0..$n` operands.
        template: String,
        /// Register-bound operands in declaration order.
        operands: Vec<MirAsmOperand>,
        /// Extra clobbered registers plus `memory`.
        clobbers: Vec<String>,
        /// Whether control never returns from this assembly.
        noreturn: bool,
        /// Declared recursion contract for this assembly boundary.
        contract: RecursionContract,
    },
    /// The `Assign` alternative.
    Assign {
        /// The `source` operand.
        source: SourceInfo,
        /// The `target` operand.
        target: Place,
        /// The `value` operand.
        value: Rvalue,
    },
    /// The `Eval` alternative.
    Eval {
        /// The `source` operand.
        source: SourceInfo,
        /// The `value` operand.
        value: Rvalue,
    },
}

/// What a program reports when it reaches [`Terminator::NoArmMatched`].
pub const NO_ARM_MATCHED: &str =
    "the matched value is none of its type's variants, so no arm of the match accepts it";

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR alternatives for `Terminator`.
pub enum Terminator {
    /// A path no execution reaches: the end of a body that nothing enters, or
    /// the point after `noreturn` assembly.
    Unreachable {
        /// Source construct that ends the path.
        source: SourceInfo,
    },
    /// A `match` whose arms cover every value of its type was given a value
    /// none of them accepts, such as a tag discriminant outside its variants
    /// that native code wrote through a pointer. Execution stops with a
    /// located message.
    NoArmMatched {
        /// The `match` expression.
        source: SourceInfo,
    },
    /// The `Return` alternative.
    Return {
        /// The `source` operand.
        source: Option<SourceInfo>,
        /// The `value` operand.
        value: Option<Operand>,
    },
    /// Continues unconditionally at `target`.
    Goto {
        /// Source construct whose control flow this edge belongs to.
        source: SourceInfo,
        /// The `target` operand.
        target: BasicBlockId,
    },
    /// The `Switch` alternative.
    Switch {
        /// The `source` operand.
        source: SourceInfo,
        /// The `discr` operand.
        discr: Operand,
        /// The `arms` operand.
        arms: Vec<(Constant, BasicBlockId)>,
        /// The `otherwise` operand.
        otherwise: Option<BasicBlockId>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR representation of `Place`.
pub struct Place {
    /// The `local` component.
    pub local: LocalId,
    /// The `projections` component.
    pub projections: PlaceProjections,
}

/// MIR alias for `PlaceProjections`.
pub type PlaceProjections = SmallVec<[Projection; 2]>;
/// MIR alias for `CallOperands`.
pub type CallOperands = SmallVec<[Operand; 4]>;

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR alternatives for `Projection`.
pub enum Projection {
    /// The `Deref` alternative.
    Deref,
    /// The `Field` alternative.
    Field(u32),
    /// The `Index` alternative.
    Index(PlaceIndex),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR alternatives for `PlaceIndex`.
pub enum PlaceIndex {
    /// The `Const` alternative.
    Const(i64),
    /// The `Local` alternative.
    Local(LocalId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Read-modify-write operation used by an atomic instruction.
pub enum AtomicRmwOp {
    /// Replace with the supplied value.
    Exchange,
    /// Add and return the previous value.
    Add,
    /// Subtract and return the previous value.
    Sub,
    /// Bitwise AND and return the previous value.
    And,
    /// Bitwise OR and return the previous value.
    Or,
    /// Bitwise XOR and return the previous value.
    Xor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR alternatives for `Rvalue`.
pub enum Rvalue {
    /// Address of a generated visitor for the typed reference fields in storage.
    TypeTrace {
        /// Source location of the type metadata request.
        source: SourceInfo,
        /// Raw, immutable entry-point pointer type.
        ty: Type,
        /// Element layout described by the visitor.
        element_ty: Type,
    },
    /// Checks a condition using snapshots taken during its evaluation.
    Assert {
        /// Assertion call location.
        source: SourceInfo,
        /// Evaluated boolean condition.
        condition: Operand,
        /// Diagnostic metadata and optional captured values.
        info: Box<AssertionInfo>,
    },
    /// The `Use` alternative.
    Use {
        /// The `source` operand.
        source: SourceInfo,
        /// The `ty` operand.
        ty: Type,
        /// The `operand` operand.
        operand: Operand,
    },
    /// Constructs an atomic value before it becomes shared.
    AtomicInit {
        /// Source location.
        source: SourceInfo,
        /// Atomic result type.
        ty: Type,
        /// Initial underlying value.
        value: Operand,
    },
    /// Atomically loads from a pointer.
    AtomicLoad {
        /// Source location.
        source: SourceInfo,
        /// Loaded value type.
        ty: Type,
        /// Pointer to atomic storage.
        pointer: Operand,
        /// Requested ordering.
        order: ysa_sema::MemoryOrder,
    },
    /// Atomically stores through a mutable pointer.
    AtomicStore {
        /// Source location.
        source: SourceInfo,
        /// Stored value type.
        ty: Type,
        /// Pointer to atomic storage.
        pointer: Operand,
        /// New value.
        value: Operand,
        /// Requested ordering.
        order: ysa_sema::MemoryOrder,
    },
    /// Performs a volatile load through a pointer; the access cannot be
    /// merged, elided, or reordered by the optimizer.
    VolatileLoad {
        /// Source location.
        source: SourceInfo,
        /// Loaded value type.
        ty: Type,
        /// Pointer to volatile storage.
        pointer: Operand,
    },
    /// Performs a volatile store through a mutable pointer.
    VolatileStore {
        /// Source location.
        source: SourceInfo,
        /// Stored value type.
        ty: Type,
        /// Pointer to volatile storage.
        pointer: Operand,
        /// New value.
        value: Operand,
    },
    /// Performs an atomic read-modify-write and returns the previous value.
    AtomicRmw {
        /// Source location.
        source: SourceInfo,
        /// Underlying value type.
        ty: Type,
        /// Pointer to atomic storage.
        pointer: Operand,
        /// Read-modify-write operation.
        op: AtomicRmwOp,
        /// Operation operand.
        value: Operand,
        /// Requested ordering.
        order: ysa_sema::MemoryOrder,
    },
    /// Performs compare-exchange and returns the observed previous value.
    AtomicCompareExchange {
        /// Source location.
        source: SourceInfo,
        /// Underlying value type.
        ty: Type,
        /// Pointer to atomic storage.
        pointer: Operand,
        /// Expected current value.
        expected: Operand,
        /// Desired replacement value.
        desired: Operand,
        /// Success ordering.
        success: ysa_sema::MemoryOrder,
        /// Failure ordering.
        failure: ysa_sema::MemoryOrder,
    },
    /// The `Binary` alternative.
    Binary {
        /// The `source` operand.
        source: SourceInfo,
        /// The `ty` operand.
        ty: Type,
        /// The `lhs` operand.
        lhs: Operand,
        /// The `op` operand.
        op: BinaryOp,
        /// The `rhs` operand.
        rhs: Operand,
    },
    /// The `Compare` alternative.
    Compare {
        /// The `source` operand.
        source: SourceInfo,
        /// The `ty` operand.
        ty: Type,
        /// The `lhs` operand.
        lhs: Operand,
        /// The `op` operand.
        op: crate::CompareOp,
        /// The `rhs` operand.
        rhs: Operand,
    },
    /// The `Not` alternative.
    Not {
        /// The `source` operand.
        source: SourceInfo,
        /// The `operand` operand.
        operand: Operand,
    },
    /// The `AggregateStruct` alternative.
    AggregateStruct {
        /// The `source` operand.
        source: SourceInfo,
        /// The `ty` operand.
        ty: Type,
        /// The `fields` operand.
        fields: Vec<Operand>,
    },
    /// Copies one value into all elements of a fixed array.
    ArraySplat {
        /// Source location.
        source: SourceInfo,
        /// Fixed-array result type.
        ty: Type,
        /// Element value, evaluated once before construction.
        value: Operand,
    },
    /// The `Variant` alternative.
    Variant {
        /// The `source` operand.
        source: SourceInfo,
        /// The `ty` operand.
        ty: Type,
        /// The `variant_index` operand.
        variant_index: u32,
        /// The `payload` operand.
        payload: Option<Operand>,
    },
    /// The `AddressOf` alternative.
    AddressOf {
        /// The `source` operand.
        source: SourceInfo,
        /// The `ty` operand.
        ty: Type,
        /// The `place` operand.
        place: Place,
    },
    /// The `Cast` alternative.
    Cast {
        /// The `source` operand.
        source: SourceInfo,
        /// The `kind` operand.
        kind: CastKind,
        /// The `ty` operand.
        ty: Type,
        /// The `source_ty` operand.
        source_ty: Type,
        /// The `value` operand.
        value: Operand,
    },
    /// The `SliceIndex` alternative.
    SliceIndex {
        /// The `source` operand.
        source: SourceInfo,
        /// The `element_ty` operand.
        element_ty: Type,
        /// The `slice` operand.
        slice: Operand,
        /// The `index` operand.
        index: Operand,
    },
    /// Creates a bounded view of pointer-backed storage.
    SliceFromPtr {
        /// Original source location.
        source: SourceInfo,
        /// Result slice type.
        ty: Type,
        /// Pointer to the first element.
        ptr: Operand,
        /// Number of elements.
        len: Operand,
    },
    /// The `SliceRange` alternative.
    SliceRange {
        /// The `source` operand.
        source: SourceInfo,
        /// The `ty` operand.
        ty: Type,
        /// The `slice` operand.
        slice: Operand,
        /// The `start` operand.
        start: Operand,
        /// The `end` operand.
        end: Option<Operand>,
    },
    /// The `MemCopy` alternative.
    MemCopy {
        /// The `source` operand.
        source: SourceInfo,
        /// The `dst` operand.
        dst: Operand,
        /// The `src` operand.
        src: Operand,
        /// The `count` operand.
        count: Option<Operand>,
    },
    /// The `MemSet` alternative.
    MemSet {
        /// The `source` operand.
        source: SourceInfo,
        /// The `dst` operand.
        dst: Operand,
        /// The `value` operand.
        value: Operand,
    },
    /// The `GcEnable` alternative.
    GcEnable {
        /// The `source` operand.
        source: SourceInfo,
    },
    /// The `InitGc` alternative.
    InitGc {
        /// The `source` operand.
        source: SourceInfo,
        /// The ordinary built-in GC struct type.
        ty: Type,
    },
    /// Starts a native thread whose entry is registered with the owning GC runtime.
    GcSpawn {
        /// Source location of the spawn operation.
        source: SourceInfo,
        /// GC value whose runtime owns the spawned thread.
        gc: Operand,
        /// Named managed entry procedure.
        function: FunctionId,
        /// Opaque userdata passed to the entry procedure.
        arg: Operand,
        /// Pointer receiving the native thread handle.
        out: Operand,
    },
    /// Joins a native thread owned by a GC runtime.
    GcJoin {
        /// Source location of the join operation.
        source: SourceInfo,
        /// GC value whose runtime owns the thread.
        gc: Operand,
        /// Runtime-issued thread handle to claim and join.
        handle: Operand,
    },
    /// The `Call` alternative.
    Call {
        /// The `source` operand.
        source: SourceInfo,
        /// The `ty` operand.
        ty: Type,
        /// The `callee` operand.
        callee: CallTarget,
        /// The `abi` operand.
        abi: CallAbi,
        /// The `safepoint` operand.
        safepoint: bool,
        /// The `args` operand.
        args: Box<CallOperands>,
        /// Declared runtime parameter types, retained when constants have no intrinsic width.
        params: std::sync::Arc<[Type]>,
    },
    /// The `CallPtr` alternative.
    CallPtr {
        /// The `source` operand.
        source: SourceInfo,
        /// The `ty` operand.
        ty: Type,
        /// The `callee` operand.
        callee: Operand,
        /// The `params` operand.
        params: ysa_sema::ProcTypeParams,
        /// The `return_type` operand.
        return_type: Type,
        /// The `args` operand.
        args: Box<CallOperands>,
    },
    /// Constructs a callable with an explicitly allocated environment.
    Closure {
        /// Source location.
        source: SourceInfo,
        /// Resulting callable type, excluding the environment parameter.
        ty: Type,
        /// Environment-taking code procedure.
        function: FunctionId,
        /// Explicit raw environment pointer.
        environment: Operand,
    },
    /// Erases an object pointer behind an immutable protocol method table.
    ProtocolObject {
        /// Source location.
        source: SourceInfo,
        /// Dynamic protocol result type.
        ty: Type,
        /// Concrete object pointer.
        object: Operand,
        /// Concrete method functions in protocol declaration order.
        methods: Box<[FunctionId]>,
    },
    /// Calls a method through a dynamic protocol table.
    ProtocolCall {
        /// Source location.
        source: SourceInfo,
        /// Call result type.
        ty: Type,
        /// Dynamic protocol object.
        object: Operand,
        /// Zero-based immutable table slot.
        method_index: u32,
        /// Runtime parameters after the erased receiver.
        params: ysa_sema::ProcTypeParams,
        /// User-supplied arguments.
        args: Box<CallOperands>,
    },
}

impl Rvalue {
    /// Returns the source information attached to this operation.
    #[must_use]
    pub fn source(&self) -> &SourceInfo {
        match self {
            Self::TypeTrace { source, .. }
            | Self::Assert { source, .. }
            | Self::Use { source, .. }
            | Self::AtomicInit { source, .. }
            | Self::AtomicLoad { source, .. }
            | Self::AtomicStore { source, .. }
            | Self::VolatileLoad { source, .. }
            | Self::VolatileStore { source, .. }
            | Self::AtomicRmw { source, .. }
            | Self::AtomicCompareExchange { source, .. }
            | Self::Binary { source, .. }
            | Self::Compare { source, .. }
            | Self::Not { source, .. }
            | Self::AggregateStruct { source, .. }
            | Self::ArraySplat { source, .. }
            | Self::Variant { source, .. }
            | Self::AddressOf { source, .. }
            | Self::Cast { source, .. }
            | Self::SliceIndex { source, .. }
            | Self::SliceFromPtr { source, .. }
            | Self::SliceRange { source, .. }
            | Self::MemCopy { source, .. }
            | Self::MemSet { source, .. }
            | Self::GcEnable { source }
            | Self::InitGc { source, .. }
            | Self::GcSpawn { source, .. }
            | Self::GcJoin { source, .. }
            | Self::Call { source, .. }
            | Self::CallPtr { source, .. }
            | Self::Closure { source, .. }
            | Self::ProtocolObject { source, .. }
            | Self::ProtocolCall { source, .. } => source,
        }
    }

    /// Returns the semantic type produced by this MIR operation.
    #[must_use]
    pub fn result_type(&self) -> Type {
        match self {
            Self::TypeTrace { ty, .. }
            | Self::Use { ty, .. }
            | Self::AtomicInit { ty, .. }
            | Self::AtomicLoad { ty, .. }
            | Self::VolatileLoad { ty, .. }
            | Self::AtomicRmw { ty, .. }
            | Self::AtomicCompareExchange { ty, .. }
            | Self::Binary { ty, .. }
            | Self::AggregateStruct { ty, .. }
            | Self::ArraySplat { ty, .. }
            | Self::Variant { ty, .. }
            | Self::AddressOf { ty, .. }
            | Self::Cast { ty, .. }
            | Self::SliceFromPtr { ty, .. }
            | Self::SliceRange { ty, .. }
            | Self::Call { ty, .. }
            | Self::CallPtr { ty, .. }
            | Self::Closure { ty, .. }
            | Self::ProtocolObject { ty, .. }
            | Self::ProtocolCall { ty, .. }
            | Self::InitGc { ty, .. } => ty.clone(),
            Self::Compare { .. } | Self::Not { .. } => Type::Bool,
            Self::SliceIndex { element_ty, .. } => element_ty.clone(),
            Self::Assert { .. }
            | Self::MemCopy { .. }
            | Self::MemSet { .. }
            | Self::VolatileStore { .. }
            | Self::AtomicStore { .. }
            | Self::GcEnable { .. } => Type::Unit,
            Self::GcSpawn { .. } | Self::GcJoin { .. } => Type::I32,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR alternatives for `Operand`.
pub enum Operand {
    /// The `Const` alternative.
    Const(Constant),
    /// The `Copy` alternative.
    Copy(Place),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR alternatives for `Constant`.
pub enum Constant {
    /// The `Int` alternative.
    Int(i64),
    /// The `F32` alternative.
    F32(u32),
    /// The `F64` alternative.
    F64(u64),
    /// The `Bool` alternative.
    Bool(bool),
    /// The `String` alternative.
    String(String),
    /// The `Null` alternative.
    Null(Type),
    /// The `ProcRef` alternative.
    ProcRef {
        /// Referenced MIR function.
        function: FunctionId,
        /// Procedure value type.
        ty: Type,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR alternatives for `CallTarget`.
pub enum CallTarget {
    /// The `Function` alternative.
    Function(FunctionId),
    /// The `Extern` alternative.
    Extern {
        /// Native symbol named by the declaration.
        symbol: String,
        /// Declared recursion contract for this native boundary.
        contract: RecursionContract,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// MIR alternatives for `CastKind`.
pub enum CastKind {
    /// The `Int` alternative.
    Int,
    /// The `Truncate` alternative.
    Truncate,
    /// The `Ptr` alternative.
    Ptr,
    /// Integer to the nearest float of the target type.
    FloatFromInt,
    /// Float to integer, rounding toward zero; traps on NaN, infinities, and values out of range.
    IntFromFloat,
    /// Float to float with IEEE rounding.
    Float,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// MIR alternatives for `CompareOp`.
pub enum CompareOp {
    /// The `Lt` alternative.
    Lt,
    /// The `Le` alternative.
    Le,
    /// The `Eq` alternative.
    Eq,
    /// The `FloatLt` alternative.
    FloatLt,
    /// The `FloatLe` alternative.
    FloatLe,
    /// The `FloatEq` alternative.
    FloatEq,
}
