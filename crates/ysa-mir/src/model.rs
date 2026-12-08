use std::{collections::BTreeMap, fmt, sync::Arc};

use ysa_diagnostics::Span;
use ysa_sema::{
    AggregateKey, AggregateType, CanonicalPath, DeclId, ModuleKey, RecursionContract, Type,
};

use crate::{
    CallAbi, CallTarget, Constant, Operand, Place, Projection, Rvalue, Statement, Terminator,
};

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR representation of `MirModule`.
pub struct MirModule {
    /// The `source_path` component.
    pub source_path: Option<String>,
    /// The `structs` component.
    pub structs: MirStructTable,
    /// The `functions` component.
    pub functions: Vec<MirFunction>,
    /// Module-level assembly lines emitted verbatim into the object file.
    pub global_asm: Vec<MirGlobalAsm>,
}

/// One module-level assembly line with its declared recursion contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirGlobalAsm {
    /// The raw assembly text.
    pub text: String,
    /// Declared recursion contract for this assembly boundary.
    pub contract: RecursionContract,
}

impl MirModule {
    /// Reports whether any procedure requires a collector context.
    #[must_use]
    pub fn uses_gc(&self) -> bool {
        self.functions.iter().any(|function| function.gc_enabled)
    }

    /// Performs the MIR `function` operation.
    #[must_use]
    pub fn function(&self, id: FunctionId) -> Option<&MirFunction> {
        self.functions.get(id.0 as usize)
    }

    /// Resolves the semantic type reached by a MIR place.
    ///
    /// # Errors
    ///
    /// Returns a structured error when a local or projection is malformed.
    pub fn place_type(&self, function: &MirFunction, place: &Place) -> Result<Type, MirTypeError> {
        self.place_type_from_locals(&function.locals, place)
    }

    /// Resolves a place type against an explicit local table.
    ///
    /// # Errors
    ///
    /// Returns a structured error when a local or projection is malformed.
    pub fn place_type_from_locals(
        &self,
        locals: &[Local],
        place: &Place,
    ) -> Result<Type, MirTypeError> {
        let root = locals
            .get(place.local.0 as usize)
            .ok_or_else(|| MirTypeError::new(format!("local {} does not exist", place.local.0)))?;
        self.project_place_type(&root.ty, &place.projections)
    }

    /// Resolves the type reached by a projection sequence.
    ///
    /// # Errors
    ///
    /// Returns a structured error when a projection is incompatible with its base type.
    pub fn project_place_type(
        &self,
        root: &Type,
        projections: &[Projection],
    ) -> Result<Type, MirTypeError> {
        let mut current = root.clone();
        for projection in projections {
            current = match projection {
                Projection::Deref => match current {
                    Type::Pointer { pointee, .. } => pointee.as_ref().clone(),
                    other => {
                        return Err(MirTypeError::new(format!(
                            "deref projection requires a pointer, found `{}`",
                            other.display()
                        )));
                    }
                },
                Projection::Index(_) => match current {
                    Type::Slice { element, .. }
                    | Type::UnknownArray { element, .. }
                    | Type::FixedArray { element, .. } => element.as_ref().clone(),
                    other => {
                        return Err(MirTypeError::new(format!(
                            "index projection requires an indexable value, found `{}`",
                            other.display()
                        )));
                    }
                },
                Projection::Field(index) => self.projected_field_type(&current, *index)?,
            };
        }
        Ok(current)
    }

    /// Resolves the type of a MIR field projection from the module's aggregate table.
    ///
    /// # Errors
    ///
    /// Returns a structured error for missing aggregate layouts and invalid field indices.
    pub fn projected_field_type(&self, ty: &Type, index: u32) -> Result<Type, MirTypeError> {
        match ty {
            Type::Aggregate(aggregate) => {
                let shape = self.structs.get_aggregate(aggregate).ok_or_else(|| {
                    MirTypeError::new(format!(
                        "missing MIR aggregate shape for `{}`",
                        aggregate.name
                    ))
                })?;
                shape
                    .field_types
                    .get(index as usize)
                    .cloned()
                    .ok_or_else(|| {
                        MirTypeError::new(format!(
                            "field index {index} is out of bounds for `{}`",
                            aggregate.name
                        ))
                    })
            }
            Type::Slice {
                element, mutable, ..
            } => match index {
                0 => Ok(Type::U64),
                1 => Ok(Type::UnknownArray {
                    element: Arc::clone(element),
                    zero_terminated: false,
                    mutable: *mutable,
                }),
                _ => Err(MirTypeError::new(format!(
                    "slice field index {index} is out of bounds"
                ))),
            },
            Type::Option(inner) => match index {
                0 => Ok(Type::Bool),
                1 => Ok(inner.as_ref().clone()),
                _ => Err(MirTypeError::new(format!(
                    "option field index {index} is out of bounds"
                ))),
            },
            Type::ErrorUnion { error, payload } => match index {
                0 => Ok(Type::Bool),
                1 => Ok(error.as_ref().clone()),
                2 => Ok(payload.as_ref().clone()),
                _ => Err(MirTypeError::new(format!(
                    "error-union field index {index} is out of bounds"
                ))),
            },
            Type::String => match index {
                0 => Ok(Type::U64),
                1 => Ok(Type::UnknownArray {
                    element: Arc::new(Type::U8),
                    zero_terminated: false,
                    mutable: false,
                }),
                _ => Err(MirTypeError::new(format!(
                    "string field index {index} is out of bounds"
                ))),
            },
            other => Err(MirTypeError::new(format!(
                "field projection requires an aggregate value, found `{}`",
                other.display()
            ))),
        }
    }

    /// Resolves an operand type from constants or the referenced place.
    ///
    /// # Errors
    ///
    /// Returns a structured error when a copied place is malformed.
    pub fn operand_type(
        &self,
        function: &MirFunction,
        operand: &Operand,
    ) -> Result<Type, MirTypeError> {
        match operand {
            Operand::Const(Constant::Int(_)) => Ok(Type::ConstInt),
            Operand::Const(Constant::F32(_)) => Ok(Type::F32),
            Operand::Const(Constant::F64(_)) => Ok(Type::F64),
            Operand::Const(Constant::Bool(_)) => Ok(Type::Bool),
            Operand::Const(Constant::String(_)) => Ok(Type::String),
            Operand::Const(Constant::Null(ty) | Constant::ProcRef { ty, .. }) => Ok(ty.clone()),
            Operand::Copy(place) => self.place_type(function, place),
        }
    }

    /// Performs the MIR `stats` operation.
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
            stats.string_bytes += function.name.len();
            stats.string_bytes += function
                .canonical_path
                .segments
                .iter()
                .map(|segment| segment.len())
                .sum::<usize>();
            if let Some(instantiation) = &function.canonical_path.instantiation {
                stats.string_bytes += instantiation.len();
            }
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

#[derive(Clone, Debug, PartialEq, Eq)]
/// A malformed MIR type or projection relationship.
pub struct MirTypeError {
    /// Human-readable description of the invalid relationship.
    pub message: String,
}

impl MirTypeError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for MirTypeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for MirTypeError {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
/// MIR representation of `MirStructTable`.
pub struct MirStructTable {
    by_key: BTreeMap<AggregateKey, MirStruct>,
}

impl MirStructTable {
    /// Performs the MIR `new` operation.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Performs the MIR `insert` operation.
    pub fn insert(&mut self, module_key: ModuleKey, decl_id: DeclId, shape: MirStruct) {
        self.by_key.insert(
            AggregateKey {
                module: module_key,
                decl_id,
                generated_identity: None,
            },
            shape,
        );
    }

    /// Performs the MIR `get_key` operation.
    #[must_use]
    pub fn get_key(&self, key: &AggregateKey) -> Option<&MirStruct> {
        self.by_key.get(key)
    }

    /// Performs the MIR `get_aggregate` operation.
    #[must_use]
    pub fn get_aggregate(&self, aggregate: &AggregateType) -> Option<&MirStruct> {
        let key = self.key_for_aggregate(aggregate)?;
        self.by_key.get(key)
    }

    /// Resolves an aggregate strictly by its semantic identity.
    #[must_use]
    pub fn key_for_aggregate(&self, aggregate: &AggregateType) -> Option<&AggregateKey> {
        let key = aggregate.resolved_key()?;
        self.by_key.get_key_value(&key).map(|(stored, _)| stored)
    }

    /// Performs the MIR `values` operation.
    pub fn values(&self) -> impl Iterator<Item = &MirStruct> {
        self.by_key.values()
    }

    /// Performs the MIR `iter` operation.
    pub fn iter(&self) -> impl Iterator<Item = (&AggregateKey, &MirStruct)> {
        self.by_key.iter()
    }

    /// Performs the MIR `len` operation.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_key.len()
    }

    /// Performs the MIR `is_empty` operation.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }
}

impl FromIterator<(AggregateKey, MirStruct)> for MirStructTable {
    fn from_iter<T: IntoIterator<Item = (AggregateKey, MirStruct)>>(iter: T) -> Self {
        Self {
            by_key: iter.into_iter().collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// MIR representation of `MirStats`.
pub struct MirStats {
    /// The `struct_count` component.
    pub struct_count: usize,
    /// The `struct_field_count` component.
    pub struct_field_count: usize,
    /// The `function_count` component.
    pub function_count: usize,
    /// The `local_count` component.
    pub local_count: usize,
    /// The `block_count` component.
    pub block_count: usize,
    /// The `statement_count` component.
    pub statement_count: usize,
    /// The `rvalue_count` component.
    pub rvalue_count: usize,
    /// The `terminator_count` component.
    pub terminator_count: usize,
    /// The `operand_count` component.
    pub operand_count: usize,
    /// The `place_count` component.
    pub place_count: usize,
    /// The `projection_count` component.
    pub projection_count: usize,
    /// The `call_count` component.
    pub call_count: usize,
    /// The `call_arg_count` component.
    pub call_arg_count: usize,
    /// The `switch_arm_count` component.
    pub switch_arm_count: usize,
    /// The `string_bytes` component.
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
            Statement::Asm { operands, .. } => {
                self.operand_count += operands.len();
            }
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
            Terminator::Unreachable { .. }
            | Terminator::NoArmMatched { .. }
            | Terminator::Goto { .. } => {}
            Terminator::Switch { discr, arms, .. } => {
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
            Rvalue::Assert {
                condition, info, ..
            } => {
                self.count_operand(condition);
                if let Some(report) = &info.report {
                    self.string_bytes += report.condition_text.len();
                    self.string_bytes += report
                        .capture_sources
                        .iter()
                        .map(|source| source.label.len())
                        .sum::<usize>();
                }
                for capture in &info.captures {
                    self.count_operand(&capture.snapshot);
                }
            }
            Rvalue::Use { operand, .. }
            | Rvalue::ArraySplat { value: operand, .. }
            | Rvalue::AtomicInit { value: operand, .. }
            | Rvalue::AtomicLoad {
                pointer: operand, ..
            }
            | Rvalue::VolatileLoad {
                pointer: operand, ..
            }
            | Rvalue::Not { operand, .. } => {
                self.count_operand(operand);
            }
            Rvalue::Closure { environment, .. } => self.count_operand(environment),
            Rvalue::ProtocolObject { object, .. } => self.count_operand(object),
            Rvalue::VolatileStore { .. } => self.count_volatile_store(value),
            Rvalue::AtomicStore { .. }
            | Rvalue::AtomicRmw { .. }
            | Rvalue::AtomicCompareExchange { .. } => self.count_atomic_rvalue(value),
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
            Rvalue::SliceFromPtr { ptr, len, .. } => {
                self.count_operand(ptr);
                self.count_operand(len);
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
            Rvalue::MemCopy { .. } | Rvalue::MemSet { .. } => self.count_memory_rvalue(value),
            Rvalue::TypeTrace { .. } | Rvalue::GcEnable { .. } | Rvalue::InitGc { .. } => {}
            Rvalue::GcSpawn { gc, arg, out, .. } => {
                self.count_operand(gc);
                self.count_operand(arg);
                self.count_operand(out);
            }
            Rvalue::GcJoin { gc, handle, .. } => {
                self.count_operand(gc);
                self.count_operand(handle);
            }
            Rvalue::Call { .. } | Rvalue::CallPtr { .. } => self.count_call_rvalue(value),
            Rvalue::ProtocolCall { object, args, .. } => {
                self.count_operand(object);
                for arg in args.iter() {
                    self.count_operand(arg);
                }
            }
        }
    }

    fn count_volatile_store(&mut self, value: &Rvalue) {
        if let Rvalue::VolatileStore { pointer, value, .. } = value {
            self.count_operand(pointer);
            self.count_operand(value);
        }
    }

    fn count_memory_rvalue(&mut self, value: &Rvalue) {
        match value {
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
            _ => {}
        }
    }

    fn count_atomic_rvalue(&mut self, value: &Rvalue) {
        match value {
            Rvalue::AtomicStore { pointer, value, .. }
            | Rvalue::AtomicRmw { pointer, value, .. } => {
                self.count_operand(pointer);
                self.count_operand(value);
            }
            Rvalue::AtomicCompareExchange {
                pointer,
                expected,
                desired,
                ..
            } => {
                self.count_operand(pointer);
                self.count_operand(expected);
                self.count_operand(desired);
            }
            _ => {}
        }
    }

    fn count_call_rvalue(&mut self, value: &Rvalue) {
        self.call_count += 1;
        match value {
            Rvalue::Call { callee, args, .. } => {
                self.call_arg_count += args.len();
                if let CallTarget::Extern { symbol, .. } = callee {
                    self.string_bytes += symbol.len();
                }
                for arg in args.iter() {
                    self.count_operand(arg);
                }
            }
            Rvalue::CallPtr { callee, args, .. } => {
                self.call_arg_count += args.len();
                self.count_operand(callee);
                for arg in args.iter() {
                    self.count_operand(arg);
                }
            }
            _ => {}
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
            Constant::ProcRef { .. }
            | Constant::Int(_)
            | Constant::F32(_)
            | Constant::F64(_)
            | Constant::Bool(_)
            | Constant::Null(_) => {}
        }
    }

    fn count_place(&mut self, place: &Place) {
        self.place_count += 1;
        self.projection_count += place.projections.len();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR representation of `MirStruct`.
pub struct MirStruct {
    /// The `name` component.
    pub name: String,
    /// The `kind` component.
    pub kind: MirAggregateKind,
    /// The `field_names` component.
    pub field_names: Vec<String>,
    /// The `field_types` component.
    pub field_types: Vec<Type>,
}

impl MirStruct {
    /// What the C ABI sees of this aggregate.
    #[must_use]
    pub fn native_c_fields(&self) -> ysa_sema::NativeCAggregateFields<'_> {
        match self.kind {
            MirAggregateKind::Union => ysa_sema::NativeCAggregateFields::Union,
            MirAggregateKind::Tag {
                explicit_repr: true,
            } => self.field_types.first().map_or(
                ysa_sema::NativeCAggregateFields::UnrepresentedTag,
                ysa_sema::NativeCAggregateFields::Tag,
            ),
            MirAggregateKind::Tag {
                explicit_repr: false,
            } => ysa_sema::NativeCAggregateFields::UnrepresentedTag,
            MirAggregateKind::Struct | MirAggregateKind::Flags | MirAggregateKind::Opaque => {
                ysa_sema::NativeCAggregateFields::Struct(&self.field_types)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// MIR alternatives for `MirAggregateKind`.
pub enum MirAggregateKind {
    /// The `Struct` alternative.
    Struct,
    /// A tag: its first field is the discriminant. With an explicit
    /// representation it crosses the C ABI as that integer.
    Tag {
        /// Whether the tag declares its representation, as in `tag(u32)`.
        explicit_repr: bool,
    },
    /// Nominal scalar flags metadata.
    Flags,
    /// Untagged union with overlapping plain-data scalar members.
    Union,
    /// Representation-hidden aggregate usable only behind pointers.
    Opaque,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR representation of `MirFunction`.
pub struct MirFunction {
    /// The `name` component.
    pub name: String,
    /// The `canonical_path` component.
    pub canonical_path: CanonicalPath,
    /// Original source shared by procedures from the same file, including generated bodies.
    pub source: Option<Arc<ysa_diagnostics::SourceFile>>,
    /// Explicit native export attached to this procedure, when declared in source.
    pub export: Option<MirExport>,
    /// Requires a collector context for direct GC operations or resolved GC callees.
    pub gc_enabled: bool,
    /// The `param_count` component.
    pub param_count: usize,
    /// The `locals` component.
    pub locals: Vec<Local>,
    /// The `blocks` component.
    pub blocks: Vec<BasicBlock>,
    /// The `return_type` component.
    pub return_type: Type,
}

impl MirFunction {
    /// Returns the original file path for diagnostics and debug information.
    #[must_use]
    pub fn source_path(&self) -> Option<&str> {
        if let Some(source) = &self.source {
            return Some(&source.path);
        }
        match &self.canonical_path.module {
            ModuleKey::SourcePath(path) => Some(path.as_ref()),
            _ => None,
        }
    }

    /// Translates a source byte offset using this procedure's own source.
    #[must_use]
    pub fn line_col(&self, offset: usize) -> (u32, u32) {
        self.source.as_ref().map_or((1, 1), |source| {
            let location = source.line_col(offset);
            (
                u32::try_from(location.line).unwrap_or(u32::MAX),
                u32::try_from(location.column).unwrap_or(u32::MAX),
            )
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Native symbol contract carried from source through MIR.
pub struct MirExport {
    /// Exact native symbol name.
    pub symbol: String,
    /// Additional native names for the same procedure.
    pub aliases: Vec<String>,
    /// Whether the symbol can be replaced by a strong definition at link time.
    pub weak: bool,
    /// Whether the symbol is hidden outside the linked object or image.
    pub hidden: bool,
    /// Optional native object section for the procedure body.
    pub section: Option<String>,
    /// Export calling convention.
    pub abi: CallAbi,
    /// Source span of the export declaration.
    pub span: Span,
}

impl MirExport {
    /// Whether native code enters the procedure directly, as the process entry
    /// point `_start`, instead of through a generated C-ABI entry point.
    #[must_use]
    pub fn enters_directly(&self) -> bool {
        self.symbol == "_start" || self.aliases.iter().any(|alias| alias == "_start")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// MIR representation of `FunctionId`.
pub struct FunctionId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// MIR representation of `LocalId`.
pub struct LocalId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// MIR representation of `BasicBlockId`.
pub struct BasicBlockId(pub u32);

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR representation of `Local`.
pub struct Local {
    /// The `name` component.
    pub name: String,
    /// The `definition_span` component.
    pub definition_span: Option<Span>,
    /// The `ty` component.
    pub ty: Type,
    /// The `mutable` component.
    pub mutable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR representation of `BasicBlock`.
pub struct BasicBlock {
    /// The `id` component.
    pub id: BasicBlockId,
    /// The `statements` component.
    pub statements: Vec<Statement>,
    /// The `terminator` component.
    pub terminator: Terminator,
}
