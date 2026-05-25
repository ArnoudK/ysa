use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use inkwell::{
    AddressSpace, IntPredicate, OptimizationLevel,
    attributes::AttributeLoc,
    basic_block::BasicBlock,
    builder::Builder,
    context::Context,
    debug_info::{
        AsDIScope, DICompileUnit, DIDerivedType, DIFile, DIFlags, DIFlagsConstants, DILexicalBlock,
        DISubprogram, DIType, DWARFEmissionKind, DWARFSourceLanguage, DebugInfoBuilder,
    },
    module::FlagBehavior,
    module::Module,
    passes::PassBuilderOptions,
    targets::{
        CodeModel, FileType, InitializationConfig, RelocMode, Target as LlvmTarget, TargetData,
        TargetMachine,
    },
    types::{AnyType, BasicMetadataTypeEnum, BasicType, BasicTypeEnum, StructType},
    values::{
        AsValueRef, BasicMetadataValueEnum, BasicValue, BasicValueEnum, FunctionValue,
        InstructionValue, IntValue, PointerValue, StructValue,
    },
};
use llvm_sys::debuginfo::LLVMDIBuilderInsertDeclareRecordBefore;
use ysa_mir::{
    BasicBlockId, CallAbi, CastKind, CompareOp, Constant, MirFunction, MirModule, Operand, Place,
    PlaceIndex, Projection, Rvalue, SourceInfo, Statement, Terminator,
};
use ysa_sema::{
    AggregateType, AllocatorKind, BinaryOp, DeclId, ModuleKey, NativeCAbiRegisterKind,
    NativeCAggregatePassMode, Type, classify_native_c_aggregate_pass_mode,
};
pub use ysa_target::{Target, TargetArch, TargetKind, TargetOs};

const DW_ATE_ADDRESS: u32 = 1;
const DW_ATE_BOOLEAN: u32 = 2;
const DW_ATE_FLOAT: u32 = 4;
const DW_ATE_SIGNED: u32 = 5;
const DW_ATE_UNSIGNED: u32 = 7;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendError {
    Unsupported(String),
    InvalidMir(String),
    Llvm(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendFailure {
    pub error: BackendError,
    pub llvm_ir: Option<String>,
}

impl From<BackendError> for BackendFailure {
    fn from(error: BackendError) -> Self {
        Self {
            error,
            llvm_ir: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodegenOptions {
    pub target: Target,
    pub emit_ir: bool,
    pub optimize: bool,
    pub llvm: LlvmTargetOptions,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LlvmTargetOptions {
    pub cpu: String,
    pub features: Vec<String>,
    pub reloc_model: LlvmRelocationModel,
    pub code_model: LlvmCodeModel,
}

impl Default for LlvmTargetOptions {
    fn default() -> Self {
        Self {
            cpu: "generic".to_string(),
            features: Vec::new(),
            reloc_model: LlvmRelocationModel::Default,
            code_model: LlvmCodeModel::Default,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LlvmRelocationModel {
    Default,
    Static,
    Pic,
    DynamicNoPic,
}

impl LlvmRelocationModel {
    fn into_inkwell(self) -> RelocMode {
        match self {
            Self::Default => RelocMode::Default,
            Self::Static => RelocMode::Static,
            Self::Pic => RelocMode::PIC,
            Self::DynamicNoPic => RelocMode::DynamicNoPic,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LlvmCodeModel {
    Default,
    Small,
    Kernel,
    Medium,
    Large,
}

impl LlvmCodeModel {
    fn into_inkwell(self) -> CodeModel {
        match self {
            Self::Default => CodeModel::Default,
            Self::Small => CodeModel::Small,
            Self::Kernel => CodeModel::Kernel,
            Self::Medium => CodeModel::Medium,
            Self::Large => CodeModel::Large,
        }
    }
}

impl Default for CodegenOptions {
    fn default() -> Self {
        Self {
            target: Target::LINUX_X86_64,
            emit_ir: false,
            optimize: false,
            llvm: LlvmTargetOptions::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutionPlan {
    pub program: String,
    pub args: Vec<String>,
}

pub const ENTRY_WRAPPER_NAME: &str = "ysa_main_entry";

impl ExecutionPlan {
    pub fn for_binary(target: Target, path: impl Into<String>) -> Self {
        let path = path.into();
        match target.qemu_binary() {
            Some(qemu) => Self {
                program: qemu.to_string(),
                args: vec![path],
            },
            None => Self {
                program: path,
                args: Vec::new(),
            },
        }
    }
}

pub fn emit_llvm_ir(
    module: &MirModule,
    options: &CodegenOptions,
) -> Result<String, BackendFailure> {
    initialize_llvm();
    let context = Context::create();
    let target_machine = create_target_machine(options.target, options.optimize, &options.llvm)
        .map_err(BackendFailure::from)?;
    let llvm_module = lower_module(&context, module, &target_machine, options.target)?;
    verify_module(&llvm_module)?;
    Ok(llvm_module.print_to_string().to_string())
}

pub fn emit_object(
    module: &MirModule,
    options: &CodegenOptions,
) -> Result<Vec<u8>, BackendFailure> {
    initialize_llvm();
    let context = Context::create();
    let target_machine = create_target_machine(options.target, options.optimize, &options.llvm)
        .map_err(BackendFailure::from)?;
    let llvm_module = lower_module(&context, module, &target_machine, options.target)?;
    verify_module(&llvm_module)?;
    let buffer = target_machine
        .write_to_memory_buffer(&llvm_module, FileType::Object)
        .map_err(|error| capture_failure(BackendError::Llvm(error.to_string()), &llvm_module))?;
    Ok(buffer.as_slice().to_vec())
}

fn initialize_llvm() {
    LlvmTarget::initialize_x86(&InitializationConfig::default());
    LlvmTarget::initialize_aarch64(&InitializationConfig::default());
}

fn create_target_machine(
    target: Target,
    optimize: bool,
    llvm_options: &LlvmTargetOptions,
) -> Result<TargetMachine, BackendError> {
    let triple = inkwell::targets::TargetTriple::create(target.llvm_triple());
    let llvm_target =
        LlvmTarget::from_triple(&triple).map_err(|error| BackendError::Llvm(error.to_string()))?;
    let optimization = if optimize {
        OptimizationLevel::Default
    } else {
        OptimizationLevel::None
    };
    llvm_target
        .create_target_machine(
            &triple,
            &llvm_options.cpu,
            &llvm_options.features.join(","),
            optimization,
            llvm_options.reloc_model.into_inkwell(),
            llvm_options.code_model.into_inkwell(),
        )
        .ok_or_else(|| {
            BackendError::Llvm(format!(
                "failed to create LLVM target machine for `{}`",
                target.llvm_triple()
            ))
        })
}

fn lower_module<'ctx>(
    context: &'ctx Context,
    mir: &MirModule,
    target_machine: &TargetMachine,
    target: Target,
) -> Result<Module<'ctx>, BackendFailure> {
    let module_name = mir.source_path.as_deref().unwrap_or("ysa");
    let llvm_module = context.create_module(module_name);
    llvm_module.set_triple(&inkwell::targets::TargetTriple::create(
        target.llvm_triple(),
    ));
    llvm_module.set_data_layout(&target_machine.get_target_data().get_data_layout());

    let builder = context.create_builder();
    {
        let mut lowerer = ModuleLowerer::new(context, builder, &llvm_module, mir, target)
            .map_err(BackendFailure::from)?;
        lowerer
            .define_structs()
            .map_err(|error| capture_failure(error, &llvm_module))?;
        lowerer
            .declare_functions()
            .map_err(|error| capture_failure(error, &llvm_module))?;
        lowerer
            .lower_functions()
            .map_err(|error| capture_failure(error, &llvm_module))?;
        lowerer
            .define_entry_wrapper()
            .map_err(|error| capture_failure(error, &llvm_module))?;
        if lowerer.module_uses_gc() {
            lowerer
                .define_gc_safepoint_poll()
                .map_err(|error| capture_failure(error, &llvm_module))?;
            if lowerer.function_values.contains_key("ysa_gc_alloc") {
                lowerer
                    .define_gc_alloc_wrapper()
                    .map_err(|error| capture_failure(error, &llvm_module))?;
            }
            if lowerer.function_values.contains_key("ysa_gc_realloc") {
                lowerer
                    .define_gc_realloc_wrapper()
                    .map_err(|error| capture_failure(error, &llvm_module))?;
            }
        }
        if let Some(debug) = lowerer.debug.as_ref() {
            debug.builder.finalize();
        }
    }
    if module_uses_gc(mir) {
        llvm_module
            .run_passes(
                "function(mem2reg),function(place-safepoints),module(rewrite-statepoints-for-gc)",
                target_machine,
                PassBuilderOptions::create(),
            )
            .map_err(|error| {
                capture_failure(BackendError::Llvm(error.to_string()), &llvm_module)
            })?;
    }
    Ok(llvm_module)
}

fn verify_module(module: &Module<'_>) -> Result<(), BackendFailure> {
    module
        .verify()
        .map_err(|error| capture_failure(BackendError::Llvm(error.to_string()), module))
}

fn capture_failure(error: BackendError, module: &Module<'_>) -> BackendFailure {
    BackendFailure {
        error,
        llvm_ir: Some(module.print_to_string().to_string()),
    }
}

struct ModuleLowerer<'ctx, 'mir, 'm> {
    context: &'ctx Context,
    builder: Builder<'ctx>,
    module: &'m Module<'ctx>,
    mir: &'mir MirModule,
    target: Target,
    target_data: TargetData,
    debug: Option<ModuleDebugInfo<'ctx>>,
    debug_aggregate_types: RefCell<HashMap<(ModuleKey, DeclId), DIDerivedType<'ctx>>>,
    gc_trace_functions: RefCell<HashMap<String, FunctionValue<'ctx>>>,
    gc_hidden_functions: HashSet<String>,
    struct_types: HashMap<(ModuleKey, DeclId), StructType<'ctx>>,
    function_values: HashMap<String, FunctionValue<'ctx>>,
}

struct ModuleDebugInfo<'ctx> {
    builder: DebugInfoBuilder<'ctx>,
    compile_unit: DICompileUnit<'ctx>,
    file: DIFile<'ctx>,
}

#[derive(Clone, Copy)]
enum ExternAbiKind {
    NativeC,
}

enum ExternParamAbi<'ctx> {
    Direct(BasicTypeEnum<'ctx>),
    Split {
        coercion_ty: StructType<'ctx>,
        field_types: Vec<BasicTypeEnum<'ctx>>,
    },
}

struct FunctionLowerer<'ctx, 'a, 'mir, 'm> {
    module: &'a ModuleLowerer<'ctx, 'mir, 'm>,
    builder: &'a Builder<'ctx>,
    function: &'mir MirFunction,
    llvm_function: FunctionValue<'ctx>,
    debug_scope: Option<DISubprogram<'ctx>>,
    lexical_blocks: RefCell<HashMap<(u32, u32), DILexicalBlock<'ctx>>>,
    blocks: Vec<BasicBlock<'ctx>>,
    gc_allocator: Option<PointerValue<'ctx>>,
    locals: Vec<PointerValue<'ctx>>,
}

fn mir_struct_shape<'a>(
    mir: &'a MirModule,
    aggregate: &ysa_sema::AggregateType,
) -> Option<&'a ysa_mir::MirStruct> {
    aggregate_key_if_known(aggregate)
        .and_then(|key| mir.structs.get(&key))
        .or_else(|| {
            let name = aggregate.name.rsplit('.').next().unwrap_or(&aggregate.name);
            let mut matches = mir
                .structs
                .iter()
                .filter(|(_, shape)| shape.name == name)
                .map(|(_, shape)| shape);
            let first = matches.next()?;
            matches.next().is_none().then_some(first)
        })
}

fn llvm_struct_type<'ctx>(
    struct_types: &HashMap<(ModuleKey, DeclId), StructType<'ctx>>,
    aggregate: &ysa_sema::AggregateType,
) -> Option<StructType<'ctx>> {
    aggregate_key_if_known(aggregate)
        .and_then(|key| struct_types.get(&key).copied())
        .or_else(|| {
            let mut matches = struct_types
                .iter()
                .filter(|((_, decl_id), _)| *decl_id == aggregate.decl_id)
                .map(|(_, ty)| *ty);
            let first = matches.next()?;
            matches.next().is_none().then_some(first)
        })
}

fn aggregate_key_if_known(aggregate: &AggregateType) -> Option<(ModuleKey, DeclId)> {
    Some((aggregate.module_key.clone()?, aggregate.decl_id))
}

fn aggregate_key(aggregate: &AggregateType) -> (ModuleKey, DeclId) {
    (
        aggregate.module_key.clone().unwrap_or_else(|| {
            panic!(
                "TODO: LLVM aggregate `{}` missing module identity",
                aggregate.name
            )
        }),
        aggregate.decl_id,
    )
}

fn gc_address_space(gc_managed: bool) -> AddressSpace {
    if gc_managed {
        AddressSpace::from(1u16)
    } else {
        AddressSpace::default()
    }
}

fn is_gc_pointer_type(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Pointer {
            gc_managed: true,
            ..
        }
    ) || matches!(
        ty,
        Type::Slice {
            gc_managed: true,
            ..
        }
    )
}

fn points_into_gc_heap(ptr: PointerValue<'_>) -> bool {
    ptr.get_type().get_address_space() == AddressSpace::from(1u16)
}

fn mem_copy_slice_types_compatible(dst: &Type, src: &Type) -> bool {
    let Type::Slice {
        element: dst_element,
        zero_terminated: dst_zero_terminated,
        mutable: true,
        gc_managed: dst_gc_managed,
        allocator: dst_allocator,
    } = dst
    else {
        return false;
    };
    let Type::Slice {
        element: src_element,
        zero_terminated: src_zero_terminated,
        gc_managed: src_gc_managed,
        allocator: src_allocator,
        ..
    } = src
    else {
        return false;
    };
    dst_zero_terminated == src_zero_terminated
        && dst_gc_managed == src_gc_managed
        && dst_allocator == src_allocator
        && dst_element.as_ref() == src_element.as_ref()
}

fn allocator_tag(kind: AllocatorKind) -> u64 {
    match kind {
        AllocatorKind::C => 0,
        AllocatorKind::Arena => 1,
        AllocatorKind::Gc => 2,
        AllocatorKind::Stack => 3,
    }
}

fn module_uses_gc(mir: &MirModule) -> bool {
    mir.functions.iter().any(function_uses_gc)
}

fn function_uses_gc(function: &MirFunction) -> bool {
    function.gc_enabled
        || function.return_type.uses_gc_managed_refs()
        || function
            .locals
            .iter()
            .any(|local| local.ty.uses_gc_managed_refs())
        || function.blocks.iter().any(|block| {
            block.statements.iter().any(statement_uses_gc) || terminator_uses_gc(&block.terminator)
        })
}

fn statement_uses_gc(statement: &Statement) -> bool {
    match statement {
        Statement::Assign {
            target: _, value, ..
        }
        | Statement::Eval { value, .. } => rvalue_uses_gc(value),
    }
}

fn terminator_uses_gc(terminator: &Terminator) -> bool {
    match terminator {
        Terminator::Return { value, .. } => value
            .as_ref()
            .is_some_and(|operand| operand_uses_gc(operand)),
        Terminator::Goto { .. } => false,
        Terminator::Switch { discr, .. } => operand_uses_gc(discr),
    }
}

fn rvalue_uses_gc(value: &Rvalue) -> bool {
    match value {
        Rvalue::Use { ty, operand, .. } => ty.uses_gc_managed_refs() || operand_uses_gc(operand),
        Rvalue::Binary { ty, lhs, rhs, .. } | Rvalue::Compare { ty, lhs, rhs, .. } => {
            ty.uses_gc_managed_refs() || operand_uses_gc(lhs) || operand_uses_gc(rhs)
        }
        Rvalue::AggregateStruct { ty, fields, .. } => {
            ty.uses_gc_managed_refs() || fields.iter().any(operand_uses_gc)
        }
        Rvalue::Variant { ty, payload, .. } => {
            ty.uses_gc_managed_refs()
                || payload
                    .as_ref()
                    .is_some_and(|operand| operand_uses_gc(operand))
        }
        Rvalue::AddressOf { ty, .. } => ty.uses_gc_managed_refs(),
        Rvalue::Cast { ty, value, .. } => ty.uses_gc_managed_refs() || operand_uses_gc(value),
        Rvalue::Not { operand, .. } => operand_uses_gc(operand),
        Rvalue::GcEnable { .. } | Rvalue::InitGc { .. } => true,
        Rvalue::GcAllocator { gc, .. } => operand_uses_gc(gc),
        Rvalue::Alloc {
            allocator_value,
            ty,
            element_ty,
            count,
            ..
        } => {
            ty.uses_gc_managed_refs()
                || operand_uses_gc(allocator_value)
                || element_ty.uses_gc_managed_refs()
                || operand_uses_gc(count)
        }
        Rvalue::Collect { gc, .. } => operand_uses_gc(gc),
        Rvalue::Realloc {
            allocator_value,
            ty,
            value,
            count,
            ..
        } => {
            ty.uses_gc_managed_refs()
                || operand_uses_gc(allocator_value)
                || operand_uses_gc(value)
                || operand_uses_gc(count)
        }
        Rvalue::Free {
            allocator_value,
            value,
            ..
        } => operand_uses_gc(allocator_value) || operand_uses_gc(value),
        Rvalue::MemCopy {
            dst, src, count, ..
        } => {
            operand_uses_gc(dst)
                || operand_uses_gc(src)
                || count.as_ref().is_some_and(operand_uses_gc)
        }
        Rvalue::MemSet { dst, value, .. } => operand_uses_gc(dst) || operand_uses_gc(value),
        Rvalue::Call { ty, args, .. } => {
            ty.uses_gc_managed_refs() || args.iter().any(operand_uses_gc)
        }
        Rvalue::CallPtr {
            ty, callee, args, ..
        } => {
            ty.uses_gc_managed_refs() || operand_uses_gc(callee) || args.iter().any(operand_uses_gc)
        }
        Rvalue::SliceIndex {
            element_ty,
            slice,
            index,
            ..
        } => element_ty.uses_gc_managed_refs() || operand_uses_gc(slice) || operand_uses_gc(index),
        Rvalue::SliceRange {
            ty,
            slice,
            start,
            end,
            ..
        } => {
            ty.uses_gc_managed_refs()
                || operand_uses_gc(slice)
                || operand_uses_gc(start)
                || end.as_ref().is_some_and(operand_uses_gc)
        }
    }
}

fn operand_uses_gc(operand: &Operand) -> bool {
    match operand {
        Operand::Const(_) => false,
        Operand::Copy(_) => false,
    }
}

impl<'ctx, 'mir, 'm> ModuleLowerer<'ctx, 'mir, 'm> {
    fn new(
        context: &'ctx Context,
        builder: Builder<'ctx>,
        module: &'m Module<'ctx>,
        mir: &'mir MirModule,
        target: Target,
    ) -> Result<Self, BackendError> {
        let mut struct_types = HashMap::new();
        let gc_hidden_functions = mir
            .functions
            .iter()
            .filter(|function| function_uses_gc(function))
            .map(|function| function.canonical_name.clone())
            .collect();
        for (decl_id, shape) in &mir.structs {
            struct_types.insert(decl_id.clone(), context.opaque_struct_type(&shape.name));
        }
        let debug = create_debug_info(context, module, mir);
        Ok(Self {
            context,
            builder,
            module,
            mir,
            target,
            target_data: TargetData::create(&module.get_data_layout().as_str().to_string_lossy()),
            debug,
            debug_aggregate_types: RefCell::new(HashMap::new()),
            gc_trace_functions: RefCell::new(HashMap::new()),
            gc_hidden_functions,
            struct_types,
            function_values: HashMap::new(),
        })
    }

    fn function_uses_gc_hidden_param(&self, canonical_name: &str) -> bool {
        self.gc_hidden_functions.contains(canonical_name)
    }

    fn struct_type_for_aggregate(&self, aggregate: &AggregateType) -> Option<StructType<'ctx>> {
        aggregate_key_if_known(aggregate)
            .and_then(|key| self.struct_types.get(&key).copied())
            .or_else(|| {
                let name = aggregate.name.rsplit('.').next().unwrap_or(&aggregate.name);
                let mut matches = self
                    .mir
                    .structs
                    .iter()
                    .filter(|(_, shape)| shape.name == name)
                    .filter_map(|(key, _)| self.struct_types.get(key).copied());
                let first = matches.next()?;
                matches.next().is_none().then_some(first)
            })
    }

    fn declare_functions(&mut self) -> Result<(), BackendError> {
        for function in &self.mir.functions {
            let mut param_types = function
                .locals
                .iter()
                .take(function.param_count)
                .map(|local| self.lower_basic_type(&local.ty))
                .collect::<Result<Vec<_>, _>>()?;
            if self.function_uses_gc_hidden_param(&function.canonical_name) {
                param_types.push(self.context.ptr_type(AddressSpace::default()).into());
            }
            let param_types = param_types
                .iter()
                .copied()
                .map(BasicMetadataTypeEnum::from)
                .collect::<Vec<_>>();
            let fn_type = match self.lower_return_type(&function.return_type)? {
                Some(return_ty) => return_ty.fn_type(&param_types, false),
                None => self.context.void_type().fn_type(&param_types, false),
            };
            let llvm_function = self
                .module
                .add_function(&function.canonical_name, fn_type, None);
            if function_uses_gc(function) {
                llvm_function.set_gc("statepoint-example");
            } else {
                self.set_gc_leaf_attribute(llvm_function, true);
            }
            self.function_values
                .insert(function.canonical_name.clone(), llvm_function);
        }
        for function in &self.mir.functions {
            for block in &function.blocks {
                for statement in &block.statements {
                    let value = match statement {
                        Statement::Assign { value, .. } | Statement::Eval { value, .. } => value,
                    };
                    if let Rvalue::Alloc {
                        allocator_value,
                        ty,
                        ..
                    } = value
                    {
                        if ty.uses_gc_managed_refs()
                            || matches!(
                                allocator_value,
                                Operand::Const(Constant::Allocator(AllocatorKind::Gc))
                            )
                        {
                            self.declare_gc_alloc_wrapper()?;
                            self.declare_runtime_gc_mark_edge()?;
                        }
                        match allocator_value {
                            Operand::Const(Constant::Allocator(AllocatorKind::C)) => {
                                self.declare_libc_calloc()?;
                            }
                            Operand::Const(Constant::Allocator(AllocatorKind::Arena)) => {
                                self.declare_runtime_arena_alloc_raw()?;
                            }
                            Operand::Const(Constant::Allocator(AllocatorKind::Stack)) => {}
                            Operand::Const(Constant::Allocator(AllocatorKind::Gc)) => {}
                            _ => {
                                self.declare_runtime_arena_alloc_raw()?;
                                self.declare_libc_calloc()?;
                            }
                        }
                    }
                    if let Rvalue::Realloc { .. } = value {
                        self.declare_gc_realloc_wrapper()?;
                        self.declare_runtime_gc_mark_edge()?;
                        self.declare_runtime_c_realloc_raw()?;
                    }
                    if let Rvalue::Free { .. } = value {
                        self.declare_libc_free()?;
                    }
                    self.declare_missing_call_target(function, value)?;
                }
            }
        }
        if self.module_uses_gc() {
            self.declare_runtime_gc_collect()?;
            self.declare_runtime_gc_write_barrier()?;
            self.declare_runtime_gc_runtime_create()?;
            self.declare_runtime_gc_runtime_destroy()?;
            self.declare_runtime_gc_register_current_thread()?;
            self.declare_runtime_gc_unregister_current_thread()?;
        }
        Ok(())
    }

    fn module_uses_gc(&self) -> bool {
        module_uses_gc(self.mir)
    }

    fn allocator_struct_type(&self) -> StructType<'ctx> {
        self.context.struct_type(
            &[
                self.context.i8_type().into(),
                self.context.ptr_type(AddressSpace::default()).into(),
            ],
            false,
        )
    }

    fn define_gc_safepoint_poll(&mut self) -> Result<(), BackendError> {
        if self.module.get_function("gc.safepoint_poll").is_some() {
            return Ok(());
        }
        self.declare_runtime_gc_safepoint_poll()?;
        let function = self.module.add_function(
            "gc.safepoint_poll",
            self.context.void_type().fn_type(&[], false),
            None,
        );
        let block = self.context.append_basic_block(function, "entry");
        self.builder.position_at_end(block);
        self.builder.unset_current_debug_location();
        let runtime_poll = self
            .function_values
            .get("ysa_gc_safepoint_poll")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir(
                    "missing declared callee `ysa_gc_safepoint_poll`".to_string(),
                )
            })?;
        let _ = self
            .builder
            .build_call(runtime_poll, &[], "runtime_gc_poll")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_return(None)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn declare_gc_alloc_wrapper(&mut self) -> Result<(), BackendError> {
        if self.function_values.contains_key("ysa_gc_alloc") {
            return Ok(());
        }
        self.declare_runtime_gc_alloc_raw()?;
        let usize_ty = self.pointer_sized_int_type();
        let raw_ptr_ty = self.context.ptr_type(AddressSpace::default());
        let ptr_ty = self.context.ptr_type(gc_address_space(true));
        let fn_type = ptr_ty.fn_type(
            &[
                raw_ptr_ty.into(),
                usize_ty.into(),
                usize_ty.into(),
                raw_ptr_ty.into(),
                usize_ty.into(),
            ],
            false,
        );
        let function = self.module.add_function("ysa_gc_alloc", fn_type, None);
        self.function_values
            .insert("ysa_gc_alloc".to_string(), function);
        Ok(())
    }

    fn declare_gc_realloc_wrapper(&mut self) -> Result<(), BackendError> {
        if self.function_values.contains_key("ysa_gc_realloc") {
            return Ok(());
        }
        self.declare_runtime_gc_realloc_raw()?;
        let usize_ty = self.pointer_sized_int_type();
        let raw_ptr_ty = self.context.ptr_type(AddressSpace::default());
        let ptr_ty = self.context.ptr_type(gc_address_space(true));
        let fn_type = ptr_ty.fn_type(
            &[
                raw_ptr_ty.into(),
                ptr_ty.into(),
                usize_ty.into(),
                usize_ty.into(),
                usize_ty.into(),
                raw_ptr_ty.into(),
                usize_ty.into(),
            ],
            false,
        );
        let function = self.module.add_function("ysa_gc_realloc", fn_type, None);
        self.function_values
            .insert("ysa_gc_realloc".to_string(), function);
        Ok(())
    }

    fn define_gc_alloc_wrapper(&mut self) -> Result<(), BackendError> {
        let function = self
            .function_values
            .get("ysa_gc_alloc")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_alloc`".to_string())
            })?;
        if function.count_basic_blocks() != 0 {
            return Ok(());
        }

        let runtime_alloc = self
            .function_values
            .get("ysa_gc_alloc_raw")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_alloc_raw`".to_string())
            })?;
        let block = self.context.append_basic_block(function, "entry");
        self.builder.position_at_end(block);
        self.builder.unset_current_debug_location();
        let runtime = function.get_nth_param(0).ok_or_else(|| {
            BackendError::InvalidMir("missing `ysa_gc_alloc` runtime".to_string())
        })?;
        let size = function
            .get_nth_param(1)
            .ok_or_else(|| BackendError::InvalidMir("missing `ysa_gc_alloc` size".to_string()))?;
        let align = function
            .get_nth_param(2)
            .ok_or_else(|| BackendError::InvalidMir("missing `ysa_gc_alloc` align".to_string()))?;
        let trace = function
            .get_nth_param(3)
            .ok_or_else(|| BackendError::InvalidMir("missing `ysa_gc_alloc` trace".to_string()))?;
        let element_count = function.get_nth_param(4).ok_or_else(|| {
            BackendError::InvalidMir("missing `ysa_gc_alloc` element count".to_string())
        })?;
        let raw = self
            .builder
            .build_call(
                runtime_alloc,
                &[
                    runtime.into(),
                    size.into(),
                    align.into(),
                    trace.into(),
                    element_count.into(),
                ],
                "raw_gc_alloc",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| {
                BackendError::InvalidMir("ysa_gc_alloc_raw did not produce a value".to_string())
            })?
            .into_pointer_value();
        let gc_ptr = self
            .builder
            .build_address_space_cast(raw, self.context.ptr_type(gc_address_space(true)), "gc_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_return(Some(&gc_ptr))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn define_gc_realloc_wrapper(&mut self) -> Result<(), BackendError> {
        let function = self
            .function_values
            .get("ysa_gc_realloc")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_realloc`".to_string())
            })?;
        if function.count_basic_blocks() != 0 {
            return Ok(());
        }

        let runtime_realloc = self
            .function_values
            .get("ysa_gc_realloc_raw")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_realloc_raw`".to_string())
            })?;
        let block = self.context.append_basic_block(function, "entry");
        self.builder.position_at_end(block);
        self.builder.unset_current_debug_location();
        let runtime = function.get_nth_param(0).ok_or_else(|| {
            BackendError::InvalidMir("missing `ysa_gc_realloc` runtime".to_string())
        })?;
        let old_ptr = function.get_nth_param(1).ok_or_else(|| {
            BackendError::InvalidMir("missing `ysa_gc_realloc` old_ptr".to_string())
        })?;
        let old_ptr = self
            .builder
            .build_address_space_cast(
                old_ptr.into_pointer_value(),
                self.context.ptr_type(AddressSpace::default()),
                "gc_old_ptr_raw",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let old_size = function.get_nth_param(2).ok_or_else(|| {
            BackendError::InvalidMir("missing `ysa_gc_realloc` old_size".to_string())
        })?;
        let new_size = function.get_nth_param(3).ok_or_else(|| {
            BackendError::InvalidMir("missing `ysa_gc_realloc` new_size".to_string())
        })?;
        let align = function.get_nth_param(4).ok_or_else(|| {
            BackendError::InvalidMir("missing `ysa_gc_realloc` align".to_string())
        })?;
        let trace = function.get_nth_param(5).ok_or_else(|| {
            BackendError::InvalidMir("missing `ysa_gc_realloc` trace".to_string())
        })?;
        let element_count = function.get_nth_param(6).ok_or_else(|| {
            BackendError::InvalidMir("missing `ysa_gc_realloc` element_count".to_string())
        })?;
        let raw = self
            .builder
            .build_call(
                runtime_realloc,
                &[
                    runtime.into(),
                    old_ptr.into(),
                    old_size.into(),
                    new_size.into(),
                    align.into(),
                    trace.into(),
                    element_count.into(),
                ],
                "raw_gc_realloc",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| {
                BackendError::InvalidMir("ysa_gc_realloc_raw did not produce a value".to_string())
            })?
            .into_pointer_value();
        let gc_ptr = self
            .builder
            .build_address_space_cast(raw, self.context.ptr_type(gc_address_space(true)), "gc_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_return(Some(&gc_ptr))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn declare_runtime_gc_alloc_raw(&mut self) -> Result<(), BackendError> {
        if self.function_values.contains_key("ysa_gc_alloc_raw") {
            return Ok(());
        }
        let usize_ty = self.pointer_sized_int_type();
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = ptr_ty.fn_type(
            &[
                ptr_ty.into(),
                usize_ty.into(),
                usize_ty.into(),
                ptr_ty.into(),
                usize_ty.into(),
            ],
            false,
        );
        let function = self.module.add_function("ysa_gc_alloc_raw", fn_type, None);
        self.function_values
            .insert("ysa_gc_alloc_raw".to_string(), function);
        Ok(())
    }

    fn declare_runtime_gc_realloc_raw(&mut self) -> Result<(), BackendError> {
        if self.function_values.contains_key("ysa_gc_realloc_raw") {
            return Ok(());
        }
        let usize_ty = self.pointer_sized_int_type();
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = ptr_ty.fn_type(
            &[
                ptr_ty.into(),
                ptr_ty.into(),
                usize_ty.into(),
                usize_ty.into(),
                usize_ty.into(),
                ptr_ty.into(),
                usize_ty.into(),
            ],
            false,
        );
        let function = self
            .module
            .add_function("ysa_gc_realloc_raw", fn_type, None);
        self.function_values
            .insert("ysa_gc_realloc_raw".to_string(), function);
        Ok(())
    }

    fn declare_runtime_arena_alloc_raw(&mut self) -> Result<(), BackendError> {
        if self.function_values.contains_key("ysa_arena_alloc_raw") {
            return Ok(());
        }
        let usize_ty = self.pointer_sized_int_type();
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = ptr_ty.fn_type(&[usize_ty.into(), usize_ty.into()], false);
        let function = self
            .module
            .add_function("ysa_arena_alloc_raw", fn_type, None);
        self.set_gc_leaf_attribute(function, true);
        self.function_values
            .insert("ysa_arena_alloc_raw".to_string(), function);
        Ok(())
    }

    fn declare_libc_calloc(&mut self) -> Result<(), BackendError> {
        if self.function_values.contains_key("calloc") {
            return Ok(());
        }
        let usize_ty = self.pointer_sized_int_type();
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = ptr_ty.fn_type(&[usize_ty.into(), usize_ty.into()], false);
        let function = self.module.add_function("calloc", fn_type, None);
        self.set_gc_leaf_attribute(function, true);
        self.function_values.insert("calloc".to_string(), function);
        Ok(())
    }

    fn declare_libc_free(&mut self) -> Result<(), BackendError> {
        if self.function_values.contains_key("free") {
            return Ok(());
        }
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self.context.void_type().fn_type(&[ptr_ty.into()], false);
        let function = self.module.add_function("free", fn_type, None);
        self.set_gc_leaf_attribute(function, true);
        self.function_values.insert("free".to_string(), function);
        Ok(())
    }

    fn declare_runtime_c_realloc_raw(&mut self) -> Result<(), BackendError> {
        if self.function_values.contains_key("ysa_c_realloc_raw") {
            return Ok(());
        }
        let usize_ty = self.pointer_sized_int_type();
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = ptr_ty.fn_type(
            &[
                ptr_ty.into(),
                usize_ty.into(),
                usize_ty.into(),
                usize_ty.into(),
            ],
            false,
        );
        let function = self.module.add_function("ysa_c_realloc_raw", fn_type, None);
        self.set_gc_leaf_attribute(function, true);
        self.function_values
            .insert("ysa_c_realloc_raw".to_string(), function);
        Ok(())
    }

    fn declare_runtime_gc_mark_edge(&mut self) -> Result<(), BackendError> {
        if self.function_values.contains_key("ysa_gc_mark_edge") {
            return Ok(());
        }
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self
            .context
            .void_type()
            .fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
        let function = self.module.add_function("ysa_gc_mark_edge", fn_type, None);
        self.set_gc_leaf_attribute(function, true);
        self.function_values
            .insert("ysa_gc_mark_edge".to_string(), function);
        Ok(())
    }

    fn gc_trace_callback_ptr(&self, ty: &Type) -> Result<PointerValue<'ctx>, BackendError> {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        if !type_contains_gc_trace_edges(ty, self.mir) {
            return Ok(ptr_ty.const_zero());
        }
        let function = self.ensure_gc_trace_function(ty)?;
        Ok(function.as_global_value().as_pointer_value())
    }

    fn ensure_gc_trace_function(&self, ty: &Type) -> Result<FunctionValue<'ctx>, BackendError> {
        let key = gc_trace_key(ty);
        if let Some(function) = self.gc_trace_functions.borrow().get(&key).copied() {
            return Ok(function);
        }

        let usize_ty = self.pointer_sized_int_type();
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self
            .context
            .void_type()
            .fn_type(&[ptr_ty.into(), usize_ty.into(), ptr_ty.into()], false);
        let function = self
            .module
            .add_function(&format!("ysa_gc_trace_{key}"), fn_type, None);
        self.set_gc_leaf_attribute(function, true);
        self.gc_trace_functions.borrow_mut().insert(key, function);
        if function.count_basic_blocks() == 0 {
            self.define_gc_trace_function(function, ty)?;
        }
        Ok(function)
    }

    fn define_gc_trace_function(
        &self,
        function: FunctionValue<'ctx>,
        element_ty: &Type,
    ) -> Result<(), BackendError> {
        let builder = self.context.create_builder();
        let entry = self.context.append_basic_block(function, "entry");
        let loop_check = self.context.append_basic_block(function, "loop.check");
        let loop_body = self.context.append_basic_block(function, "loop.body");
        let exit = self.context.append_basic_block(function, "exit");
        builder.position_at_end(entry);

        let base = function
            .get_nth_param(0)
            .ok_or_else(|| BackendError::InvalidMir("missing GC trace base param".to_string()))?
            .into_pointer_value();
        let count = function
            .get_nth_param(1)
            .ok_or_else(|| BackendError::InvalidMir("missing GC trace count param".to_string()))?
            .into_int_value();
        let context = function
            .get_nth_param(2)
            .ok_or_else(|| BackendError::InvalidMir("missing GC trace context param".to_string()))?
            .into_pointer_value();
        let index_ptr = builder
            .build_alloca(self.pointer_sized_int_type(), "trace_index")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_store(index_ptr, self.pointer_sized_int_type().const_zero())
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_unconditional_branch(loop_check)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(loop_check);
        let index = builder
            .build_load(self.pointer_sized_int_type(), index_ptr, "trace_index")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let has_more = builder
            .build_int_compare(inkwell::IntPredicate::ULT, index, count, "trace_has_more")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_conditional_branch(has_more, loop_body, exit)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(loop_body);
        let element_ptr =
            self.build_indexed_trace_element_ptr(&builder, base, element_ty, index)?;
        self.emit_gc_trace_edges(&builder, element_ty, element_ptr, context)?;
        let next_index = builder
            .build_int_add(
                index,
                self.pointer_sized_int_type().const_int(1, false),
                "trace_next_index",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_store(index_ptr, next_index)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_unconditional_branch(loop_check)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(exit);
        builder
            .build_return(None)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn build_indexed_trace_element_ptr(
        &self,
        builder: &Builder<'ctx>,
        base: PointerValue<'ctx>,
        element_ty: &Type,
        index: IntValue<'ctx>,
    ) -> Result<PointerValue<'ctx>, BackendError> {
        let i8_ptr = self.context.ptr_type(AddressSpace::default());
        let byte_base = builder
            .build_pointer_cast(base, i8_ptr, "trace_byte_base")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let element_basic_ty = self.lower_basic_type(element_ty)?;
        let element_size = self.pointer_sized_int_type().const_int(
            self.target_data
                .get_store_size(&element_basic_ty.as_any_type_enum()),
            false,
        );
        let byte_offset = builder
            .build_int_mul(index, element_size, "trace_byte_offset")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        // SAFETY: the trace function computes element addresses within the allocation range
        // recorded for this block using the target ABI size of the allocated element type.
        unsafe {
            builder
                .build_gep(
                    self.context.i8_type(),
                    byte_base,
                    &[byte_offset],
                    "trace_element_byte_ptr",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))
        }
    }

    fn emit_gc_trace_edges(
        &self,
        builder: &Builder<'ctx>,
        ty: &Type,
        storage_ptr: PointerValue<'ctx>,
        context_ptr: PointerValue<'ctx>,
    ) -> Result<(), BackendError> {
        match ty {
            Type::Pointer {
                gc_managed: true, ..
            } => self.emit_mark_edge_from_storage(builder, ty, storage_ptr, context_ptr),
            Type::Slice {
                gc_managed: true, ..
            } => self.emit_mark_edge_from_gc_slice(builder, ty, storage_ptr, context_ptr),
            Type::Aggregate(aggregate) => {
                let shape = mir_struct_shape(self.mir, aggregate).ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "missing MIR struct shape for `{}`",
                        aggregate.name
                    ))
                })?;
                let struct_ty = self
                    .struct_types
                    .get(&aggregate_key(aggregate))
                    .copied()
                    .ok_or_else(|| {
                        BackendError::InvalidMir(format!(
                            "missing LLVM struct type for `{}`",
                            aggregate.name
                        ))
                    })?;
                let typed_ptr = builder
                    .build_pointer_cast(
                        storage_ptr,
                        self.context.ptr_type(AddressSpace::default()),
                        "trace_struct_ptr",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                for (index, field_ty) in shape.field_types.iter().enumerate() {
                    if !type_contains_gc_trace_edges(field_ty, self.mir) {
                        continue;
                    }
                    let field_ptr = builder
                        .build_struct_gep(struct_ty, typed_ptr, index as u32, "trace_field_ptr")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    self.emit_gc_trace_edges(builder, field_ty, field_ptr, context_ptr)?;
                }
                Ok(())
            }
            Type::Option(inner) => {
                if !type_contains_gc_trace_edges(inner, self.mir) {
                    return Ok(());
                }
                let option_ty = self.lower_basic_type(ty)?.into_struct_type();
                let typed_ptr = builder
                    .build_pointer_cast(
                        storage_ptr,
                        self.context.ptr_type(AddressSpace::default()),
                        "trace_option_ptr",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                let tag_ptr = builder
                    .build_struct_gep(option_ty, typed_ptr, 0, "trace_option_tag_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                let tag = builder
                    .build_load(self.context.bool_type(), tag_ptr, "trace_option_tag")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_int_value();
                let current_block = builder.get_insert_block().ok_or_else(|| {
                    BackendError::InvalidMir("missing trace insert block".to_string())
                })?;
                let current_fn = current_block.get_parent().ok_or_else(|| {
                    BackendError::InvalidMir("missing trace parent function".to_string())
                })?;
                let some_block = self
                    .context
                    .append_basic_block(current_fn, "trace.option.some");
                let cont_block = self
                    .context
                    .append_basic_block(current_fn, "trace.option.cont");
                builder
                    .build_conditional_branch(tag, some_block, cont_block)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                builder.position_at_end(some_block);
                let payload_ptr = builder
                    .build_struct_gep(option_ty, typed_ptr, 1, "trace_option_payload_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                self.emit_gc_trace_edges(builder, inner, payload_ptr, context_ptr)?;
                builder
                    .build_unconditional_branch(cont_block)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                builder.position_at_end(cont_block);
                Ok(())
            }
            Type::ErrorUnion { error, payload } => {
                let traces_error = type_contains_gc_trace_edges(error, self.mir);
                let traces_payload = type_contains_gc_trace_edges(payload, self.mir);
                if !traces_error && !traces_payload {
                    return Ok(());
                }
                let union_ty = self.lower_basic_type(ty)?.into_struct_type();
                let typed_ptr = builder
                    .build_pointer_cast(
                        storage_ptr,
                        self.context.ptr_type(AddressSpace::default()),
                        "trace_error_union_ptr",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                let tag_ptr = builder
                    .build_struct_gep(union_ty, typed_ptr, 0, "trace_error_union_tag_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                let tag = builder
                    .build_load(self.context.bool_type(), tag_ptr, "trace_error_union_tag")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_int_value();
                let current_block = builder.get_insert_block().ok_or_else(|| {
                    BackendError::InvalidMir("missing trace insert block".to_string())
                })?;
                let current_fn = current_block.get_parent().ok_or_else(|| {
                    BackendError::InvalidMir("missing trace parent function".to_string())
                })?;
                let err_block = self
                    .context
                    .append_basic_block(current_fn, "trace.error.err");
                let ok_block = self
                    .context
                    .append_basic_block(current_fn, "trace.error.ok");
                let cont_block = self
                    .context
                    .append_basic_block(current_fn, "trace.error.cont");
                builder
                    .build_conditional_branch(tag, ok_block, err_block)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;

                builder.position_at_end(err_block);
                if traces_error {
                    let err_ptr = builder
                        .build_struct_gep(union_ty, typed_ptr, 1, "trace_error_payload_ptr")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    self.emit_gc_trace_edges(builder, error, err_ptr, context_ptr)?;
                }
                builder
                    .build_unconditional_branch(cont_block)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;

                builder.position_at_end(ok_block);
                if traces_payload {
                    let ok_ptr = builder
                        .build_struct_gep(union_ty, typed_ptr, 2, "trace_ok_payload_ptr")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    self.emit_gc_trace_edges(builder, payload, ok_ptr, context_ptr)?;
                }
                builder
                    .build_unconditional_branch(cont_block)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;

                builder.position_at_end(cont_block);
                Ok(())
            }
            Type::FixedArray { element, len } => {
                if !type_contains_gc_trace_edges(element, self.mir) {
                    return Ok(());
                }
                let array_ty = self.lower_basic_type(ty)?.into_array_type();
                let typed_ptr = builder
                    .build_pointer_cast(
                        storage_ptr,
                        self.context.ptr_type(AddressSpace::default()),
                        "trace_array_ptr",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                for index in 0..*len {
                    let index = u32::try_from(index).map_err(|_| {
                        BackendError::InvalidMir("fixed array trace index is too large".to_string())
                    })?;
                    let element_ptr = builder
                        .build_struct_gep(array_ty, typed_ptr, index, "trace_array_element_ptr")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    self.emit_gc_trace_edges(builder, element, element_ptr, context_ptr)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn emit_mark_edge_from_storage(
        &self,
        builder: &Builder<'ctx>,
        ty: &Type,
        storage_ptr: PointerValue<'ctx>,
        context_ptr: PointerValue<'ctx>,
    ) -> Result<(), BackendError> {
        let mark_edge = self
            .function_values
            .get("ysa_gc_mark_edge")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_mark_edge`".to_string())
            })?;
        let loaded = builder
            .build_load(self.lower_basic_type(ty)?, storage_ptr, "trace_edge")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let raw_ptr = builder
            .build_address_space_cast(
                loaded,
                self.context.ptr_type(AddressSpace::default()),
                "trace_edge_raw",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let _ = builder
            .build_call(
                mark_edge,
                &[context_ptr.into(), raw_ptr.into()],
                "trace_mark_edge",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn emit_mark_edge_from_gc_slice(
        &self,
        builder: &Builder<'ctx>,
        ty: &Type,
        storage_ptr: PointerValue<'ctx>,
        context_ptr: PointerValue<'ctx>,
    ) -> Result<(), BackendError> {
        let mark_edge = self
            .function_values
            .get("ysa_gc_mark_edge")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_mark_edge`".to_string())
            })?;
        let slice_ty = self.lower_basic_type(ty)?.into_struct_type();
        let typed_ptr = builder
            .build_pointer_cast(
                storage_ptr,
                self.context.ptr_type(AddressSpace::default()),
                "trace_slice_ptr",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let ptr_field = builder
            .build_struct_gep(slice_ty, typed_ptr, 1, "trace_slice_field_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let gc_ptr = builder
            .build_load(
                slice_ty.get_field_type_at_index(1).ok_or_else(|| {
                    BackendError::InvalidMir(
                        "GC slice pointer field is missing from lowered type".to_string(),
                    )
                })?,
                ptr_field,
                "trace_slice_edge",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let raw_ptr = builder
            .build_address_space_cast(
                gc_ptr,
                self.context.ptr_type(AddressSpace::default()),
                "trace_slice_edge_raw",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let _ = builder
            .build_call(
                mark_edge,
                &[context_ptr.into(), raw_ptr.into()],
                "trace_mark_slice",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn declare_runtime_gc_safepoint_poll(&mut self) -> Result<(), BackendError> {
        if self.function_values.contains_key("ysa_gc_safepoint_poll") {
            return Ok(());
        }
        let fn_type = self.context.void_type().fn_type(&[], false);
        let function = self
            .module
            .add_function("ysa_gc_safepoint_poll", fn_type, None);
        self.function_values
            .insert("ysa_gc_safepoint_poll".to_string(), function);
        Ok(())
    }

    fn declare_runtime_gc_write_barrier(&mut self) -> Result<(), BackendError> {
        if self.function_values.contains_key("ysa_gc_write_barrier") {
            return Ok(());
        }
        let raw_ptr = self.context.ptr_type(AddressSpace::default());
        let gc_ptr = self.context.ptr_type(AddressSpace::from(1u16));
        let fn_type = self
            .context
            .void_type()
            .fn_type(&[raw_ptr.into(), gc_ptr.into()], false);
        let function = self
            .module
            .add_function("ysa_gc_write_barrier", fn_type, None);
        let attr = self.context.create_string_attribute("gc-leaf-function", "");
        function.add_attribute(AttributeLoc::Function, attr);
        self.function_values
            .insert("ysa_gc_write_barrier".to_string(), function);
        Ok(())
    }

    fn declare_runtime_gc_collect(&mut self) -> Result<(), BackendError> {
        if self.function_values.contains_key("ysa_gc_collect") {
            return Ok(());
        }
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self
            .pointer_sized_int_type()
            .fn_type(&[ptr_ty.into()], false);
        let function = self.module.add_function("ysa_gc_collect", fn_type, None);
        self.function_values
            .insert("ysa_gc_collect".to_string(), function);
        Ok(())
    }

    fn declare_runtime_gc_register_current_thread(&mut self) -> Result<(), BackendError> {
        if self
            .function_values
            .contains_key("ysa_gc_register_current_thread")
        {
            return Ok(());
        }
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self.context.void_type().fn_type(&[ptr_ty.into()], false);
        let function = self
            .module
            .add_function("ysa_gc_register_current_thread", fn_type, None);
        self.function_values
            .insert("ysa_gc_register_current_thread".to_string(), function);
        Ok(())
    }

    fn declare_runtime_gc_unregister_current_thread(&mut self) -> Result<(), BackendError> {
        if self
            .function_values
            .contains_key("ysa_gc_unregister_current_thread")
        {
            return Ok(());
        }
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self.context.void_type().fn_type(&[ptr_ty.into()], false);
        let function = self
            .module
            .add_function("ysa_gc_unregister_current_thread", fn_type, None);
        self.function_values
            .insert("ysa_gc_unregister_current_thread".to_string(), function);
        Ok(())
    }

    fn declare_runtime_gc_runtime_create(&mut self) -> Result<(), BackendError> {
        if self.function_values.contains_key("ysa_gc_runtime_create") {
            return Ok(());
        }
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = ptr_ty.fn_type(&[], false);
        let function = self
            .module
            .add_function("ysa_gc_runtime_create", fn_type, None);
        self.function_values
            .insert("ysa_gc_runtime_create".to_string(), function);
        Ok(())
    }

    fn declare_runtime_gc_runtime_destroy(&mut self) -> Result<(), BackendError> {
        if self.function_values.contains_key("ysa_gc_runtime_destroy") {
            return Ok(());
        }
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self.context.void_type().fn_type(&[ptr_ty.into()], false);
        let function = self
            .module
            .add_function("ysa_gc_runtime_destroy", fn_type, None);
        self.function_values
            .insert("ysa_gc_runtime_destroy".to_string(), function);
        Ok(())
    }

    fn declare_missing_call_target(
        &mut self,
        function: &MirFunction,
        value: &Rvalue,
    ) -> Result<(), BackendError> {
        let Rvalue::Call {
            ty,
            callee,
            abi,
            safepoint,
            args,
            ..
        } = value
        else {
            return Ok(());
        };
        if let Some(function) = self.function_values.get(callee).copied() {
            self.set_gc_leaf_attribute(function, !*safepoint);
            return Ok(());
        }

        if matches!(abi, CallAbi::Ysa) {
            let mut param_types = args
                .iter()
                .map(|operand| operand_type(function, operand, self.mir))
                .collect::<Result<Vec<_>, _>>()?
                .iter()
                .map(|ty| self.lower_basic_type(ty))
                .collect::<Result<Vec<_>, _>>()?;
            if self.function_uses_gc_hidden_param(callee) {
                param_types.push(self.context.ptr_type(AddressSpace::default()).into());
            }
            let param_types = param_types
                .iter()
                .copied()
                .map(BasicMetadataTypeEnum::from)
                .collect::<Vec<_>>();
            let fn_type = match self.lower_return_type(ty)? {
                Some(return_ty) => return_ty.fn_type(&param_types, false),
                None => self.context.void_type().fn_type(&param_types, false),
            };
            let llvm_function = self.module.add_function(callee, fn_type, None);
            self.set_gc_leaf_attribute(llvm_function, !*safepoint);
            self.function_values.insert(callee.clone(), llvm_function);
            return Ok(());
        }

        let param_abi = args
            .iter()
            .map(|operand| operand_type(function, operand, self.mir))
            .collect::<Result<Vec<_>, _>>()?
            .iter()
            .map(|ty| self.lower_extern_param_abi(ExternAbiKind::NativeC, ty))
            .collect::<Result<Vec<_>, _>>()?;
        let param_types = param_abi
            .iter()
            .flat_map(|abi| match abi {
                ExternParamAbi::Direct(ty) => vec![BasicMetadataTypeEnum::from(*ty)],
                ExternParamAbi::Split { field_types, .. } => field_types
                    .iter()
                    .copied()
                    .map(BasicMetadataTypeEnum::from)
                    .collect(),
            })
            .collect::<Vec<_>>();
        let fn_type = match self.lower_extern_return_type(ExternAbiKind::NativeC, ty)? {
            Some(return_ty) => return_ty.fn_type(&param_types, false),
            None => self.context.void_type().fn_type(&param_types, false),
        };
        let llvm_function = self.module.add_function(callee, fn_type, None);
        self.set_gc_leaf_attribute(llvm_function, !*safepoint);
        self.function_values.insert(callee.clone(), llvm_function);
        Ok(())
    }

    fn lower_extern_param_abi(
        &self,
        abi: ExternAbiKind,
        ty: &Type,
    ) -> Result<ExternParamAbi<'ctx>, BackendError> {
        match abi {
            ExternAbiKind::NativeC => self.lower_native_c_param_abi(ty),
        }
    }

    fn lower_extern_return_type(
        &self,
        abi: ExternAbiKind,
        ty: &Type,
    ) -> Result<Option<BasicTypeEnum<'ctx>>, BackendError> {
        match ty {
            Type::Unit => Ok(None),
            _ => match abi {
                ExternAbiKind::NativeC => self.lower_native_c_return_abi_type(ty).map(Some),
            },
        }
    }

    fn lower_native_c_param_abi(&self, ty: &Type) -> Result<ExternParamAbi<'ctx>, BackendError> {
        match ty {
            Type::Aggregate(aggregate) => self.lower_native_c_aggregate_param_abi(aggregate),
            _ => self.lower_basic_type(ty).map(ExternParamAbi::Direct),
        }
    }

    fn lower_native_c_return_abi_type(
        &self,
        ty: &Type,
    ) -> Result<BasicTypeEnum<'ctx>, BackendError> {
        match ty {
            Type::Aggregate(aggregate) => self.lower_native_c_aggregate_return_abi_type(aggregate),
            _ => self.lower_basic_type(ty),
        }
    }

    fn lower_native_c_aggregate_param_abi(
        &self,
        aggregate: &AggregateType,
    ) -> Result<ExternParamAbi<'ctx>, BackendError> {
        match self.classify_native_c_aggregate_pass_mode(aggregate)? {
            NativeCAggregatePassMode::Direct(reg) => {
                Ok(ExternParamAbi::Direct(self.register_abi_type(reg)))
            }
            NativeCAggregatePassMode::Split(regs) => {
                let field_types = regs
                    .into_iter()
                    .map(|reg| self.register_abi_type(reg))
                    .collect::<Vec<_>>();
                Ok(ExternParamAbi::Split {
                    coercion_ty: self.context.struct_type(&field_types, false),
                    field_types,
                })
            }
        }
    }

    fn lower_native_c_aggregate_return_abi_type(
        &self,
        aggregate: &AggregateType,
    ) -> Result<BasicTypeEnum<'ctx>, BackendError> {
        match self.classify_native_c_aggregate_pass_mode(aggregate)? {
            NativeCAggregatePassMode::Direct(reg) => Ok(self.register_abi_type(reg)),
            NativeCAggregatePassMode::Split(regs) => {
                let field_types = regs
                    .into_iter()
                    .map(|reg| self.register_abi_type(reg))
                    .collect::<Vec<_>>();
                Ok(self.context.struct_type(&field_types, false).into())
            }
        }
    }

    fn classify_native_c_aggregate_pass_mode(
        &self,
        aggregate: &AggregateType,
    ) -> Result<NativeCAggregatePassMode, BackendError> {
        classify_native_c_aggregate_pass_mode(aggregate, self.target, |aggregate| {
            mir_struct_shape(self.mir, aggregate).map(|shape| shape.field_types.as_slice())
        })
        .map_err(BackendError::Unsupported)
    }

    fn integer_abi_type(&self, size: u64) -> BasicTypeEnum<'ctx> {
        match size {
            1 => self.context.i8_type().into(),
            2 => self.context.i16_type().into(),
            4 => self.context.i32_type().into(),
            8 => self.context.i64_type().into(),
            _ => panic!("invalid integer ABI size {size}"),
        }
    }

    fn register_abi_type(&self, reg: NativeCAbiRegisterKind) -> BasicTypeEnum<'ctx> {
        match reg {
            NativeCAbiRegisterKind::Integer { size } => self.integer_abi_type(size),
            NativeCAbiRegisterKind::Float32 => self.context.f32_type().into(),
            NativeCAbiRegisterKind::Float64 => self.context.f64_type().into(),
            NativeCAbiRegisterKind::Vector2F32 => self.context.f32_type().vec_type(2).into(),
        }
    }

    fn set_gc_leaf_attribute(&self, function: FunctionValue<'ctx>, gc_leaf: bool) {
        let key = "gc-leaf-function";
        if gc_leaf {
            let attr = self.context.create_string_attribute(key, "");
            function.add_attribute(AttributeLoc::Function, attr);
        } else {
            function.remove_string_attribute(AttributeLoc::Function, key);
        }
    }

    fn pointer_sized_int_type(&self) -> inkwell::types::IntType<'ctx> {
        match self.target.pointer_size() {
            8 => self.context.i64_type(),
            other => panic!("unsupported pointer size `{other}`"),
        }
    }

    fn annotate_safepoint_callsite(
        &self,
        call: inkwell::values::CallSiteValue<'ctx>,
        function: &MirFunction,
        source: &SourceInfo,
        callee: &str,
    ) {
        let id_attr = self.context.create_string_attribute(
            "statepoint-id",
            &self
                .stable_statepoint_id(function, source, callee)
                .to_string(),
        );
        let patch_bytes_attr = self
            .context
            .create_string_attribute("statepoint-num-patch-bytes", "0");
        call.add_attribute(AttributeLoc::Function, id_attr);
        call.add_attribute(AttributeLoc::Function, patch_bytes_attr);
    }

    fn stable_statepoint_id(
        &self,
        function: &MirFunction,
        source: &SourceInfo,
        callee: &str,
    ) -> u64 {
        let mut hash = 0xcbf29ce484222325u64;
        for byte in function.canonical_name.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        for byte in callee.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        for value in [source.span.start as u64, source.span.end as u64] {
            for byte in value.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x100000001b3);
            }
        }
        let hash = hash & i64::MAX as u64;
        let hash = hash & i64::MAX as u64;
        if hash == 0 { 1 } else { hash }
    }

    fn define_structs(&mut self) -> Result<(), BackendError> {
        for (decl_id, shape) in &self.mir.structs {
            let field_types = shape
                .field_types
                .iter()
                .map(|ty| self.lower_basic_type(ty))
                .collect::<Result<Vec<_>, _>>()?;
            let struct_type = self.struct_types.get(decl_id).copied().ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "missing LLVM struct placeholder for `{}`",
                    shape.name
                ))
            })?;
            struct_type.set_body(&field_types, false);
        }
        Ok(())
    }

    fn lower_functions(&self) -> Result<(), BackendError> {
        for function in &self.mir.functions {
            let llvm_function = self
                .function_values
                .get(&function.canonical_name)
                .copied()
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "missing declared LLVM function for `{}`",
                        function.canonical_name
                    ))
                })?;
            let mut lowerer = FunctionLowerer::new(self, function, llvm_function)?;
            lowerer.lower()?;
        }
        Ok(())
    }

    fn define_entry_wrapper(&self) -> Result<(), BackendError> {
        let Some(main) = self
            .mir
            .functions
            .iter()
            .find(|function| function.name == "main")
        else {
            return Ok(());
        };
        if main.param_count > 1 {
            return Err(BackendError::Unsupported(
                "native entry wrapper currently supports only `main()` or `main(args: []string)`"
                    .to_string(),
            ));
        }
        if main.param_count == 1
            && !matches!(
                main.locals.first().map(|local| &local.ty),
                Some(Type::Slice { element, .. }) if matches!(element.as_ref(), Type::String)
            )
        {
            return Err(BackendError::Unsupported(
                "native entry wrapper only supports a single `[]string` argument".to_string(),
            ));
        }
        let wrapped = self
            .function_values
            .get(&main.canonical_name)
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "missing declared LLVM function for entry `{}`",
                    main.canonical_name
                ))
            })?;
        let wrapper_params = main
            .locals
            .iter()
            .take(main.param_count)
            .map(|local| self.lower_basic_type(&local.ty))
            .collect::<Result<Vec<_>, _>>()?;
        let wrapper_param_types = wrapper_params
            .iter()
            .copied()
            .map(BasicMetadataTypeEnum::from)
            .collect::<Vec<_>>();
        let fn_type = match self.lower_return_type(&main.return_type)? {
            Some(return_ty) => return_ty.fn_type(&wrapper_param_types, false),
            None => self
                .context
                .void_type()
                .fn_type(&wrapper_param_types, false),
        };
        let wrapper = self.module.add_function(ENTRY_WRAPPER_NAME, fn_type, None);
        let entry = self.context.append_basic_block(wrapper, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let gc_runtime = if self.module_uses_gc() {
            let create = self
                .function_values
                .get("ysa_gc_runtime_create")
                .copied()
                .ok_or_else(|| {
                    BackendError::InvalidMir(
                        "missing declared callee `ysa_gc_runtime_create`".to_string(),
                    )
                })?;
            Some(
                builder
                    .build_call(create, &[], "gc_runtime_create")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .try_as_basic_value()
                    .basic()
                    .ok_or_else(|| {
                        BackendError::InvalidMir(
                            "ysa_gc_runtime_create did not produce a value".to_string(),
                        )
                    })?
                    .into_pointer_value(),
            )
        } else {
            None
        };
        if self.module_uses_gc() {
            let register = self
                .function_values
                .get("ysa_gc_register_current_thread")
                .copied()
                .ok_or_else(|| {
                    BackendError::InvalidMir(
                        "missing declared callee `ysa_gc_register_current_thread`".to_string(),
                    )
                })?;
            let _ = builder
                .build_call(
                    register,
                    &[gc_runtime.expect("gc runtime must exist").into()],
                    "gc_register_thread",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
        }
        let mut args = wrapper
            .get_param_iter()
            .map(Into::into)
            .collect::<Vec<BasicMetadataValueEnum<'ctx>>>();
        if self.function_uses_gc_hidden_param(&main.canonical_name) {
            args.push(gc_runtime.expect("gc runtime must exist").into());
        }
        let call = builder
            .build_call(wrapped, &args, "entry_call")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        if self.module_uses_gc() {
            let unregister = self
                .function_values
                .get("ysa_gc_unregister_current_thread")
                .copied()
                .ok_or_else(|| {
                    BackendError::InvalidMir(
                        "missing declared callee `ysa_gc_unregister_current_thread`".to_string(),
                    )
                })?;
            let _ = builder
                .build_call(
                    unregister,
                    &[gc_runtime.expect("gc runtime must exist").into()],
                    "gc_unregister_thread",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let destroy = self
                .function_values
                .get("ysa_gc_runtime_destroy")
                .copied()
                .ok_or_else(|| {
                    BackendError::InvalidMir(
                        "missing declared callee `ysa_gc_runtime_destroy`".to_string(),
                    )
                })?;
            let _ = builder
                .build_call(
                    destroy,
                    &[gc_runtime.expect("gc runtime must exist").into()],
                    "gc_runtime_destroy",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
        }
        match main.return_type {
            Type::Unit => {
                builder
                    .build_return(None)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
            }
            _ => {
                let value = call.try_as_basic_value().basic().ok_or_else(|| {
                    BackendError::InvalidMir(
                        "entry wrapper call did not produce a return value".to_string(),
                    )
                })?;
                builder
                    .build_return(Some(&value))
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
            }
        }
        Ok(())
    }

    fn lower_basic_type(&self, ty: &Type) -> Result<BasicTypeEnum<'ctx>, BackendError> {
        match ty {
            Type::Bool => Ok(self.context.bool_type().into()),
            Type::I8 | Type::U8 => Ok(self.context.i8_type().into()),
            Type::I16 | Type::U16 => Ok(self.context.i16_type().into()),
            Type::I32 | Type::U32 => Ok(self.context.i32_type().into()),
            Type::I64 | Type::U64 | Type::ConstInt => Ok(self.context.i64_type().into()),
            Type::ConstFloat => Err(BackendError::InvalidMir(
                "untyped float reached LLVM lowering".to_string(),
            )),
            Type::F32 => Ok(self.context.f32_type().into()),
            Type::F64 => Ok(self.context.f64_type().into()),
            Type::Pointer { gc_managed, .. } | Type::UnknownArray { gc_managed, .. } => {
                Ok(self.context.ptr_type(gc_address_space(*gc_managed)).into())
            }
            Type::FixedArray { element, len } => {
                let element = self.lower_basic_type(element)?;
                let len = u32::try_from(*len).map_err(|_| {
                    BackendError::InvalidMir(format!("fixed array length `{len}` is too large"))
                })?;
                Ok(element.array_type(len).into())
            }
            Type::Slice { gc_managed, .. } => {
                let len = self.context.i64_type().into();
                let ptr = self.context.ptr_type(gc_address_space(*gc_managed)).into();
                Ok(self.context.struct_type(&[len, ptr], false).into())
            }
            Type::Option(inner) => {
                let tag = self.context.bool_type().into();
                let payload = self.lower_basic_type(inner)?;
                Ok(self.context.struct_type(&[tag, payload], false).into())
            }
            Type::ErrorUnion { error, payload } => {
                let tag = self.context.bool_type().into();
                let error = self.lower_basic_type(error)?;
                let payload = self.lower_basic_type(payload)?;
                Ok(self
                    .context
                    .struct_type(&[tag, error, payload], false)
                    .into())
            }
            Type::String => {
                let len = self.context.i64_type().into();
                let ptr = self.context.ptr_type(AddressSpace::default()).into();
                Ok(self.context.struct_type(&[len, ptr], false).into())
            }
            Type::Allocator | Type::Gc => Ok(self.allocator_struct_type().into()),
            Type::Proc { .. } => Ok(self.context.ptr_type(AddressSpace::default()).into()),
            Type::Aggregate(aggregate) => self
                .struct_type_for_aggregate(aggregate)
                .map(Into::into)
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "missing struct shape for `{}`",
                        aggregate.name
                    ))
                }),
            Type::Unit => Ok(self.context.struct_type(&[], false).into()),
            Type::Type
            | Type::Abi
            | Type::Target
            | Type::TargetKind
            | Type::TargetArch
            | Type::TargetOs
            | Type::Link
            | Type::LinkSet => Err(BackendError::Unsupported(
                "cannot lower compile-time-only values to LLVM".to_string(),
            )),
            Type::Module(_) => Err(BackendError::Unsupported(
                "cannot lower module values to LLVM".to_string(),
            )),
            Type::Unknown => Err(BackendError::InvalidMir(
                "cannot lower unknown type to LLVM".to_string(),
            )),
        }
    }

    fn lower_return_type(&self, ty: &Type) -> Result<Option<BasicTypeEnum<'ctx>>, BackendError> {
        match ty {
            Type::Unit => Ok(None),
            _ => self.lower_basic_type(ty).map(Some),
        }
    }

    fn is_signed_int(&self, ty: &Type) -> bool {
        matches!(
            ty,
            Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::ConstInt
        )
    }

    fn bit_width(&self, ty: &Type) -> Result<u32, BackendError> {
        match ty {
            Type::Bool => Ok(1),
            Type::I8 | Type::U8 => Ok(8),
            Type::I16 | Type::U16 => Ok(16),
            Type::I32 | Type::U32 => Ok(32),
            Type::I64 | Type::U64 | Type::ConstInt => Ok(64),
            other => Err(BackendError::Unsupported(format!(
                "bit width is not defined for `{}`",
                display_type(other)
            ))),
        }
    }

    fn integer_type_for(&self, ty: &Type) -> Result<inkwell::types::IntType<'ctx>, BackendError> {
        match ty {
            Type::Bool => Ok(self.context.bool_type()),
            Type::I8 | Type::U8 => Ok(self.context.i8_type()),
            Type::I16 | Type::U16 => Ok(self.context.i16_type()),
            Type::I32 | Type::U32 => Ok(self.context.i32_type()),
            Type::I64 | Type::U64 | Type::ConstInt => Ok(self.context.i64_type()),
            other => Err(BackendError::Unsupported(format!(
                "integer lowering is not implemented for `{}`",
                display_type(other)
            ))),
        }
    }

    fn get_or_declare_trap(&self) -> FunctionValue<'ctx> {
        if let Some(function) = self.module.get_function("llvm.trap") {
            return function;
        }
        let fn_type = self.context.void_type().fn_type(&[], false);
        self.module.add_function("llvm.trap", fn_type, None)
    }

    fn get_or_declare_overflow_intrinsic(
        &self,
        ty: &Type,
        op: BinaryOp,
    ) -> Result<FunctionValue<'ctx>, BackendError> {
        let width = self.bit_width(ty)?;
        let prefix = match op {
            BinaryOp::Add => {
                if self.is_signed_int(ty) {
                    "llvm.sadd.with.overflow"
                } else {
                    "llvm.uadd.with.overflow"
                }
            }
            BinaryOp::Sub => {
                if self.is_signed_int(ty) {
                    "llvm.ssub.with.overflow"
                } else {
                    "llvm.usub.with.overflow"
                }
            }
            BinaryOp::Mul => {
                if self.is_signed_int(ty) {
                    "llvm.smul.with.overflow"
                } else {
                    "llvm.umul.with.overflow"
                }
            }
            other => {
                return Err(BackendError::InvalidMir(format!(
                    "overflow intrinsic requested for non-overflow op `{}`",
                    op_name(other)
                )));
            }
        };
        let name = format!("{prefix}.i{width}");
        if let Some(function) = self.module.get_function(&name) {
            return Ok(function);
        }
        let int_type = self.integer_type_for(ty)?;
        let result_type = self
            .context
            .struct_type(&[int_type.into(), self.context.bool_type().into()], false);
        let fn_type = result_type.fn_type(&[int_type.into(), int_type.into()], false);
        Ok(self.module.add_function(&name, fn_type, None))
    }

    fn get_or_declare_memcmp(&self) -> FunctionValue<'ctx> {
        if let Some(function) = self.module.get_function("memcmp") {
            return function;
        }
        let ptr = self.context.ptr_type(AddressSpace::default());
        let size = self.context.i64_type();
        let fn_type = self
            .context
            .i32_type()
            .fn_type(&[ptr.into(), ptr.into(), size.into()], false);
        self.module.add_function("memcmp", fn_type, None)
    }
}

fn create_debug_info<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    mir: &MirModule,
) -> Option<ModuleDebugInfo<'ctx>> {
    let source_path = mir.source_path.as_deref()?;
    let source_path = Path::new(source_path);
    let filename = source_path.file_name()?.to_str()?;
    let directory = source_path
        .parent()
        .and_then(|path| path.to_str())
        .unwrap_or(".");
    module.add_basic_value_flag(
        "Debug Info Version",
        FlagBehavior::Warning,
        context.i32_type().const_int(3, false),
    );
    let (builder, compile_unit) = module.create_debug_info_builder(
        true,
        DWARFSourceLanguage::C,
        filename,
        directory,
        "ysa",
        false,
        "",
        0,
        "",
        DWARFEmissionKind::Full,
        0,
        false,
        false,
        "",
        "",
    );
    let file = builder.create_file(filename, directory);
    Some(ModuleDebugInfo {
        builder,
        compile_unit,
        file,
    })
}

fn function_debug_line(function: &MirFunction, mir: &MirModule) -> u32 {
    for block in &function.blocks {
        for statement in &block.statements {
            let span = match statement {
                Statement::Assign { source, .. } | Statement::Eval { source, .. } => source.span,
            };
            return mir.line_col(span.start).0.max(1);
        }
        if let Terminator::Return {
            source: Some(source),
            ..
        }
        | Terminator::Switch { source, .. } = &block.terminator
        {
            return mir.line_col(source.span.start).0.max(1);
        }
    }
    1
}

fn insert_debug_declare<'ctx>(
    debug: &ModuleDebugInfo<'ctx>,
    storage: PointerValue<'ctx>,
    variable: inkwell::debug_info::DILocalVariable<'ctx>,
    location: inkwell::debug_info::DILocation<'ctx>,
    instruction: InstructionValue<'ctx>,
) {
    let expression = debug.builder.create_expression(vec![]);
    // SAFETY: LLVM 21 returns debug records from declare insertion, but Inkwell's wrapper
    // still tries to reinterpret that result as an InstructionValue and panics. We call the
    // raw LLVM C API directly and intentionally ignore the returned debug record because we
    // only need the side effect of attaching the declaration to the instruction stream.
    unsafe {
        LLVMDIBuilderInsertDeclareRecordBefore(
            debug.builder.as_mut_ptr(),
            storage.as_value_ref(),
            variable.as_mut_ptr(),
            expression.as_mut_ptr(),
            location.as_mut_ptr(),
            instruction.as_value_ref(),
        );
    }
}

fn debug_type_for<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    ty: &Type,
) -> Result<DIType<'ctx>, BackendError> {
    let debug = module.debug.as_ref().ok_or_else(|| {
        BackendError::Unsupported("debug type requested without debug info enabled".to_string())
    })?;
    match ty {
        Type::Bool => Ok(debug
            .builder
            .create_basic_type("bool", 8, DW_ATE_BOOLEAN, DIFlags::PUBLIC)
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .as_type()),
        Type::I8 => Ok(debug
            .builder
            .create_basic_type("i8", 8, DW_ATE_SIGNED, DIFlags::PUBLIC)
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .as_type()),
        Type::U8 => Ok(debug
            .builder
            .create_basic_type("u8", 8, DW_ATE_UNSIGNED, DIFlags::PUBLIC)
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .as_type()),
        Type::I16 => Ok(debug
            .builder
            .create_basic_type("i16", 16, DW_ATE_SIGNED, DIFlags::PUBLIC)
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .as_type()),
        Type::U16 => Ok(debug
            .builder
            .create_basic_type("u16", 16, DW_ATE_UNSIGNED, DIFlags::PUBLIC)
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .as_type()),
        Type::I32 => Ok(debug
            .builder
            .create_basic_type("i32", 32, DW_ATE_SIGNED, DIFlags::PUBLIC)
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .as_type()),
        Type::U32 => Ok(debug
            .builder
            .create_basic_type("u32", 32, DW_ATE_UNSIGNED, DIFlags::PUBLIC)
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .as_type()),
        Type::I64 => Ok(debug
            .builder
            .create_basic_type("i64", 64, DW_ATE_SIGNED, DIFlags::PUBLIC)
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .as_type()),
        Type::U64 | Type::ConstInt => Ok(debug
            .builder
            .create_basic_type("u64", 64, DW_ATE_UNSIGNED, DIFlags::PUBLIC)
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .as_type()),
        Type::ConstFloat => Err(BackendError::InvalidMir(
            "untyped float reached LLVM debug type lowering".to_string(),
        )),
        Type::F32 => Ok(debug
            .builder
            .create_basic_type("f32", 32, DW_ATE_FLOAT, DIFlags::PUBLIC)
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .as_type()),
        Type::F64 => Ok(debug
            .builder
            .create_basic_type("f64", 64, DW_ATE_FLOAT, DIFlags::PUBLIC)
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .as_type()),
        Type::Pointer { pointee, .. } => {
            let pointee_ty = debug_type_for(module, pointee)?;
            let type_name = debug_type_name(ty);
            Ok(debug
                .builder
                .create_pointer_type(
                    &type_name,
                    pointee_ty,
                    module.target.pointer_size() * 8,
                    0,
                    AddressSpace::default(),
                )
                .as_type())
        }
        Type::UnknownArray { element, .. } => {
            let element_ty = debug_type_for(module, element)?;
            let type_name = debug_type_name(ty);
            Ok(debug
                .builder
                .create_pointer_type(
                    &type_name,
                    element_ty,
                    module.target.pointer_size() * 8,
                    0,
                    AddressSpace::default(),
                )
                .as_type())
        }
        Type::FixedArray { element, len } => {
            let element_ty = debug_type_for(module, element)?;
            let element_basic_ty = module.lower_basic_type(element)?;
            let element_size = module
                .target_data
                .get_store_size(&element_basic_ty.as_any_type_enum());
            let element_align = module
                .target_data
                .get_abi_alignment(&element_basic_ty.as_any_type_enum());
            let upper = i64::try_from(*len).map_err(|_| {
                BackendError::InvalidMir("fixed array debug length is too large".to_string())
            })?;
            Ok(debug
                .builder
                .create_array_type(
                    element_ty,
                    element_size.saturating_mul(*len).saturating_mul(8),
                    element_align.saturating_mul(8),
                    &[Range {
                        start: 0,
                        end: upper,
                    }],
                )
                .as_type())
        }
        Type::Aggregate(aggregate) => debug_aggregate_type(module, aggregate),
        Type::Option(inner) => {
            let field_names = [String::from("$tag"), String::from("$some")];
            let field_types = [Type::Bool, inner.as_ref().clone()];
            debug_lowered_composite_type(
                module,
                &debug_type_name(ty),
                ty,
                &field_names,
                &field_types,
            )
        }
        Type::ErrorUnion { error, payload } => {
            let field_names = [
                String::from("$tag"),
                String::from("$err"),
                String::from("$ok"),
            ];
            let field_types = [Type::Bool, error.as_ref().clone(), payload.as_ref().clone()];
            debug_lowered_composite_type(
                module,
                &debug_type_name(ty),
                ty,
                &field_names,
                &field_types,
            )
        }
        Type::String => {
            let field_names = [String::from("len"), String::from("bytes")];
            let field_types = [
                Type::U64,
                Type::Pointer {
                    pointee: Arc::new(Type::U8),
                    mutable: false,
                    gc_managed: false,
                    allocator: None,
                },
            ];
            debug_lowered_composite_type(
                module,
                &debug_type_name(ty),
                ty,
                &field_names,
                &field_types,
            )
        }
        Type::Slice {
            element,
            zero_terminated: _,
            gc_managed,
            allocator,
            mutable,
        } => {
            let field_names = [String::from("len"), String::from("ptr")];
            let field_types = [
                Type::U64,
                Type::Pointer {
                    pointee: element.clone(),
                    mutable: *mutable,
                    gc_managed: *gc_managed,
                    allocator: *allocator,
                },
            ];
            debug_lowered_composite_type(
                module,
                &debug_type_name(ty),
                ty,
                &field_names,
                &field_types,
            )
        }
        Type::Unit => Ok(debug
            .builder
            .create_basic_type("void", 0, DW_ATE_ADDRESS, DIFlags::PUBLIC)
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .as_type()),
        Type::Allocator => debug_lowered_composite_type(
            module,
            "Allocator",
            ty,
            &["kind".to_string(), "state".to_string()],
            &[
                Type::U8,
                Type::Pointer {
                    pointee: Arc::new(Type::U8),
                    mutable: true,
                    gc_managed: false,
                    allocator: None,
                },
            ],
        ),
        Type::Gc => debug_lowered_composite_type(
            module,
            "GC",
            ty,
            &["kind".to_string(), "state".to_string()],
            &[
                Type::U8,
                Type::Pointer {
                    pointee: Arc::new(Type::U8),
                    mutable: true,
                    gc_managed: false,
                    allocator: None,
                },
            ],
        ),
        Type::Type
        | Type::Abi
        | Type::Target
        | Type::TargetKind
        | Type::TargetArch
        | Type::TargetOs
        | Type::Link
        | Type::LinkSet
        | Type::Module(_)
        | Type::Unknown => Err(BackendError::Unsupported(format!(
            "debug info for type `{:?}` is not supported",
            ty
        ))),
        Type::Proc { .. } => {
            let pointee_ty = debug
                .builder
                .create_basic_type("u8", 8, DW_ATE_UNSIGNED, DIFlags::PUBLIC)
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .as_type();
            Ok(debug
                .builder
                .create_pointer_type(
                    "proc",
                    pointee_ty,
                    module.target.pointer_size() * 8,
                    0,
                    AddressSpace::default(),
                )
                .as_type())
        }
    }
}

fn debug_lowered_composite_type<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    type_name: &str,
    lowered_ty: &Type,
    field_names: &[String],
    field_types: &[Type],
) -> Result<DIType<'ctx>, BackendError> {
    module.debug.as_ref().ok_or_else(|| {
        BackendError::Unsupported("composite debug type requested without debug info".to_string())
    })?;
    let llvm_struct = module.lower_basic_type(lowered_ty)?.into_struct_type();
    build_debug_composite_type(module, type_name, field_names, field_types, llvm_struct)
}

fn build_debug_composite_type<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    name: &str,
    field_names: &[String],
    field_types: &[Type],
    llvm_struct: StructType<'ctx>,
) -> Result<DIType<'ctx>, BackendError> {
    let debug = module.debug.as_ref().ok_or_else(|| {
        BackendError::Unsupported("composite debug type requested without debug info".to_string())
    })?;
    let mut members = Vec::with_capacity(field_names.len());
    for (index, (field_name, field_ty)) in field_names.iter().zip(field_types.iter()).enumerate() {
        let member_name = debug_member_name(field_name);
        let member_ty = debug_type_for(module, field_ty)?;
        let llvm_field_ty = llvm_struct
            .get_field_type_at_index(index as u32)
            .ok_or_else(|| {
                BackendError::InvalidMir(format!("missing LLVM field {index} for `{name}`"))
            })?;
        let size_bits = module.target_data.get_bit_size(&llvm_field_ty);
        let align_bits = module.target_data.get_abi_alignment(&llvm_field_ty) * 8;
        let offset_bits = module
            .target_data
            .offset_of_element(&llvm_struct, index as u32)
            .unwrap_or(0)
            * 8;
        members.push(
            debug
                .builder
                .create_member_type(
                    debug.compile_unit.as_debug_info_scope(),
                    member_name.as_ref(),
                    debug.file,
                    1,
                    size_bits,
                    align_bits,
                    offset_bits,
                    DIFlags::PUBLIC,
                    member_ty,
                )
                .as_type(),
        );
    }
    Ok(debug
        .builder
        .create_struct_type(
            debug.compile_unit.as_debug_info_scope(),
            name,
            debug.file,
            1,
            module.target_data.get_bit_size(&llvm_struct),
            module.target_data.get_abi_alignment(&llvm_struct) * 8,
            DIFlags::PUBLIC,
            None,
            &members,
            0,
            None,
            name,
        )
        .as_type())
}

fn debug_member_name(field_name: &str) -> Cow<'_, str> {
    match field_name {
        "$tag" => Cow::Borrowed("tag"),
        "$some" => Cow::Borrowed("some"),
        "$err" => Cow::Borrowed("err"),
        "$ok" => Cow::Borrowed("ok"),
        other => Cow::Borrowed(other),
    }
}

fn debug_aggregate_type<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    aggregate: &ysa_sema::AggregateType,
) -> Result<DIType<'ctx>, BackendError> {
    let shape_key = aggregate_key_if_known(aggregate)
        .or_else(|| {
            let name = aggregate.name.rsplit('.').next().unwrap_or(&aggregate.name);
            let mut matches = module
                .mir
                .structs
                .iter()
                .filter(|(_, shape)| shape.name == name)
                .map(|(key, _)| key.clone());
            let first = matches.next()?;
            matches.next().is_none().then_some(first)
        })
        .ok_or_else(|| {
            BackendError::InvalidMir(format!("missing MIR shape for `{}`", aggregate.name))
        })?;
    if let Some(cached) = module
        .debug_aggregate_types
        .borrow()
        .get(&shape_key)
        .copied()
    {
        return Ok(cached.as_type());
    }
    let debug = module.debug.as_ref().ok_or_else(|| {
        BackendError::Unsupported("aggregate debug type requested without debug info".to_string())
    })?;
    let placeholder = unsafe {
        debug
            .builder
            .create_placeholder_derived_type(module.context)
    };
    module
        .debug_aggregate_types
        .borrow_mut()
        .insert(shape_key.clone(), placeholder);

    let shape = module.mir.structs.get(&shape_key).ok_or_else(|| {
        BackendError::InvalidMir(format!("missing MIR shape for `{}`", aggregate.name))
    })?;
    let llvm_struct = module
        .struct_types
        .get(&shape_key)
        .copied()
        .ok_or_else(|| {
            BackendError::InvalidMir(format!("missing LLVM struct type for `{}`", aggregate.name))
        })?;

    let composite = build_debug_composite_type(
        module,
        &aggregate.name,
        &shape.field_names,
        &shape.field_types,
        llvm_struct,
    )?;
    let typedef = debug.builder.create_typedef(
        composite,
        &aggregate.name,
        debug.file,
        1,
        debug.compile_unit.as_debug_info_scope(),
        0,
    );
    unsafe {
        debug
            .builder
            .replace_placeholder_derived_type(placeholder, typedef);
    }
    module
        .debug_aggregate_types
        .borrow_mut()
        .insert(shape_key, typedef);
    Ok(typedef.as_type())
}

fn debug_type_name(ty: &Type) -> String {
    match ty {
        Type::Bool => "bool".to_string(),
        Type::I8 => "i8".to_string(),
        Type::U8 => "u8".to_string(),
        Type::I16 => "i16".to_string(),
        Type::U16 => "u16".to_string(),
        Type::I32 => "i32".to_string(),
        Type::U32 => "u32".to_string(),
        Type::I64 => "i64".to_string(),
        Type::U64 => "u64".to_string(),
        Type::F32 => "f32".to_string(),
        Type::F64 => "f64".to_string(),
        Type::ConstInt => "const_int".to_string(),
        Type::ConstFloat => "const_float".to_string(),
        Type::Unit => "void".to_string(),
        Type::String => "string".to_string(),
        Type::Slice { element, .. } => format!("[]{}", debug_type_name(element)),
        Type::UnknownArray {
            element,
            zero_terminated,
            ..
        } => {
            let prefix = if *zero_terminated { "[*:0]" } else { "[*]" };
            format!("{prefix}{}", debug_type_name(element))
        }
        Type::FixedArray { element, len } => format!("[{len}]{}", debug_type_name(element)),
        Type::Option(inner) => format!("?{}", debug_type_name(inner)),
        Type::Pointer {
            pointee, mutable, ..
        } => {
            if *mutable {
                format!("^mut {}", debug_type_name(pointee))
            } else {
                format!("^{}", debug_type_name(pointee))
            }
        }
        Type::Aggregate(aggregate) => aggregate.name.clone(),
        Type::ErrorUnion { error, payload } => {
            format!("{}!{}", debug_type_name(error), debug_type_name(payload))
        }
        Type::Type => "type".to_string(),
        Type::Allocator => "Allocator".to_string(),
        Type::Gc => "GC".to_string(),
        Type::Abi => "Abi".to_string(),
        Type::Target => "Target".to_string(),
        Type::TargetKind => "TargetKind".to_string(),
        Type::TargetArch => "TargetArch".to_string(),
        Type::TargetOs => "TargetOs".to_string(),
        Type::Link => "Link".to_string(),
        Type::LinkSet => "LinkSet".to_string(),
        Type::Proc { .. } => "proc".to_string(),
        Type::Module(name) => format!("module({name:?})"),
        Type::Unknown => "unknown".to_string(),
    }
}

fn type_contains_gc_trace_edges(ty: &Type, mir: &MirModule) -> bool {
    match ty {
        Type::Pointer {
            gc_managed: true, ..
        }
        | Type::Slice {
            gc_managed: true, ..
        }
        | Type::UnknownArray {
            gc_managed: true, ..
        } => true,
        Type::FixedArray { element, .. } => type_contains_gc_trace_edges(element, mir),
        Type::Pointer {
            gc_managed: false, ..
        }
        | Type::Slice {
            gc_managed: false, ..
        }
        | Type::UnknownArray {
            gc_managed: false, ..
        }
        | Type::Gc
        | Type::Bool
        | Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::F32
        | Type::F64
        | Type::String
        | Type::ConstInt
        | Type::ConstFloat
        | Type::Unit
        | Type::Type
        | Type::Allocator
        | Type::Abi
        | Type::Target
        | Type::TargetKind
        | Type::TargetArch
        | Type::TargetOs
        | Type::Link
        | Type::LinkSet
        | Type::Proc { .. }
        | Type::Module(_)
        | Type::Unknown => false,
        Type::Option(inner) => type_contains_gc_trace_edges(inner, mir),
        Type::ErrorUnion { error, payload } => {
            type_contains_gc_trace_edges(error, mir) || type_contains_gc_trace_edges(payload, mir)
        }
        Type::Aggregate(aggregate) => mir_struct_shape(mir, aggregate)
            .map(|shape| {
                shape
                    .field_types
                    .iter()
                    .any(|field_ty| type_contains_gc_trace_edges(field_ty, mir))
            })
            .unwrap_or(false),
    }
}

fn gc_trace_key(ty: &Type) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in trace_type_identity(ty).as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn trace_type_identity(ty: &Type) -> String {
    match ty {
        Type::Pointer {
            pointee,
            mutable,
            gc_managed,
            allocator,
        } => format!(
            "ptr(mut={mutable},gc={gc_managed},alloc={allocator:?},to={})",
            trace_type_identity(pointee)
        ),
        Type::Slice {
            element,
            zero_terminated: _,
            gc_managed,
            allocator,
            mutable,
        } => format!(
            "slice(mut={mutable},gc={gc_managed},alloc={allocator:?},elem={})",
            trace_type_identity(element)
        ),
        Type::UnknownArray {
            element,
            zero_terminated,
            gc_managed,
            allocator,
            mutable,
        } => format!(
            "unknown_array(zero={zero_terminated},mut={mutable},gc={gc_managed},alloc={allocator:?},elem={})",
            trace_type_identity(element)
        ),
        Type::FixedArray { element, len } => {
            format!("array(len={len},elem={})", trace_type_identity(element))
        }
        Type::Option(inner) => format!("option({})", trace_type_identity(inner)),
        Type::ErrorUnion { error, payload } => format!(
            "error_union(err={},ok={})",
            trace_type_identity(error),
            trace_type_identity(payload)
        ),
        Type::Aggregate(aggregate) => format!(
            "aggregate({:?},{}:{})",
            aggregate.module_key, aggregate.decl_id.0, aggregate.name
        ),
        _ => format!("{ty:?}"),
    }
}

fn debug_subroutine_type<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    function: &MirFunction,
) -> Result<inkwell::debug_info::DISubroutineType<'ctx>, BackendError> {
    let debug = module.debug.as_ref().ok_or_else(|| {
        BackendError::Unsupported("subroutine debug type requested without debug info".to_string())
    })?;
    let return_type = match function.return_type {
        Type::Unit => None,
        _ => Some(debug_type_for(module, &function.return_type)?),
    };
    let mut parameter_types = Vec::with_capacity(function.param_count);
    for local in function.locals.iter().take(function.param_count) {
        parameter_types.push(debug_type_for(module, &local.ty)?);
    }
    Ok(debug.builder.create_subroutine_type(
        debug.file,
        return_type,
        &parameter_types,
        DIFlags::PUBLIC,
    ))
}

fn lexical_scope_for_span<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    debug_scope: DISubprogram<'ctx>,
    lexical_blocks: &RefCell<HashMap<(u32, u32), DILexicalBlock<'ctx>>>,
    span: ysa_diagnostics::Span,
) -> Option<inkwell::debug_info::DIScope<'ctx>> {
    let debug = module.debug.as_ref()?;
    let (line, column) = module.mir.line_col(span.start);
    let key = (line.max(1), column.max(1));
    if let Some(scope) = lexical_blocks.borrow().get(&key).copied() {
        return Some(scope.as_debug_info_scope());
    }
    let scope = debug.builder.create_lexical_block(
        debug_scope.as_debug_info_scope(),
        debug.file,
        key.0,
        key.1,
    );
    lexical_blocks.borrow_mut().insert(key, scope);
    Some(scope.as_debug_info_scope())
}

impl<'ctx, 'a, 'mir, 'm> FunctionLowerer<'ctx, 'a, 'mir, 'm> {
    fn new(
        module: &'a ModuleLowerer<'ctx, 'mir, 'm>,
        function: &'mir MirFunction,
        llvm_function: FunctionValue<'ctx>,
    ) -> Result<Self, BackendError> {
        let debug_scope = if let Some(debug) = module.debug.as_ref() {
            let line = function_debug_line(function, module.mir);
            let subroutine_type = debug_subroutine_type(module, function)?;
            let subprogram = debug.builder.create_function(
                debug.compile_unit.as_debug_info_scope(),
                &function.name,
                Some(&function.canonical_name),
                debug.file,
                line,
                subroutine_type,
                true,
                true,
                line,
                DIFlags::PUBLIC,
                false,
            );
            llvm_function.set_subprogram(subprogram);
            Some(subprogram)
        } else {
            None
        };
        let blocks = function
            .blocks
            .iter()
            .map(|block| {
                module
                    .context
                    .append_basic_block(llvm_function, &format!("bb{}", block.id.0))
            })
            .collect::<Vec<_>>();
        let entry_builder = module.context.create_builder();
        entry_builder.position_at_end(blocks[0]);
        let lexical_blocks = RefCell::new(HashMap::new());
        let mut declare_anchor = None;
        if let (Some(debug), Some(debug_scope)) = (module.debug.as_ref(), debug_scope) {
            let line = function_debug_line(function, module.mir);
            let location = debug.builder.create_debug_location(
                module.context,
                line,
                1,
                debug_scope.as_debug_info_scope(),
                None,
            );
            entry_builder.set_current_debug_location(location);
        }
        let mut locals = Vec::with_capacity(function.locals.len());
        for local in &function.locals {
            let alloca = entry_builder
                .build_alloca(module.lower_basic_type(&local.ty)?, &local.name)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            if declare_anchor.is_none() {
                declare_anchor = alloca.as_instruction_value();
            }
            locals.push(alloca);
        }
        for (index, param) in llvm_function
            .get_param_iter()
            .take(function.param_count)
            .enumerate()
        {
            let ptr = locals.get(index).copied().ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "parameter {} missing local storage in `{}`",
                    index, function.canonical_name
                ))
            })?;
            let store = entry_builder
                .build_store(ptr, param)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            if declare_anchor.is_none() {
                declare_anchor = Some(store);
            }
        }
        let gc_allocator = if module.function_uses_gc_hidden_param(&function.canonical_name) {
            llvm_function
                .get_nth_param(function.param_count as u32)
                .map(|param| param.into_pointer_value())
        } else {
            None
        };
        if let (Some(debug), Some(debug_scope)) = (module.debug.as_ref(), debug_scope) {
            let line = function_debug_line(function, module.mir);
            let location = debug.builder.create_debug_location(
                module.context,
                line,
                1,
                debug_scope.as_debug_info_scope(),
                None,
            );
            for (index, local) in function.locals.iter().enumerate() {
                let storage = locals.get(index).copied().ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "local {} missing stack storage in `{}`",
                        index, function.canonical_name
                    ))
                })?;
                let ty = debug_type_for(module, &local.ty)?;
                let variable = if index < function.param_count {
                    debug.builder.create_parameter_variable(
                        debug_scope.as_debug_info_scope(),
                        &local.name,
                        (index + 1) as u32,
                        debug.file,
                        line,
                        ty,
                        true,
                        DIFlags::PUBLIC,
                    )
                } else {
                    let scope = local
                        .definition_span
                        .and_then(|span| {
                            lexical_scope_for_span(module, debug_scope, &lexical_blocks, span)
                        })
                        .unwrap_or_else(|| debug_scope.as_debug_info_scope());
                    debug.builder.create_auto_variable(
                        scope,
                        &local.name,
                        debug.file,
                        line,
                        ty,
                        true,
                        DIFlags::PUBLIC,
                        0,
                    )
                };
                if let Some(anchor) = declare_anchor {
                    insert_debug_declare(debug, storage, variable, location, anchor);
                }
            }
        }
        Ok(Self {
            module,
            builder: &module.builder,
            function,
            llvm_function,
            debug_scope,
            lexical_blocks,
            blocks,
            gc_allocator,
            locals,
        })
    }

    fn lower(&mut self) -> Result<(), BackendError> {
        for block in &self.function.blocks {
            let llvm_block = self.block(block.id)?;
            self.builder.position_at_end(llvm_block);
            for statement in &block.statements {
                self.lower_statement(statement)?;
            }
            if self
                .builder
                .get_insert_block()
                .and_then(|block| block.get_terminator())
                .is_none()
            {
                self.lower_terminator(&block.terminator)?;
            }
        }
        Ok(())
    }

    fn lower_statement(&mut self, statement: &Statement) -> Result<(), BackendError> {
        match statement {
            Statement::Assign { source, .. } | Statement::Eval { source, .. } => {
                self.set_debug_location(source.span);
            }
        }
        match statement {
            Statement::Assign { target, value, .. } => {
                let ptr = self.lower_place_ptr(target)?;
                let target_ty = self.place_type(target)?;
                let value = self.lower_rvalue(value, Some(&target_ty))?;
                if is_gc_pointer_type(&target_ty)
                    && self.module.module_uses_gc()
                    && points_into_gc_heap(ptr)
                {
                    if let BasicValueEnum::PointerValue(value_ptr) = value {
                        if let Some(write_barrier) =
                            self.module.function_values.get("ysa_gc_write_barrier")
                        {
                            self.builder
                                .build_call(*write_barrier, &[ptr.into(), value_ptr.into()], "")
                                .map_err(|error| BackendError::Llvm(error.to_string()))?;
                        }
                    }
                }
                self.builder
                    .build_store(ptr, value)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                Ok(())
            }
            Statement::Eval { value, .. } => match value {
                Rvalue::GcEnable { .. } => Ok(()),
                Rvalue::InitGc { .. } => {
                    let _ = self.lower_rvalue(value, None)?;
                    Ok(())
                }
                Rvalue::Collect { .. } | Rvalue::Free { .. } => {
                    let _ = self.lower_rvalue(value, None)?;
                    Ok(())
                }
                Rvalue::Call {
                    ty: Type::Unit,
                    callee,
                    abi,
                    args,
                    safepoint,
                    source,
                    ..
                } => {
                    let function = self
                        .module
                        .function_values
                        .get(callee)
                        .copied()
                        .ok_or_else(|| {
                            BackendError::InvalidMir(format!("missing declared callee `{callee}`"))
                        })?;
                    let args = if matches!(abi, CallAbi::Ysa) {
                        let mut llvm_args = args
                            .iter()
                            .enumerate()
                            .map(|(index, operand)| {
                                let param_ty = function
                                    .get_nth_param(index as u32)
                                    .ok_or_else(|| {
                                        BackendError::InvalidMir(format!(
                                            "missing LLVM param {} for `{callee}`",
                                            index
                                        ))
                                    })?
                                    .get_type();
                                self.lower_operand_with_llvm_type(operand, param_ty)
                                    .map(Into::into)
                            })
                            .collect::<Result<Vec<BasicMetadataValueEnum<'ctx>>, _>>()?;
                        if self.module.function_uses_gc_hidden_param(callee) {
                            let gc_allocator = self.gc_allocator.ok_or_else(|| {
                                BackendError::InvalidMir(format!(
                                    "call to `{callee}` requires a hidden GC allocator param"
                                ))
                            })?;
                            llvm_args.push(gc_allocator.into());
                        }
                        llvm_args
                    } else {
                        let mut llvm_args = Vec::new();
                        for operand in args {
                            let operand_ty = operand_type(self.function, operand, self.module.mir)?;
                            match self
                                .module
                                .lower_extern_param_abi(ExternAbiKind::NativeC, &operand_ty)?
                            {
                                ExternParamAbi::Direct(param_ty) => llvm_args.push(
                                    self.lower_operand_with_llvm_type(operand, param_ty)?.into(),
                                ),
                                ExternParamAbi::Split {
                                    coercion_ty,
                                    field_types,
                                } => {
                                    let coerced = self.lower_extern_split_arg(
                                        operand,
                                        &operand_ty,
                                        coercion_ty,
                                        field_types.as_slice(),
                                    )?;
                                    let coerced = coerced.into_struct_value();
                                    for (field_index, field_ty) in field_types.iter().enumerate() {
                                        let field = self
                                            .builder
                                            .build_extract_value(
                                                coerced,
                                                field_index as u32,
                                                "abi_split_arg",
                                            )
                                            .map_err(|error| {
                                                BackendError::Llvm(error.to_string())
                                            })?;
                                        llvm_args.push(
                                            self.coerce_value_to_llvm_type(field, *field_ty)?
                                                .into(),
                                        );
                                    }
                                }
                            }
                        }
                        llvm_args
                    };
                    let call = self
                        .builder
                        .build_call(function, &args, "call")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    if *safepoint {
                        self.module.annotate_safepoint_callsite(
                            call,
                            self.function,
                            source,
                            callee,
                        );
                    }
                    Ok(())
                }
                _ => {
                    let _ = self.lower_rvalue(value, None)?;
                    Ok(())
                }
            },
        }
    }

    fn lower_terminator(&mut self, terminator: &Terminator) -> Result<(), BackendError> {
        match terminator {
            Terminator::Return {
                source: Some(source),
                ..
            }
            | Terminator::Switch { source, .. } => self.set_debug_location(source.span),
            Terminator::Return { source: None, .. } | Terminator::Goto { .. } => {}
        }
        match terminator {
            Terminator::Return {
                value: Some(value), ..
            } => {
                let value =
                    self.lower_operand_with_type(value, Some(&self.function.return_type))?;
                self.builder
                    .build_return(Some(&value))
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                Ok(())
            }
            Terminator::Return { value: None, .. } => {
                self.builder
                    .build_return(None)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                Ok(())
            }
            Terminator::Goto { target } => {
                self.builder
                    .build_unconditional_branch(self.block(*target)?)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                Ok(())
            }
            Terminator::Switch {
                discr,
                arms,
                otherwise,
                ..
            } => {
                let default_block = self.block(otherwise.ok_or_else(|| {
                    BackendError::Unsupported(
                        "LLVM lowering requires an explicit otherwise block for `match`"
                            .to_string(),
                    )
                })?)?;
                if arms
                    .iter()
                    .any(|(constant, _)| matches!(constant, Constant::String(_)))
                {
                    let discr = self.lower_operand_with_type(discr, Some(&Type::String))?;
                    self.lower_string_match(discr, arms, default_block)
                } else {
                    let discr = self.lower_operand(discr)?.into_int_value();
                    let branches = arms
                        .iter()
                        .map(|(constant, target)| {
                            let constant =
                                self.lower_switch_constant(&discr.get_type(), constant)?;
                            Ok((constant, self.block(*target)?))
                        })
                        .collect::<Result<Vec<_>, BackendError>>()?;
                    self.builder
                        .build_switch(discr, default_block, &branches)
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    Ok(())
                }
            }
        }
    }

    fn set_debug_location(&self, span: ysa_diagnostics::Span) {
        let Some(debug_scope) = self
            .debug_scope
            .and_then(|scope| {
                lexical_scope_for_span(self.module, scope, &self.lexical_blocks, span)
            })
            .or_else(|| self.debug_scope.map(|scope| scope.as_debug_info_scope()))
        else {
            return;
        };
        let Some(debug) = self.module.debug.as_ref() else {
            return;
        };
        let (line, column) = self.module.mir.line_col(span.start);
        let location = debug.builder.create_debug_location(
            self.module.context,
            line.max(1),
            column.max(1),
            debug_scope,
            None,
        );
        self.builder.set_current_debug_location(location);
    }

    fn lower_switch_constant(
        &self,
        discr_ty: &inkwell::types::IntType<'ctx>,
        constant: &Constant,
    ) -> Result<IntValue<'ctx>, BackendError> {
        match constant {
            Constant::Int(value) => Ok(discr_ty.const_int(*value as u64, true)),
            Constant::F32(_) | Constant::F64(_) => Err(BackendError::Unsupported(
                "float `match` lowering to LLVM is not implemented yet".to_string(),
            )),
            Constant::Bool(value) => Ok(discr_ty.const_int(u64::from(*value), false)),
            Constant::String(_)
            | Constant::Allocator(_)
            | Constant::Null(_)
            | Constant::ProcRef { .. } => Err(BackendError::Unsupported(
                "string `match` lowering to LLVM is not implemented yet".to_string(),
            )),
        }
    }

    fn lower_string_match(
        &mut self,
        discr: BasicValueEnum<'ctx>,
        arms: &[(Constant, BasicBlockId)],
        default_block: BasicBlock<'ctx>,
    ) -> Result<(), BackendError> {
        let entry = self.builder.get_insert_block().ok_or_else(|| {
            BackendError::InvalidMir("string match lowering lost insert block".to_string())
        })?;
        let discr = discr.into_struct_value();
        let discr_len = self
            .builder
            .build_extract_value(discr, 0, "str_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let discr_ptr = self
            .builder
            .build_extract_value(discr, 1, "str_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let mut next_block = default_block;

        for (index, (constant, target)) in arms.iter().enumerate().rev() {
            let Constant::String(value) = constant else {
                return Err(BackendError::InvalidMir(
                    "string match arm expected string constant".to_string(),
                ));
            };
            let check_block = self
                .module
                .context
                .append_basic_block(self.llvm_function, &format!("str_match_check_{index}"));
            let compare_block = self
                .module
                .context
                .append_basic_block(self.llvm_function, &format!("str_match_cmp_{index}"));

            self.builder.position_at_end(check_block);
            let (expected_len, expected_ptr) = self.build_string_literal_parts(value)?;
            let len_matches = self
                .builder
                .build_int_compare(inkwell::IntPredicate::EQ, discr_len, expected_len, "len_eq")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.builder
                .build_conditional_branch(len_matches, compare_block, next_block)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;

            self.builder.position_at_end(compare_block);
            let memcmp = self.module.get_or_declare_memcmp();
            let compared = self
                .builder
                .build_call(
                    memcmp,
                    &[discr_ptr.into(), expected_ptr.into(), expected_len.into()],
                    "memcmp",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .try_as_basic_value()
                .basic()
                .ok_or_else(|| {
                    BackendError::InvalidMir("memcmp did not return a value".to_string())
                })?
                .into_int_value();
            let is_equal = self
                .builder
                .build_int_compare(
                    inkwell::IntPredicate::EQ,
                    compared,
                    self.context().i32_type().const_zero(),
                    "str_eq",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.builder
                .build_conditional_branch(is_equal, self.block(*target)?, next_block)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;

            next_block = check_block;
        }

        self.builder.position_at_end(entry);
        self.builder
            .build_unconditional_branch(next_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn build_string_literal_parts(
        &self,
        value: &str,
    ) -> Result<(IntValue<'ctx>, PointerValue<'ctx>), BackendError> {
        let literal = self
            .lower_constant(&Constant::String(value.to_string()), Some(&Type::String))?
            .into_struct_value();
        let len = self
            .builder
            .build_extract_value(literal, 0, "literal_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let ptr = self
            .builder
            .build_extract_value(literal, 1, "literal_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        Ok((len, ptr))
    }

    fn lower_rvalue(
        &mut self,
        rvalue: &Rvalue,
        expected_ty: Option<&Type>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match rvalue {
            Rvalue::Use { operand, ty, .. } => self.lower_operand_with_type(
                operand,
                match (ty, expected_ty) {
                    (Type::ConstInt, Some(expected_ty)) => Some(expected_ty),
                    _ => Some(ty),
                },
            ),
            Rvalue::Binary {
                ty, lhs, op, rhs, ..
            } => self.lower_binary(ty, *op, lhs, rhs),
            Rvalue::Compare {
                ty, lhs, op, rhs, ..
            } => self.lower_compare(ty, *op, lhs, rhs),
            Rvalue::AggregateStruct { ty, fields, .. } => {
                if let Type::FixedArray { element, len } = ty {
                    if *len as usize != fields.len() {
                        return Err(BackendError::InvalidMir(format!(
                            "fixed array element count mismatch: expected {}, got {}",
                            len,
                            fields.len()
                        )));
                    }
                    let array_ty = self.module.lower_basic_type(ty)?.into_array_type();
                    let mut array_value = array_ty.get_undef();
                    for (index, operand) in fields.iter().enumerate() {
                        let value = self.lower_operand_with_type(operand, Some(element))?;
                        array_value = self
                            .builder
                            .build_insert_value(array_value, value, index as u32, "insert_element")
                            .map_err(|error| BackendError::Llvm(error.to_string()))?
                            .into_array_value();
                    }
                    return Ok(array_value.into());
                }
                let Type::Aggregate(aggregate) = ty else {
                    return Err(BackendError::InvalidMir(
                        "aggregate struct rvalue must carry a struct type".to_string(),
                    ));
                };
                let struct_ty = self
                    .module
                    .struct_types
                    .get(&aggregate_key(aggregate))
                    .copied()
                    .or_else(|| llvm_struct_type(&self.module.struct_types, aggregate))
                    .ok_or_else(|| {
                        BackendError::InvalidMir(format!(
                            "missing LLVM struct type for `{}`",
                            aggregate.name
                        ))
                    })?;
                let shape = mir_struct_shape(self.module.mir, aggregate).ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "missing MIR struct shape for `{}`",
                        aggregate.name
                    ))
                })?;
                let mut aggregate_value = struct_ty.get_undef();
                for (index, operand) in fields.iter().enumerate() {
                    let field_ty = shape.field_types.get(index).ok_or_else(|| {
                        BackendError::InvalidMir(format!(
                            "field index {} out of bounds for `{}`",
                            index, aggregate.name
                        ))
                    })?;
                    let field = self.lower_operand_with_type(operand, Some(field_ty))?;
                    aggregate_value = self
                        .builder
                        .build_insert_value(aggregate_value, field, index as u32, "insert_field")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                        .into_struct_value();
                }
                Ok(aggregate_value.into())
            }
            Rvalue::Variant {
                ty,
                variant_index,
                payload,
                ..
            } => {
                let variant_ty = match expected_ty {
                    Some(Type::Option(inner)) if matches!(ty, Type::Option(_)) => {
                        Type::Option(inner.clone())
                    }
                    _ => ty.clone(),
                };
                lower_variant_value(self, &variant_ty, *variant_index, payload.as_ref())
            }
            Rvalue::AddressOf { place, .. } => Ok(self.lower_place_ptr(place)?.into()),
            Rvalue::Cast {
                ty,
                source_ty,
                value,
                kind,
                ..
            } => self.lower_cast(*kind, ty, source_ty, value),
            Rvalue::GcEnable { .. } => Err(BackendError::InvalidMir(
                "GC enable cannot appear in a value position".to_string(),
            )),
            Rvalue::InitGc { .. } => {
                let gc_allocator = self.gc_allocator.ok_or_else(|| {
                    BackendError::InvalidMir(
                        "GC init requires a hidden allocator param".to_string(),
                    )
                })?;
                let allocator_ty = self.module.allocator_struct_type();
                let mut value = allocator_ty.get_undef();
                value = self
                    .builder
                    .build_insert_value(
                        value,
                        self.context()
                            .i8_type()
                            .const_int(allocator_tag(AllocatorKind::Gc), false),
                        0,
                        "allocator_kind",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                value = self
                    .builder
                    .build_insert_value(value, gc_allocator, 1, "allocator_state")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                Ok(value.into())
            }
            Rvalue::GcAllocator { gc, .. } => self.lower_operand_with_type(gc, Some(&Type::Gc)),
            Rvalue::Collect { source, gc } => self.lower_collect(gc, source),
            Rvalue::Realloc {
                allocator_value,
                ty,
                value,
                count,
                ..
            } => self.lower_realloc(allocator_value, ty, value, count),
            Rvalue::Free {
                allocator_value,
                value,
                ..
            } => self.lower_free(allocator_value, value),
            Rvalue::MemCopy {
                dst, src, count, ..
            } => self.lower_mem_copy(dst, src, count.as_ref()),
            Rvalue::MemSet { dst, value, .. } => self.lower_mem_set(dst, value),
            Rvalue::Alloc {
                allocator_value,
                ty,
                element_ty,
                count,
                ..
            } => self.lower_alloc(allocator_value, ty, element_ty, count),
            Rvalue::Call {
                source,
                ty,
                callee,
                abi,
                safepoint,
                args,
            } => {
                let function = self
                    .module
                    .function_values
                    .get(callee)
                    .copied()
                    .ok_or_else(|| {
                        BackendError::InvalidMir(format!("missing declared callee `{callee}`"))
                    })?;
                let llvm_args = if matches!(abi, CallAbi::Ysa) {
                    let mut llvm_args = args
                        .iter()
                        .enumerate()
                        .map(|(index, operand)| {
                            let param_ty = function
                                .get_nth_param(index as u32)
                                .ok_or_else(|| {
                                    BackendError::InvalidMir(format!(
                                        "missing LLVM param {} for `{callee}`",
                                        index
                                    ))
                                })?
                                .get_type();
                            self.lower_operand_with_llvm_type(operand, param_ty)
                                .map(Into::into)
                        })
                        .collect::<Result<Vec<BasicMetadataValueEnum<'ctx>>, _>>()?;
                    if self.module.function_uses_gc_hidden_param(callee) {
                        let gc_allocator = self.gc_allocator.ok_or_else(|| {
                            BackendError::InvalidMir(format!(
                                "call to `{callee}` requires a hidden GC allocator param"
                            ))
                        })?;
                        llvm_args.push(gc_allocator.into());
                    }
                    llvm_args
                } else {
                    let mut llvm_args = Vec::new();
                    for operand in args {
                        let operand_ty = operand_type(self.function, operand, self.module.mir)?;
                        match self
                            .module
                            .lower_extern_param_abi(ExternAbiKind::NativeC, &operand_ty)?
                        {
                            ExternParamAbi::Direct(param_ty) => llvm_args
                                .push(self.lower_operand_with_llvm_type(operand, param_ty)?.into()),
                            ExternParamAbi::Split {
                                coercion_ty,
                                field_types,
                            } => {
                                let coerced = self.lower_extern_split_arg(
                                    operand,
                                    &operand_ty,
                                    coercion_ty,
                                    field_types.as_slice(),
                                )?;
                                let coerced = coerced.into_struct_value();
                                for (field_index, field_ty) in field_types.iter().enumerate() {
                                    let field = self
                                        .builder
                                        .build_extract_value(
                                            coerced,
                                            field_index as u32,
                                            "abi_split_arg",
                                        )
                                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                                    llvm_args.push(
                                        self.coerce_value_to_llvm_type(field, *field_ty)?.into(),
                                    );
                                }
                            }
                        }
                    }
                    llvm_args
                };
                let call = self
                    .builder
                    .build_call(function, &llvm_args, "call")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                if *safepoint {
                    self.module
                        .annotate_safepoint_callsite(call, self.function, source, callee);
                }
                match ty {
                    Type::Unit => Err(BackendError::InvalidMir(
                        "unit-returning call cannot appear in an rvalue".to_string(),
                    )),
                    _ => {
                        let value = call.try_as_basic_value().basic().ok_or_else(|| {
                            BackendError::InvalidMir(format!(
                                "non-unit call to `{callee}` did not produce a value"
                            ))
                        })?;
                        let expected_ty = self.module.lower_basic_type(ty)?;
                        self.coerce_value_to_llvm_type(value, expected_ty)
                    }
                }
            }
            Rvalue::CallPtr {
                ty,
                callee,
                params,
                return_type,
                args,
                ..
            } => {
                let param_types = params
                    .iter()
                    .map(|param| self.module.lower_basic_type(&param.ty))
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .map(BasicMetadataTypeEnum::from)
                    .collect::<Vec<_>>();
                let fn_type = match self.module.lower_return_type(return_type)? {
                    Some(return_ty) => return_ty.fn_type(&param_types, false),
                    None => self.context().void_type().fn_type(&param_types, false),
                };
                let callee_value = self.lower_operand(callee)?.into_pointer_value();
                let llvm_args = args
                    .iter()
                    .zip(params.iter())
                    .map(|(arg, param)| {
                        let param_ty = self.module.lower_basic_type(&param.ty)?;
                        self.lower_operand_with_llvm_type(arg, param_ty)
                            .map(Into::into)
                    })
                    .collect::<Result<Vec<BasicMetadataValueEnum<'ctx>>, _>>()?;
                let call = self
                    .builder
                    .build_indirect_call(fn_type, callee_value, &llvm_args, "call_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                match ty {
                    Type::Unit => Ok(self.context().struct_type(&[], false).get_undef().into()),
                    _ => {
                        let value = call.try_as_basic_value().basic().ok_or_else(|| {
                            BackendError::InvalidMir(
                                "non-unit indirect call did not produce a value".to_string(),
                            )
                        })?;
                        let expected_ty = self.module.lower_basic_type(ty)?;
                        self.coerce_value_to_llvm_type(value, expected_ty)
                    }
                }
            }
            Rvalue::SliceIndex {
                element_ty,
                slice,
                index,
                ..
            } => self.lower_slice_index(element_ty, slice, index),
            Rvalue::SliceRange {
                ty,
                slice,
                start,
                end,
                ..
            } => self.lower_slice_range(ty, slice, start, end.as_ref()),
            Rvalue::Not { operand, .. } => {
                let value = self
                    .lower_operand_with_type(operand, Some(&Type::Bool))?
                    .into_int_value();
                self.builder
                    .build_not(value, "not")
                    .map_err(|error| BackendError::Llvm(error.to_string()))
                    .map(Into::into)
            }
        }
    }

    fn lower_mem_copy(
        &mut self,
        dst: &Operand,
        src: &Operand,
        count: Option<&Operand>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let dst_ty = operand_type(self.function, dst, self.module.mir)?;
        let Type::Slice { element, .. } = &dst_ty else {
            return Err(BackendError::InvalidMir(
                "@memCopy destination must be a slice".to_string(),
            ));
        };
        let src_ty = operand_type(self.function, src, self.module.mir)?;
        if !mem_copy_slice_types_compatible(&dst_ty, &src_ty) {
            return Err(BackendError::InvalidMir(
                "@memCopy operands must have matching slice storage types".to_string(),
            ));
        }

        let dst_value = self
            .lower_operand_with_type(dst, Some(&dst_ty))?
            .into_struct_value();
        let src_value = self
            .lower_operand_with_type(src, Some(&src_ty))?
            .into_struct_value();
        let dst_len = self
            .builder
            .build_extract_value(dst_value, 0, "memcopy_dst_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let dst_ptr = self
            .builder
            .build_extract_value(dst_value, 1, "memcopy_dst_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let src_len = self
            .builder
            .build_extract_value(src_value, 0, "memcopy_src_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let src_ptr = self
            .builder
            .build_extract_value(src_value, 1, "memcopy_src_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();

        let count = match count {
            Some(count) => self
                .lower_operand_with_type(count, Some(&Type::U64))?
                .into_int_value(),
            None => src_len,
        };
        let src_too_short = self
            .builder
            .build_int_compare(IntPredicate::UGT, count, src_len, "memcopy_src_too_short")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(src_too_short, "@memCopy source too short")?;
        let dst_too_short = self
            .builder
            .build_int_compare(IntPredicate::UGT, count, dst_len, "memcopy_dst_too_short")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(dst_too_short, "@memCopy destination too short")?;
        let ptrs_equal = self
            .builder
            .build_int_compare(IntPredicate::EQ, dst_ptr, src_ptr, "memcopy_same_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let non_empty = self
            .builder
            .build_int_compare(
                IntPredicate::NE,
                count,
                count.get_type().const_zero(),
                "memcopy_non_empty",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let overlaps = self
            .builder
            .build_and(ptrs_equal, non_empty, "memcopy_overlap")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(overlaps, "@memCopy overlapping slices")?;

        let element_ty = self.module.lower_basic_type(element)?;
        let element_size = self
            .module
            .target_data
            .get_store_size(&element_ty.as_any_type_enum());
        let element_align = u32::from(
            self.module
                .target_data
                .get_abi_alignment(&element_ty.as_any_type_enum()),
        );
        let element_size = count.get_type().const_int(element_size, false);
        let total_size = self
            .builder
            .build_int_mul(count, element_size, "memcopy_size")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_memcpy(dst_ptr, element_align, src_ptr, element_align, total_size)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(self.context().bool_type().const_zero().into())
    }

    fn lower_mem_set(
        &mut self,
        dst: &Operand,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let dst_ty = operand_type(self.function, dst, self.module.mir)?;
        let Type::Slice { element, .. } = &dst_ty else {
            return Err(BackendError::InvalidMir(
                "@memSet destination must be a slice".to_string(),
            ));
        };
        let dst_value = self
            .lower_operand_with_type(dst, Some(&dst_ty))?
            .into_struct_value();
        let dst_len = self
            .builder
            .build_extract_value(dst_value, 0, "memset_dst_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let dst_ptr = self
            .builder
            .build_extract_value(dst_value, 1, "memset_dst_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let element_ty = self.module.lower_basic_type(element)?;
        let element_size = self
            .module
            .target_data
            .get_store_size(&element_ty.as_any_type_enum());
        let element_align = u32::from(
            self.module
                .target_data
                .get_abi_alignment(&element_ty.as_any_type_enum()),
        );
        let element_size_value = dst_len.get_type().const_int(element_size, false);
        let value = self.lower_operand_with_type(value, Some(element))?;
        let alloca = self
            .builder
            .build_alloca(element_ty, "memset_value")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_store(alloca, value)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        let mut index = dst_len.get_type().const_zero();
        let loop_block = self
            .context()
            .append_basic_block(self.llvm_function, "memset_loop");
        let body_block = self
            .context()
            .append_basic_block(self.llvm_function, "memset_body");
        let done_block = self
            .context()
            .append_basic_block(self.llvm_function, "memset_done");
        let preheader = self.builder.get_insert_block().ok_or_else(|| {
            BackendError::InvalidMir("@memSet lowered without insertion block".into())
        })?;
        self.builder
            .build_unconditional_branch(loop_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder.position_at_end(loop_block);
        let phi = self
            .builder
            .build_phi(dst_len.get_type(), "memset_index")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        phi.add_incoming(&[(&index, preheader)]);
        index = phi.as_basic_value().into_int_value();
        let has_more = self
            .builder
            .build_int_compare(IntPredicate::ULT, index, dst_len, "memset_has_more")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_conditional_branch(has_more, body_block, done_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(body_block);
        let offset = self
            .builder
            .build_int_mul(index, element_size_value, "memset_offset")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let dst_byte_ptr = unsafe {
            self.builder
                .build_in_bounds_gep(self.context().i8_type(), dst_ptr, &[offset], "memset_dst")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        self.builder
            .build_memcpy(
                dst_byte_ptr,
                element_align,
                alloca,
                element_align,
                element_size_value,
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let next = self
            .builder
            .build_int_add(index, dst_len.get_type().const_int(1, false), "memset_next")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let body_end = self.builder.get_insert_block().ok_or_else(|| {
            BackendError::InvalidMir("@memSet body missing insertion block".into())
        })?;
        self.builder
            .build_unconditional_branch(loop_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder.position_at_end(loop_block);
        phi.add_incoming(&[(&next, body_end)]);
        self.builder.position_at_end(done_block);
        Ok(self.context().bool_type().const_zero().into())
    }

    fn lower_alloc(
        &mut self,
        allocator_value: &Operand,
        result_ty: &Type,
        element_ty: &Type,
        count: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match result_ty {
            Type::Pointer {
                gc_managed: true, ..
            }
            | Type::Slice {
                gc_managed: true, ..
            } => self.lower_gc_alloc(allocator_value, result_ty, element_ty, count),
            Type::Pointer {
                gc_managed: false, ..
            }
            | Type::Slice {
                gc_managed: false, ..
            } => self.lower_non_gc_alloc(allocator_value, result_ty, element_ty, count),
            _ => Err(BackendError::InvalidMir(format!(
                "allocation requires pointer or slice result, got `{}`",
                display_type(result_ty)
            ))),
        }
    }

    fn lower_collect(
        &mut self,
        gc: &Operand,
        source: &SourceInfo,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let function = self
            .module
            .function_values
            .get("ysa_gc_collect")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_collect`".to_string())
            })?;
        let gc_value = self
            .lower_operand_with_type(gc, Some(&Type::Gc))?
            .into_struct_value();
        let gc_allocator = self
            .builder
            .build_extract_value(gc_value, 1, "gc_state")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let call = self
            .builder
            .build_call(function, &[gc_allocator.into()], "gc_collect")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.module
            .annotate_safepoint_callsite(call, self.function, source, "ysa_gc_collect");
        call.try_as_basic_value().basic().ok_or_else(|| {
            BackendError::InvalidMir(
                "native lowering for `gc.collect()` did not produce a value".to_string(),
            )
        })
    }

    fn lower_free(
        &mut self,
        allocator_value: &Operand,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        self.assert_allocator_matches(allocator_value, AllocatorKind::C)?;
        let free = self
            .module
            .function_values
            .get("free")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `free`".to_string())
            })?;
        let value_ty = operand_type(self.function, value, self.module.mir)?;
        let ptr = match value_ty {
            Type::Pointer {
                gc_managed: false, ..
            } => self
                .lower_operand_with_type(value, Some(&value_ty))?
                .into_pointer_value(),
            Type::Slice {
                gc_managed: false, ..
            } => {
                let slice = self
                    .lower_operand_with_type(value, Some(&value_ty))?
                    .into_struct_value();
                self.builder
                    .build_extract_value(slice, 1, "slice_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_pointer_value()
            }
            _ => {
                return Err(BackendError::InvalidMir(
                    "allocator.free requires a raw pointer or slice operand".to_string(),
                ));
            }
        };
        let _ = self
            .builder
            .build_call(free, &[ptr.into()], "free")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(self.context().struct_type(&[], false).get_undef().into())
    }

    fn lower_realloc(
        &mut self,
        allocator_value: &Operand,
        result_ty: &Type,
        value: &Operand,
        count: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let Type::Slice { element, .. } = result_ty else {
            return Err(BackendError::InvalidMir(
                "allocator.realloc requires a slice result type".to_string(),
            ));
        };
        let usize_ty = self.module.pointer_sized_int_type();
        let new_count = self
            .lower_operand_with_llvm_type(count, usize_ty.into())?
            .into_int_value();
        let slice = self
            .lower_operand_with_type(value, Some(result_ty))?
            .into_struct_value();
        let old_count = self
            .builder
            .build_extract_value(slice, 0, "slice_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let old_ptr = self
            .builder
            .build_extract_value(slice, 1, "slice_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let element_basic_ty = self.module.lower_basic_type(element)?;
        let element_size_bytes = self
            .module
            .target_data
            .get_store_size(&element_basic_ty.as_any_type_enum());
        let element_size = usize_ty.const_int(element_size_bytes, false);
        let element_align = usize_ty.const_int(
            u64::from(
                self.module
                    .target_data
                    .get_abi_alignment(&element_basic_ty.as_any_type_enum()),
            ),
            false,
        );
        let old_size = self
            .builder
            .build_int_mul(old_count, element_size, "realloc_old_size")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let new_size = self
            .builder
            .build_int_mul(new_count, element_size, "realloc_new_size")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let new_ptr = match result_ty {
            Type::Slice {
                gc_managed: true, ..
            } => {
                let realloc = self
                    .module
                    .function_values
                    .get("ysa_gc_realloc")
                    .copied()
                    .ok_or_else(|| {
                        BackendError::InvalidMir(
                            "missing declared callee `ysa_gc_realloc`".to_string(),
                        )
                    })?;
                let trace = self.module.gc_trace_callback_ptr(element)?;
                let gc_allocator =
                    self.lower_gc_allocator_state(allocator_value, AllocatorKind::Gc)?;
                self.builder
                    .build_call(
                        realloc,
                        &[
                            gc_allocator.into(),
                            old_ptr.into(),
                            old_size.into(),
                            new_size.into(),
                            element_align.into(),
                            trace.into(),
                            new_count.into(),
                        ],
                        "gc_realloc",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .try_as_basic_value()
                    .basic()
                    .ok_or_else(|| {
                        BackendError::InvalidMir(
                            "ysa_gc_realloc did not produce a value".to_string(),
                        )
                    })?
                    .into_pointer_value()
            }
            Type::Slice {
                gc_managed: false, ..
            } => {
                self.assert_allocator_matches(allocator_value, AllocatorKind::C)?;
                let realloc = self
                    .module
                    .function_values
                    .get("ysa_c_realloc_raw")
                    .copied()
                    .ok_or_else(|| {
                        BackendError::InvalidMir(
                            "missing declared callee `ysa_c_realloc_raw`".to_string(),
                        )
                    })?;
                self.builder
                    .build_call(
                        realloc,
                        &[
                            old_ptr.into(),
                            old_size.into(),
                            new_size.into(),
                            element_align.into(),
                        ],
                        "c_realloc",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .try_as_basic_value()
                    .basic()
                    .ok_or_else(|| {
                        BackendError::InvalidMir(
                            "ysa_c_realloc_raw did not produce a value".to_string(),
                        )
                    })?
                    .into_pointer_value()
            }
            _ => {
                return Err(BackendError::InvalidMir(
                    "allocator.realloc requires a slice result type".to_string(),
                ));
            }
        };
        let slice_ty = self.module.lower_basic_type(result_ty)?.into_struct_type();
        let mut new_slice = slice_ty.get_undef();
        new_slice = self
            .builder
            .build_insert_value(new_slice, new_count, 0, "slice_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        new_slice = self
            .builder
            .build_insert_value(new_slice, new_ptr, 1, "slice_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        Ok(new_slice.into())
    }

    fn lower_gc_alloc(
        &mut self,
        allocator_value: &Operand,
        result_ty: &Type,
        element_ty: &Type,
        count: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let gc_alloc = self
            .module
            .function_values
            .get("ysa_gc_alloc")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_alloc`".to_string())
            })?;
        let usize_ty = self.module.pointer_sized_int_type();
        let count_value = self
            .lower_operand_with_llvm_type(count, usize_ty.into())?
            .into_int_value();
        let element_basic_ty = self.module.lower_basic_type(element_ty)?;
        let element_size_bytes = self
            .module
            .target_data
            .get_store_size(&element_basic_ty.as_any_type_enum());
        let element_size = usize_ty.const_int(element_size_bytes, false);
        let element_align = usize_ty.const_int(
            u64::from(
                self.module
                    .target_data
                    .get_abi_alignment(&element_basic_ty.as_any_type_enum()),
            ),
            false,
        );
        let trace = self.module.gc_trace_callback_ptr(element_ty)?;
        let gc_allocator = self.lower_gc_allocator_state(allocator_value, AllocatorKind::Gc)?;
        let total_size = self
            .builder
            .build_int_mul(count_value, element_size, "gc_alloc_size")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let call = self
            .builder
            .build_call(
                gc_alloc,
                &[
                    gc_allocator.into(),
                    total_size.into(),
                    element_align.into(),
                    trace.into(),
                    count_value.into(),
                ],
                "gc_alloc",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let ptr = call
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| {
                BackendError::InvalidMir("ysa_gc_alloc did not produce a value".to_string())
            })?
            .into_pointer_value();
        match result_ty {
            Type::Pointer {
                gc_managed: true, ..
            } => Ok(ptr.into()),
            Type::Slice {
                gc_managed: true, ..
            } => {
                let slice_ty = self.module.lower_basic_type(result_ty)?.into_struct_type();
                let mut slice = slice_ty.get_undef();
                slice = self
                    .builder
                    .build_insert_value(slice, count_value, 0, "slice_len")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                slice = self
                    .builder
                    .build_insert_value(slice, ptr, 1, "slice_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                Ok(slice.into())
            }
            Type::Pointer {
                gc_managed: false, ..
            }
            | Type::Slice {
                gc_managed: false, ..
            } => Err(BackendError::InvalidMir(
                "GC allocation cannot produce a raw pointer or slice".to_string(),
            )),
            other => Err(BackendError::InvalidMir(format!(
                "GC allocation requires pointer or slice result, got `{}`",
                display_type(other)
            ))),
        }
    }

    fn lower_non_gc_alloc(
        &mut self,
        allocator_value: &Operand,
        result_ty: &Type,
        element_ty: &Type,
        count: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match allocator_value {
            Operand::Const(Constant::Allocator(AllocatorKind::C)) => {
                return self.lower_raw_alloc(result_ty, element_ty, count, false);
            }
            Operand::Const(Constant::Allocator(AllocatorKind::Arena)) => {
                return self.lower_raw_alloc(result_ty, element_ty, count, true);
            }
            Operand::Const(Constant::Allocator(AllocatorKind::Stack)) => {
                return self.lower_stack_alloc(result_ty, element_ty, count);
            }
            Operand::Const(Constant::Allocator(AllocatorKind::Gc)) => {
                return Err(BackendError::InvalidMir(
                    "GC allocator cannot lower through raw allocation".to_string(),
                ));
            }
            _ => {}
        }
        let allocator = self
            .lower_operand_with_type(allocator_value, Some(&Type::Allocator))?
            .into_struct_value();
        let kind = self
            .builder
            .build_extract_value(allocator, 0, "allocator_kind")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let c_block = self
            .context()
            .append_basic_block(self.llvm_function, "alloc_c");
        let arena_block = self
            .context()
            .append_basic_block(self.llvm_function, "alloc_arena");
        let stack_block = self
            .context()
            .append_basic_block(self.llvm_function, "alloc_stack");
        let trap_block = self
            .context()
            .append_basic_block(self.llvm_function, "alloc_bad_kind");
        let cont_block = self
            .context()
            .append_basic_block(self.llvm_function, "alloc_done");
        self.builder
            .build_switch(
                kind,
                trap_block,
                &[
                    (
                        self.context()
                            .i8_type()
                            .const_int(allocator_tag(AllocatorKind::C), false),
                        c_block,
                    ),
                    (
                        self.context()
                            .i8_type()
                            .const_int(allocator_tag(AllocatorKind::Arena), false),
                        arena_block,
                    ),
                    (
                        self.context()
                            .i8_type()
                            .const_int(allocator_tag(AllocatorKind::Stack), false),
                        stack_block,
                    ),
                ],
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(c_block);
        let c_value = self.lower_raw_alloc(result_ty, element_ty, count, false)?;
        let c_block_end = self.builder.get_insert_block().expect("alloc c block");
        self.builder
            .build_unconditional_branch(cont_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(arena_block);
        let arena_value = self.lower_raw_alloc(result_ty, element_ty, count, true)?;
        let arena_block_end = self.builder.get_insert_block().expect("alloc arena block");
        self.builder
            .build_unconditional_branch(cont_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(stack_block);
        let stack_value = self.lower_stack_alloc(result_ty, element_ty, count)?;
        let stack_block_end = self.builder.get_insert_block().expect("alloc stack block");
        self.builder
            .build_unconditional_branch(cont_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(trap_block);
        let trap = self.module.get_or_declare_trap();
        self.builder
            .build_call(trap, &[], "trap")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_unreachable()
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(cont_block);
        let phi = self
            .builder
            .build_phi(self.module.lower_basic_type(result_ty)?, "alloc_result")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        phi.add_incoming(&[
            (&c_value, c_block_end),
            (&arena_value, arena_block_end),
            (&stack_value, stack_block_end),
        ]);
        self.builder.position_at_end(cont_block);
        Ok(phi.as_basic_value())
    }

    fn lower_raw_alloc(
        &mut self,
        result_ty: &Type,
        element_ty: &Type,
        count: &Operand,
        arena: bool,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let usize_ty = self.module.pointer_sized_int_type();
        let count_value = self
            .lower_operand_with_llvm_type(count, usize_ty.into())?
            .into_int_value();
        let element_basic_ty = self.module.lower_basic_type(element_ty)?;
        let element_size_bytes = self
            .module
            .target_data
            .get_store_size(&element_basic_ty.as_any_type_enum());
        let element_size = usize_ty.const_int(element_size_bytes, false);
        let element_align = usize_ty.const_int(
            u64::from(
                self.module
                    .target_data
                    .get_abi_alignment(&element_basic_ty.as_any_type_enum()),
            ),
            false,
        );
        let ptr = if arena {
            let arena_alloc = self
                .module
                .function_values
                .get("ysa_arena_alloc_raw")
                .copied()
                .ok_or_else(|| {
                    BackendError::InvalidMir(
                        "missing declared callee `ysa_arena_alloc_raw`".to_string(),
                    )
                })?;
            let total_size = self
                .builder
                .build_int_mul(count_value, element_size, "arena_alloc_size")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.builder
                .build_call(
                    arena_alloc,
                    &[total_size.into(), element_align.into()],
                    "arena_alloc",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .try_as_basic_value()
                .basic()
                .ok_or_else(|| {
                    BackendError::InvalidMir(
                        "ysa_arena_alloc_raw did not produce a value".to_string(),
                    )
                })?
                .into_pointer_value()
        } else {
            let calloc = self
                .module
                .function_values
                .get("calloc")
                .copied()
                .ok_or_else(|| {
                    BackendError::InvalidMir("missing declared callee `calloc`".to_string())
                })?;
            self.builder
                .build_call(calloc, &[count_value.into(), element_size.into()], "calloc")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .try_as_basic_value()
                .basic()
                .ok_or_else(|| {
                    BackendError::InvalidMir("calloc did not produce a value".to_string())
                })?
                .into_pointer_value()
        };
        match result_ty {
            Type::Pointer {
                gc_managed: false, ..
            } => Ok(ptr.into()),
            Type::Slice {
                gc_managed: false, ..
            } => {
                let slice_ty = self.module.lower_basic_type(result_ty)?.into_struct_type();
                let mut slice = slice_ty.get_undef();
                slice = self
                    .builder
                    .build_insert_value(slice, count_value, 0, "slice_len")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                slice = self
                    .builder
                    .build_insert_value(slice, ptr, 1, "slice_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                Ok(slice.into())
            }
            Type::Pointer {
                gc_managed: true, ..
            }
            | Type::Slice {
                gc_managed: true, ..
            } => Err(BackendError::InvalidMir(
                "raw allocation cannot produce a GC-managed pointer or slice".to_string(),
            )),
            other => Err(BackendError::InvalidMir(format!(
                "allocation requires pointer or slice result, got `{}`",
                display_type(other)
            ))),
        }
    }

    fn lower_stack_alloc(
        &mut self,
        result_ty: &Type,
        element_ty: &Type,
        count: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let usize_ty = self.module.pointer_sized_int_type();
        let count_value = self
            .lower_operand_with_llvm_type(count, usize_ty.into())?
            .into_int_value();
        let element_basic_ty = self.module.lower_basic_type(element_ty)?;
        let element_size_bytes = self
            .module
            .target_data
            .get_store_size(&element_basic_ty.as_any_type_enum());
        let element_size = usize_ty.const_int(element_size_bytes, false);
        let element_align = u32::from(
            self.module
                .target_data
                .get_abi_alignment(&element_basic_ty.as_any_type_enum()),
        );
        let ptr = self
            .builder
            .build_array_alloca(element_basic_ty, count_value, "stack_alloc")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let total_size = self
            .builder
            .build_int_mul(count_value, element_size, "stack_alloc_size")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let zero = self.context().i8_type().const_zero();
        let _ = self
            .builder
            .build_memset(ptr, element_align, zero, total_size)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        match result_ty {
            Type::Pointer {
                gc_managed: false, ..
            } => Ok(ptr.into()),
            Type::Slice {
                gc_managed: false, ..
            } => {
                let slice_ty = self.module.lower_basic_type(result_ty)?.into_struct_type();
                let mut slice = slice_ty.get_undef();
                slice = self
                    .builder
                    .build_insert_value(slice, count_value, 0, "slice_len")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                slice = self
                    .builder
                    .build_insert_value(slice, ptr, 1, "slice_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                Ok(slice.into())
            }
            Type::Pointer {
                gc_managed: true, ..
            }
            | Type::Slice {
                gc_managed: true, ..
            } => Err(BackendError::InvalidMir(
                "stack allocation cannot produce a GC-managed pointer or slice".to_string(),
            )),
            other => Err(BackendError::InvalidMir(format!(
                "stack allocation requires pointer or slice result, got `{}`",
                display_type(other)
            ))),
        }
    }

    fn lower_binary(
        &mut self,
        ty: &Type,
        op: BinaryOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if matches!(ty, Type::F32 | Type::F64) {
            let lhs = self
                .lower_operand_with_type(lhs, Some(ty))?
                .into_float_value();
            let rhs = self
                .lower_operand_with_type(rhs, Some(ty))?
                .into_float_value();
            return match op {
                BinaryOp::FloatAdd => Ok(self
                    .builder
                    .build_float_add(lhs, rhs, "fadd")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into()),
                BinaryOp::FloatSub => Ok(self
                    .builder
                    .build_float_sub(lhs, rhs, "fsub")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into()),
                BinaryOp::FloatMul => Ok(self
                    .builder
                    .build_float_mul(lhs, rhs, "fmul")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into()),
                BinaryOp::FloatDiv => Ok(self
                    .builder
                    .build_float_div(lhs, rhs, "fdiv")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into()),
                BinaryOp::FloatRem => Ok(self
                    .builder
                    .build_float_rem(lhs, rhs, "frem")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into()),
                BinaryOp::Add
                | BinaryOp::Sub
                | BinaryOp::Mul
                | BinaryOp::Div
                | BinaryOp::Rem
                | BinaryOp::AddWrap
                | BinaryOp::SubWrap
                | BinaryOp::MulWrap
                | BinaryOp::BitAnd
                | BinaryOp::BitOr
                | BinaryOp::BitXor
                | BinaryOp::BitShl
                | BinaryOp::BitShr
                | BinaryOp::BitRotL
                | BinaryOp::BitRotR => {
                    return Err(BackendError::InvalidMir(format!(
                        "float binary op `{}` is invalid for LLVM lowering",
                        op_name(op)
                    )));
                }
            };
        }
        let lhs = self
            .lower_operand_with_type(lhs, Some(ty))?
            .into_int_value();
        let rhs = self
            .lower_operand_with_type(rhs, Some(ty))?
            .into_int_value();
        match op {
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul => {
                self.lower_checked_arithmetic(ty, op, lhs, rhs)
            }
            BinaryOp::Div | BinaryOp::Rem => self.lower_checked_division(ty, op, lhs, rhs),
            BinaryOp::FloatAdd
            | BinaryOp::FloatSub
            | BinaryOp::FloatMul
            | BinaryOp::FloatDiv
            | BinaryOp::FloatRem => Err(BackendError::InvalidMir(format!(
                "float binary op `{}` is invalid for integer LLVM lowering",
                op_name(op)
            ))),
            BinaryOp::AddWrap => Ok(self
                .builder
                .build_int_add(lhs, rhs, "add_wrap")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::SubWrap => Ok(self
                .builder
                .build_int_sub(lhs, rhs, "sub_wrap")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::MulWrap => Ok(self
                .builder
                .build_int_mul(lhs, rhs, "mul_wrap")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::BitAnd => Ok(self
                .builder
                .build_and(lhs, rhs, "band")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::BitOr => Ok(self
                .builder
                .build_or(lhs, rhs, "bor")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::BitXor => Ok(self
                .builder
                .build_xor(lhs, rhs, "bxor")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::BitShl => self.lower_wrapping_shift(ty, true, lhs, rhs),
            BinaryOp::BitShr => self.lower_wrapping_shift(ty, false, lhs, rhs),
            BinaryOp::BitRotL => self.lower_rotate(ty, true, lhs, rhs),
            BinaryOp::BitRotR => self.lower_rotate(ty, false, lhs, rhs),
        }
    }

    fn lower_compare(
        &mut self,
        ty: &Type,
        op: CompareOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if matches!(ty, Type::F32 | Type::F64) {
            let lhs = self
                .lower_operand_with_type(lhs, Some(ty))?
                .into_float_value();
            let rhs = self
                .lower_operand_with_type(rhs, Some(ty))?
                .into_float_value();
            let predicate = match op {
                CompareOp::FloatLt => inkwell::FloatPredicate::OLT,
                CompareOp::FloatLe => inkwell::FloatPredicate::OLE,
                CompareOp::FloatEq => inkwell::FloatPredicate::OEQ,
                CompareOp::Lt | CompareOp::Le | CompareOp::Eq => {
                    return Err(BackendError::InvalidMir(
                        "plain comparison op is invalid for float LLVM lowering".to_string(),
                    ));
                }
            };
            return Ok(self
                .builder
                .build_float_compare(predicate, lhs, rhs, "fcmp")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into());
        }
        let lhs = self
            .lower_operand_with_type(lhs, Some(ty))?
            .into_int_value();
        let rhs = self
            .lower_operand_with_type(rhs, Some(ty))?
            .into_int_value();
        let predicate = if self.module.is_signed_int(ty) {
            match op {
                CompareOp::Lt => inkwell::IntPredicate::SLT,
                CompareOp::Le => inkwell::IntPredicate::SLE,
                CompareOp::Eq => inkwell::IntPredicate::EQ,
                CompareOp::FloatLt | CompareOp::FloatLe | CompareOp::FloatEq => {
                    return Err(BackendError::InvalidMir(
                        "float comparison op is invalid for integer LLVM lowering".to_string(),
                    ));
                }
            }
        } else {
            match op {
                CompareOp::Lt => inkwell::IntPredicate::ULT,
                CompareOp::Le => inkwell::IntPredicate::ULE,
                CompareOp::Eq => inkwell::IntPredicate::EQ,
                CompareOp::FloatLt | CompareOp::FloatLe | CompareOp::FloatEq => {
                    return Err(BackendError::InvalidMir(
                        "float comparison op is invalid for integer LLVM lowering".to_string(),
                    ));
                }
            }
        };
        Ok(self
            .builder
            .build_int_compare(predicate, lhs, rhs, "cmp")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into())
    }

    fn lower_slice_index(
        &mut self,
        element_ty: &Type,
        slice: &Operand,
        index: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let slice_ty = operand_type(self.function, slice, self.module.mir)?;
        let index = self
            .lower_operand_with_type(index, Some(&Type::U64))?
            .into_int_value();
        let element_type = self.module.lower_basic_type(element_ty)?;
        let element_ptr = match &slice_ty {
            Type::Slice { .. } => {
                let slice = self
                    .lower_operand_with_type(slice, Some(&slice_ty))?
                    .into_struct_value();
                let ptr = self
                    .builder
                    .build_extract_value(slice, 1, "slice_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_pointer_value();
                unsafe {
                    self.builder
                        .build_in_bounds_gep(element_type, ptr, &[index], "slice_index_ptr")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                }
            }
            Type::UnknownArray { .. } => {
                let ptr = self
                    .lower_operand_with_type(slice, Some(&slice_ty))?
                    .into_pointer_value();
                unsafe {
                    self.builder
                        .build_in_bounds_gep(element_type, ptr, &[index], "unknown_array_index_ptr")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                }
            }
            Type::FixedArray { .. } => {
                let array_value = self.lower_operand_with_type(slice, Some(&slice_ty))?;
                let array_ty = self.module.lower_basic_type(&slice_ty)?;
                let array_slot = self
                    .builder
                    .build_alloca(array_ty, "array_index_slot")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                self.builder
                    .build_store(array_slot, array_value)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                unsafe {
                    self.builder
                        .build_in_bounds_gep(
                            array_ty,
                            array_slot,
                            &[self.context().i64_type().const_zero(), index],
                            "array_index_ptr",
                        )
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                }
            }
            _ => {
                return Err(BackendError::InvalidMir(
                    "index requires a slice, fixed array, or unknown-length array operand"
                        .to_string(),
                ));
            }
        };
        self.builder
            .build_load(element_type, element_ptr, "slice_index_load")
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }

    fn lower_slice_range(
        &mut self,
        ty: &Type,
        slice: &Operand,
        start: &Operand,
        end: Option<&Operand>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let Type::Slice { element, .. } = ty else {
            return Err(BackendError::InvalidMir(
                "slice range result must be a slice".to_string(),
            ));
        };
        let slice_ty = operand_type(self.function, slice, self.module.mir)?;
        if !matches!(slice_ty, Type::Slice { .. }) {
            return Err(BackendError::InvalidMir(
                "slice range requires a slice operand".to_string(),
            ));
        }
        let slice = self
            .lower_operand_with_type(slice, Some(&slice_ty))?
            .into_struct_value();
        let len = self
            .builder
            .build_extract_value(slice, 0, "range_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let ptr = self
            .builder
            .build_extract_value(slice, 1, "range_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let start = self
            .lower_operand_with_type(start, Some(&Type::U64))?
            .into_int_value();
        let end = match end {
            Some(end) => self
                .lower_operand_with_type(end, Some(&Type::U64))?
                .into_int_value(),
            None => len,
        };
        let start_after_end = self
            .builder
            .build_int_compare(IntPredicate::UGT, start, end, "range_start_after_end")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(start_after_end, "slice range start after end")?;
        let end_oob = self
            .builder
            .build_int_compare(IntPredicate::UGT, end, len, "range_end_oob")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(end_oob, "slice range out of bounds")?;
        let range_len = self
            .builder
            .build_int_sub(end, start, "range_result_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let element_ty = self.module.lower_basic_type(element)?;
        let range_ptr = unsafe {
            self.builder
                .build_in_bounds_gep(element_ty, ptr, &[start], "range_result_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let slice_ty = self.module.lower_basic_type(ty)?.into_struct_type();
        let mut value = slice_ty.get_undef();
        value = self
            .builder
            .build_insert_value(value, range_len, 0, "range_insert_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        value = self
            .builder
            .build_insert_value(value, range_ptr, 1, "range_insert_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        Ok(value.into())
    }

    fn lower_cast(
        &mut self,
        kind: CastKind,
        target_ty: &Type,
        actual_ty: &Type,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match kind {
            CastKind::Int => return self.lower_int_cast(target_ty, actual_ty, value),
            CastKind::Truncate => return self.lower_truncate(target_ty, actual_ty, value),
            CastKind::Ptr => {}
        }
        match (target_ty, actual_ty) {
            (target, actual) if target == actual => {
                self.lower_operand_with_type(value, Some(actual))
            }
            (
                Type::UnknownArray {
                    element: target_element,
                    zero_terminated: target_zero_terminated,
                    mutable: target_mutable,
                    gc_managed: target_gc_managed,
                    allocator: target_allocator,
                },
                Type::Slice {
                    element: actual_element,
                    zero_terminated: actual_zero_terminated,
                    mutable: actual_mutable,
                    gc_managed: actual_gc_managed,
                    allocator: actual_allocator,
                },
            ) if target_zero_terminated == actual_zero_terminated
                && (!*target_mutable || *actual_mutable)
                && target_gc_managed == actual_gc_managed
                && target_allocator
                    .is_none_or(|allocator| Some(allocator) == *actual_allocator)
                && target_element == actual_element =>
            {
                let slice = self
                    .lower_operand_with_type(value, Some(actual_ty))?
                    .into_struct_value();
                Ok(self
                    .builder
                    .build_extract_value(slice, 1, "as_unknown_array")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?)
            }
            (Type::Pointer { .. }, Type::Pointer { .. })
            | (Type::Slice { .. }, Type::Slice { .. })
            | (Type::UnknownArray { .. }, Type::UnknownArray { .. }) => {
                self.lower_operand_with_type(value, Some(actual_ty))
            }
            _ => Err(BackendError::InvalidMir(format!(
                "LLVM @ptrCast conversion from `{}` to `{}` is not implemented",
                display_type(actual_ty),
                display_type(target_ty)
            ))),
        }
    }

    fn lower_int_cast(
        &mut self,
        target_ty: &Type,
        actual_ty: &Type,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let target_int_ty = self.module.integer_type_for(target_ty)?;
        let target_bits = self.module.bit_width(target_ty)?;
        let actual_bits = self.module.bit_width(actual_ty)?;
        let target_signed = self.module.is_signed_int(target_ty);
        let actual_signed = self.module.is_signed_int(actual_ty);
        let value = self
            .lower_operand_with_type(value, Some(actual_ty))?
            .into_int_value();

        if actual_signed && !target_signed {
            let zero = value.get_type().const_zero();
            let negative = self
                .builder
                .build_int_compare(IntPredicate::SLT, value, zero, "intcast_negative")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.build_checked_trap(negative, "@intCast value out of range")?;
        }

        if target_bits < actual_bits {
            let casted = self
                .builder
                .build_int_cast(value, target_int_ty, "intcast_narrow")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let actual_int_ty = self.module.integer_type_for(actual_ty)?;
            let roundtrip = if target_signed {
                self.builder
                    .build_int_s_extend(casted, actual_int_ty, "intcast_roundtrip")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
            } else {
                self.builder
                    .build_int_z_extend(casted, actual_int_ty, "intcast_roundtrip")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
            };
            let changed = self
                .builder
                .build_int_compare(IntPredicate::NE, value, roundtrip, "intcast_changed")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.build_checked_trap(changed, "@intCast value out of range")?;
            return Ok(casted.into());
        }

        if target_bits == actual_bits && !actual_signed && target_signed {
            let max = (1_u64 << (target_bits - 1)) - 1;
            let max = value.get_type().const_int(max, false);
            let too_large = self
                .builder
                .build_int_compare(IntPredicate::UGT, value, max, "intcast_too_large")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.build_checked_trap(too_large, "@intCast value out of range")?;
        }

        let casted = if target_bits > actual_bits {
            if actual_signed {
                self.builder
                    .build_int_s_extend(value, target_int_ty, "intcast_extend")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
            } else {
                self.builder
                    .build_int_z_extend(value, target_int_ty, "intcast_extend")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
            }
        } else {
            self.builder
                .build_int_cast(value, target_int_ty, "intcast")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        Ok(casted.into())
    }

    fn lower_truncate(
        &mut self,
        target_ty: &Type,
        actual_ty: &Type,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let target_int_ty = self.module.integer_type_for(target_ty)?;
        let value = self
            .lower_operand_with_type(value, Some(actual_ty))?
            .into_int_value();
        Ok(self
            .builder
            .build_int_cast(value, target_int_ty, "truncate")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into())
    }

    fn lower_checked_arithmetic(
        &mut self,
        ty: &Type,
        op: BinaryOp,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let intrinsic = self.module.get_or_declare_overflow_intrinsic(ty, op)?;
        let call = self
            .builder
            .build_call(intrinsic, &[lhs.into(), rhs.into()], "checked")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let result = call
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| BackendError::InvalidMir("overflow intrinsic returned no value".into()))?
            .into_struct_value();
        let value = self
            .builder
            .build_extract_value(result, 0, "value")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let overflow = self
            .builder
            .build_extract_value(result, 1, "overflow")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        self.build_checked_trap(overflow, &format!("checked overflow in `{}`", op_name(op)))?;
        Ok(value.into())
    }

    fn lower_checked_division(
        &mut self,
        ty: &Type,
        op: BinaryOp,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let int_ty = self.module.integer_type_for(ty)?;
        let is_zero = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::EQ,
                rhs,
                int_ty.const_zero(),
                "is_zero",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(is_zero, &format!("divide by zero in `{}`", op_name(op)))?;

        if self.module.is_signed_int(ty) {
            let min_value = int_ty.const_int(1_u64 << (self.module.bit_width(ty)? - 1), false);
            let neg_one = int_ty.const_all_ones();
            let lhs_is_min = self
                .builder
                .build_int_compare(inkwell::IntPredicate::EQ, lhs, min_value, "lhs_is_min")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let rhs_is_neg_one = self
                .builder
                .build_int_compare(inkwell::IntPredicate::EQ, rhs, neg_one, "rhs_is_neg_one")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let overflow = self
                .builder
                .build_and(lhs_is_min, rhs_is_neg_one, "div_overflow")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.build_checked_trap(
                overflow,
                &format!("checked arithmetic overflow in `{}`", op_name(op)),
            )?;
        }

        let value = match op {
            BinaryOp::Div => {
                if self.module.is_signed_int(ty) {
                    self.builder
                        .build_int_signed_div(lhs, rhs, "sdiv")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                } else {
                    self.builder
                        .build_int_unsigned_div(lhs, rhs, "udiv")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                }
            }
            BinaryOp::Rem => {
                if self.module.is_signed_int(ty) {
                    self.builder
                        .build_int_signed_rem(lhs, rhs, "srem")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                } else {
                    self.builder
                        .build_int_unsigned_rem(lhs, rhs, "urem")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                }
            }
            other => {
                return Err(BackendError::InvalidMir(format!(
                    "non-division op `{}` reached division lowering",
                    op_name(other)
                )));
            }
        };
        Ok(value.into())
    }

    fn lower_wrapping_shift(
        &mut self,
        ty: &Type,
        left: bool,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let width = self.module.bit_width(ty)?;
        let shift_ty = lhs.get_type();
        let mask = shift_ty.const_int(u64::from(width - 1), false);
        let rhs = if rhs.get_type() == shift_ty {
            rhs
        } else {
            self.builder
                .build_int_z_extend(rhs, shift_ty, "shift_zext")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let rhs = self
            .builder
            .build_and(rhs, mask, "shift_masked")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let value = if left {
            self.builder
                .build_left_shift(lhs, rhs, "shl")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        } else if self.module.is_signed_int(ty) {
            self.builder
                .build_right_shift(lhs, rhs, true, "ashr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        } else {
            self.builder
                .build_right_shift(lhs, rhs, false, "lshr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        Ok(value.into())
    }

    fn lower_rotate(
        &mut self,
        ty: &Type,
        left: bool,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let width = self.module.bit_width(ty)?;
        let int_ty = lhs.get_type();
        let mask = int_ty.const_int(u64::from(width - 1), false);
        let rhs = if rhs.get_type() == int_ty {
            rhs
        } else {
            self.builder
                .build_int_z_extend(rhs, int_ty, "rot_zext")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let amount = self
            .builder
            .build_and(rhs, mask, "rot_masked")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let inv = self
            .builder
            .build_int_sub(int_ty.const_int(u64::from(width), false), amount, "rot_inv")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let (a, b) = if left { (amount, inv) } else { (inv, amount) };
        let lhs_a = self
            .builder
            .build_left_shift(lhs, a, "rot_a")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let lhs_b = self
            .builder
            .build_right_shift(lhs, b, false, "rot_b")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_or(lhs_a, lhs_b, "rot")
            .map_err(|error| BackendError::Llvm(error.to_string()))
            .map(Into::into)
    }

    fn build_checked_trap(
        &mut self,
        condition: IntValue<'ctx>,
        _message: &str,
    ) -> Result<(), BackendError> {
        let trap_block = self
            .module
            .context
            .append_basic_block(self.llvm_function, "checked_trap");
        let continue_block = self
            .module
            .context
            .append_basic_block(self.llvm_function, "checked_continue");
        self.builder
            .build_conditional_branch(condition, trap_block, continue_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder.position_at_end(trap_block);
        let trap = self.module.get_or_declare_trap();
        self.builder
            .build_call(trap, &[], "trap")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_unreachable()
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder.position_at_end(continue_block);
        Ok(())
    }

    fn lower_operand(&mut self, operand: &Operand) -> Result<BasicValueEnum<'ctx>, BackendError> {
        self.lower_operand_with_type(operand, None)
    }

    fn lower_operand_with_type(
        &mut self,
        operand: &Operand,
        expected_ty: Option<&Type>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match operand {
            Operand::Const(constant) => self.lower_constant(constant, expected_ty),
            Operand::Copy(place) => {
                let ptr = self.lower_place_ptr(place)?;
                let actual_ty = self.place_type(place)?;
                let value = self
                    .builder
                    .build_load(self.module.lower_basic_type(&actual_ty)?, ptr, "load")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                self.coerce_loaded_value(value, &actual_ty, expected_ty)
            }
        }
    }

    fn lower_operand_with_llvm_type(
        &mut self,
        operand: &Operand,
        expected_ty: BasicTypeEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let value = match operand {
            Operand::Const(constant) => {
                self.lower_constant_with_llvm_type(constant, expected_ty)?
            }
            _ => self.lower_operand(operand)?,
        };
        self.coerce_value_to_llvm_type(value, expected_ty)
    }

    fn lower_extern_split_arg(
        &mut self,
        operand: &Operand,
        operand_ty: &Type,
        coercion_ty: StructType<'ctx>,
        field_types: &[BasicTypeEnum<'ctx>],
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if let Some(packed) =
            self.try_lower_homogeneous_f32_split_arg(operand, operand_ty, coercion_ty, field_types)?
        {
            return Ok(BasicValueEnum::from(packed));
        }

        self.lower_operand_with_llvm_type(operand, coercion_ty.into())
    }

    fn try_lower_homogeneous_f32_split_arg(
        &mut self,
        operand: &Operand,
        operand_ty: &Type,
        coercion_ty: StructType<'ctx>,
        field_types: &[BasicTypeEnum<'ctx>],
    ) -> Result<Option<StructValue<'ctx>>, BackendError> {
        let Type::Aggregate(aggregate) = operand_ty else {
            return Ok(None);
        };
        let shape = mir_struct_shape(self.module.mir, aggregate).ok_or_else(|| {
            BackendError::InvalidMir(format!("missing MIR struct shape for `{}`", aggregate.name))
        })?;
        if !shape
            .field_types
            .iter()
            .all(|field| matches!(field, Type::F32))
        {
            return Ok(None);
        }
        if shape.field_types.len() != field_types.len() * 2 {
            return Ok(None);
        }
        if !field_types
            .iter()
            .all(|field_ty| *field_ty == self.context().f32_type().vec_type(2).into())
        {
            return Ok(None);
        }

        let aggregate_value = self.lower_operand(operand)?.into_struct_value();
        let mut packed_value = coercion_ty.get_undef();
        let lane_index_ty = self.context().i32_type();

        for (pair_index, field_ty) in field_types.iter().enumerate() {
            let vector_ty = field_ty.into_vector_type();
            let base_index = pair_index * 2;
            let first_lane = self
                .builder
                .build_extract_value(aggregate_value, base_index as u32, "abi_f32_lane0")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_float_value();
            let second_lane = self
                .builder
                .build_extract_value(aggregate_value, (base_index + 1) as u32, "abi_f32_lane1")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_float_value();

            let vector_value = self
                .builder
                .build_insert_element(
                    vector_ty.get_undef(),
                    first_lane,
                    lane_index_ty.const_int(0, false),
                    "abi_f32_pair0",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let vector_value = self
                .builder
                .build_insert_element(
                    vector_value,
                    second_lane,
                    lane_index_ty.const_int(1, false),
                    "abi_f32_pair1",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;

            packed_value = self
                .builder
                .build_insert_value(
                    packed_value,
                    vector_value,
                    pair_index as u32,
                    "abi_f32_split_pack",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_struct_value();
        }

        Ok(Some(packed_value))
    }

    fn coerce_value_to_llvm_type(
        &mut self,
        value: BasicValueEnum<'ctx>,
        expected_ty: BasicTypeEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let actual_ty = value.get_type();
        if actual_ty == expected_ty {
            return Ok(value);
        }
        if actual_ty.is_int_type() && expected_ty.is_int_type() {
            let cast = self
                .builder
                .build_int_cast(
                    value.into_int_value(),
                    expected_ty.into_int_type(),
                    "abi_int_cast",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            return Ok(cast.into());
        }
        self.reinterpret_value_to_llvm_type(value, expected_ty)
    }

    fn reinterpret_value_to_llvm_type(
        &mut self,
        value: BasicValueEnum<'ctx>,
        expected_ty: BasicTypeEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let actual_ty = value.get_type();
        let actual_size = self
            .module
            .target_data
            .get_store_size(&actual_ty.as_any_type_enum());
        let expected_size = self
            .module
            .target_data
            .get_store_size(&expected_ty.as_any_type_enum());
        if actual_size != expected_size {
            return Err(BackendError::InvalidMir(format!(
                "cannot reinterpret LLVM value from `{}` ({} bytes) to `{}` ({} bytes)",
                actual_ty.print_to_string().to_string(),
                actual_size,
                expected_ty.print_to_string().to_string(),
                expected_size
            )));
        }

        let slot = self
            .builder
            .build_alloca(expected_ty, "abi_coerce_slot")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_store(slot, value)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_load(expected_ty, slot, "abi_coerce_load")
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }

    fn lower_constant(
        &self,
        constant: &Constant,
        expected_ty: Option<&Type>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match constant {
            Constant::Int(value) => {
                let int_ty = match expected_ty {
                    Some(ty) => self.module.integer_type_for(ty)?,
                    None => self.context().i64_type(),
                };
                Ok(int_ty.const_int(*value as u64, true).into())
            }
            Constant::F32(value) => Ok(self
                .context()
                .f32_type()
                .const_float(f64::from(f32::from_bits(*value)))
                .into()),
            Constant::F64(value) => Ok(self
                .context()
                .f64_type()
                .const_float(f64::from_bits(*value))
                .into()),
            Constant::Bool(value) => Ok(self
                .context()
                .bool_type()
                .const_int(u64::from(*value), false)
                .into()),
            Constant::String(value) => {
                let bytes = value.as_bytes();
                let array = self.context().const_string(bytes, true);
                let global = self
                    .module
                    .module
                    .add_global(array.get_type(), None, "str_literal");
                global.set_initializer(&array);
                global.set_constant(true);
                let len = self
                    .context()
                    .i64_type()
                    .const_int(bytes.len() as u64, false);
                let ptr = self
                    .builder
                    .build_pointer_cast(
                        global.as_pointer_value(),
                        self.context().ptr_type(AddressSpace::default()),
                        "str_ptr",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                let string_ty = self
                    .module
                    .lower_basic_type(&Type::String)?
                    .into_struct_type();
                let mut aggregate = string_ty.get_undef();
                aggregate = self
                    .builder
                    .build_insert_value(aggregate, len, 0, "str_len")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                aggregate = self
                    .builder
                    .build_insert_value(aggregate, ptr, 1, "str_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                Ok(aggregate.into())
            }
            Constant::Allocator(kind) => {
                let allocator_ty = self.module.allocator_struct_type();
                let mut aggregate = allocator_ty.get_undef();
                aggregate = self
                    .builder
                    .build_insert_value(
                        aggregate,
                        self.context()
                            .i8_type()
                            .const_int(allocator_tag(*kind), false),
                        0,
                        "alloc_kind",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                aggregate = self
                    .builder
                    .build_insert_value(
                        aggregate,
                        self.context()
                            .ptr_type(AddressSpace::default())
                            .const_zero(),
                        1,
                        "alloc_state",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                Ok(aggregate.into())
            }
            Constant::Null(ty) => {
                let value_ty = self.module.lower_basic_type(ty)?;
                match value_ty {
                    BasicTypeEnum::PointerType(ptr_ty) => Ok(ptr_ty.const_zero().into()),
                    other => Err(BackendError::InvalidMir(format!(
                        "@null lowered with non-pointer LLVM type `{}`",
                        other.print_to_string()
                    ))),
                }
            }
            Constant::ProcRef { symbol, .. } => {
                let function = self
                    .module
                    .function_values
                    .get(symbol)
                    .copied()
                    .ok_or_else(|| {
                        BackendError::InvalidMir(format!(
                            "missing declared proc reference `{symbol}`"
                        ))
                    })?;
                Ok(function.as_global_value().as_pointer_value().into())
            }
        }
    }

    fn lower_constant_with_llvm_type(
        &self,
        constant: &Constant,
        expected_ty: BasicTypeEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match constant {
            Constant::Int(value) => match expected_ty {
                BasicTypeEnum::IntType(int_ty) => Ok(int_ty.const_int(*value as u64, true).into()),
                other => Err(BackendError::InvalidMir(format!(
                    "integer constant lowered with non-integer LLVM type `{}`",
                    other.print_to_string()
                ))),
            },
            Constant::F32(value) => match expected_ty {
                BasicTypeEnum::FloatType(float_ty) => Ok(float_ty
                    .const_float(f64::from(f32::from_bits(*value)))
                    .into()),
                other => Err(BackendError::InvalidMir(format!(
                    "f32 constant lowered with non-float LLVM type `{}`",
                    other.print_to_string()
                ))),
            },
            Constant::F64(value) => match expected_ty {
                BasicTypeEnum::FloatType(float_ty) => {
                    Ok(float_ty.const_float(f64::from_bits(*value)).into())
                }
                other => Err(BackendError::InvalidMir(format!(
                    "f64 constant lowered with non-float LLVM type `{}`",
                    other.print_to_string()
                ))),
            },
            Constant::Bool(value) => match expected_ty {
                BasicTypeEnum::IntType(int_ty) => {
                    Ok(int_ty.const_int(u64::from(*value), false).into())
                }
                other => Err(BackendError::InvalidMir(format!(
                    "bool constant lowered with non-integer LLVM type `{}`",
                    other.print_to_string()
                ))),
            },
            Constant::String(_) => self.lower_constant(constant, Some(&Type::String)),
            Constant::Allocator(_) => self.lower_constant(constant, Some(&Type::Allocator)),
            Constant::Null(_) => self.lower_constant(constant, None),
            Constant::ProcRef { .. } => self.lower_constant(constant, None),
        }
    }

    fn coerce_loaded_value(
        &self,
        value: BasicValueEnum<'ctx>,
        actual_ty: &Type,
        expected_ty: Option<&Type>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let Some(expected_ty) = expected_ty else {
            return Ok(value);
        };
        if actual_ty == expected_ty {
            return Ok(value);
        }
        if matches!(
            (actual_ty, expected_ty),
            (
                Type::Pointer {
                    pointee: actual_pointee,
                    mutable: true,
                    gc_managed: actual_gc_managed,
                    allocator: actual_allocator,
                },
                Type::Pointer {
                    pointee: expected_pointee,
                    mutable: false,
                    gc_managed: expected_gc_managed,
                    allocator: expected_allocator,
                },
            ) if actual_pointee == expected_pointee
                && actual_gc_managed == expected_gc_managed
                && actual_allocator == expected_allocator
        ) {
            return Ok(value);
        }
        if matches!(
            (actual_ty, expected_ty),
            (
                Type::Slice {
                    element: actual_element,
                    zero_terminated: actual_zero_terminated,
                    mutable: true,
                    gc_managed: actual_gc_managed,
                    allocator: actual_allocator,
                },
                Type::Slice {
                    element: expected_element,
                    zero_terminated: expected_zero_terminated,
                    mutable: false,
                    gc_managed: expected_gc_managed,
                    allocator: expected_allocator,
                },
            ) if actual_element == expected_element
                && actual_zero_terminated == expected_zero_terminated
                && actual_gc_managed == expected_gc_managed
                && actual_allocator == expected_allocator
        ) {
            return Ok(value);
        }
        if matches!(
            (actual_ty, expected_ty),
            (
                Type::Slice {
                    element: actual_element,
                    zero_terminated: actual_zero_terminated,
                    mutable: actual_mutable,
                    gc_managed: actual_gc_managed,
                    ..
                },
                Type::Slice {
                    element: expected_element,
                    zero_terminated: expected_zero_terminated,
                    mutable: expected_mutable,
                    gc_managed: expected_gc_managed,
                    allocator: None,
                },
            ) if actual_element == expected_element
                && actual_zero_terminated == expected_zero_terminated
                && actual_mutable == expected_mutable
                && actual_gc_managed == expected_gc_managed
        ) {
            return Ok(value);
        }
        if matches!(actual_ty, Type::ConstInt)
            && matches!(
                expected_ty,
                Type::I8
                    | Type::I16
                    | Type::I32
                    | Type::I64
                    | Type::U8
                    | Type::U16
                    | Type::U32
                    | Type::U64
            )
        {
            let target_ty = self.module.integer_type_for(expected_ty)?;
            let value = self
                .builder
                .build_int_cast(value.into_int_value(), target_ty, "constint_cast")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            return Ok(value.into());
        }
        if matches!(
            actual_ty,
            Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
        ) && matches!(
            expected_ty,
            Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
        ) {
            let target_ty = self.module.integer_type_for(expected_ty)?;
            let value = self
                .builder
                .build_int_cast(value.into_int_value(), target_ty, "int_cast")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            return Ok(value.into());
        }
        Err(BackendError::InvalidMir(format!(
            "LLVM operand coercion from `{}` to `{}` is not implemented",
            display_type(actual_ty),
            display_type(expected_ty)
        )))
    }

    fn lower_place_ptr(&mut self, place: &Place) -> Result<PointerValue<'ctx>, BackendError> {
        let mut ptr = *self.locals.get(place.local.0 as usize).ok_or_else(|| {
            BackendError::InvalidMir(format!("invalid local id `{}`", place.local.0))
        })?;
        let mut current_ty = self
            .function
            .locals
            .get(place.local.0 as usize)
            .map(|local| local.ty.clone())
            .ok_or_else(|| {
                BackendError::InvalidMir(format!("missing local type for `{}`", place.local.0))
            })?;

        for projection in &place.projections {
            match projection {
                Projection::Deref => {
                    let Type::Pointer { pointee, .. } = &current_ty else {
                        return Err(BackendError::InvalidMir(
                            "deref projection requires a pointer-typed place".to_string(),
                        ));
                    };
                    ptr = self
                        .builder
                        .build_load(
                            self.module
                                .lower_basic_type(&current_ty)?
                                .into_pointer_type(),
                            ptr,
                            "deref_ptr",
                        )
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                        .into_pointer_value();
                    current_ty = pointee.as_ref().clone();
                }
                Projection::Index(index) => match &current_ty {
                    Type::Slice { element, .. } => {
                        let slice_ty = self
                            .module
                            .lower_basic_type(&current_ty)?
                            .into_struct_type();
                        let slice = self
                            .builder
                            .build_load(slice_ty, ptr, "slice_value")
                            .map_err(|error| BackendError::Llvm(error.to_string()))?
                            .into_struct_value();
                        let len = self
                            .builder
                            .build_extract_value(slice, 0, "slice_len")
                            .map_err(|error| BackendError::Llvm(error.to_string()))?
                            .into_int_value();
                        let index = self.lower_place_index_value(index)?;
                        let out_of_bounds = self
                            .builder
                            .build_int_compare(IntPredicate::UGE, index, len, "slice_oob")
                            .map_err(|error| BackendError::Llvm(error.to_string()))?;
                        self.build_checked_trap(out_of_bounds, "slice index out of bounds")?;
                        let data_ptr = self
                            .builder
                            .build_extract_value(slice, 1, "slice_ptr")
                            .map_err(|error| BackendError::Llvm(error.to_string()))?
                            .into_pointer_value();
                        let element_ty = self.module.lower_basic_type(element)?;
                        ptr = unsafe {
                            self.builder
                                .build_in_bounds_gep(
                                    element_ty,
                                    data_ptr,
                                    &[index],
                                    "slice_index_ptr",
                                )
                                .map_err(|error| BackendError::Llvm(error.to_string()))?
                        };
                        current_ty = element.as_ref().clone();
                    }
                    Type::UnknownArray { element, .. } => {
                        let array_ptr_ty = self
                            .module
                            .lower_basic_type(&current_ty)?
                            .into_pointer_type();
                        let data_ptr = self
                            .builder
                            .build_load(array_ptr_ty, ptr, "unknown_array_ptr")
                            .map_err(|error| BackendError::Llvm(error.to_string()))?
                            .into_pointer_value();
                        let index = self.lower_place_index_value(index)?;
                        let element_ty = self.module.lower_basic_type(element)?;
                        ptr = unsafe {
                            self.builder
                                .build_in_bounds_gep(
                                    element_ty,
                                    data_ptr,
                                    &[index],
                                    "unknown_array_index_ptr",
                                )
                                .map_err(|error| BackendError::Llvm(error.to_string()))?
                        };
                        current_ty = element.as_ref().clone();
                    }
                    Type::FixedArray { element, len } => {
                        let index = self.lower_place_index_value(index)?;
                        let len_value = self.module.context.i64_type().const_int(*len, false);
                        let out_of_bounds = self
                            .builder
                            .build_int_compare(IntPredicate::UGE, index, len_value, "array_oob")
                            .map_err(|error| BackendError::Llvm(error.to_string()))?;
                        self.build_checked_trap(out_of_bounds, "fixed array index out of bounds")?;
                        let array_ty = self.module.lower_basic_type(&current_ty)?;
                        ptr = unsafe {
                            self.builder
                                .build_in_bounds_gep(
                                    array_ty,
                                    ptr,
                                    &[self.context().i64_type().const_zero(), index],
                                    "array_index_ptr",
                                )
                                .map_err(|error| BackendError::Llvm(error.to_string()))?
                        };
                        current_ty = element.as_ref().clone();
                    }
                    _ => {
                        return Err(BackendError::InvalidMir(
                                "index projection requires a slice, fixed array, or unknown-length array place"
                                    .to_string(),
                            ));
                    }
                },
                Projection::Field(index) => {
                    let aggregate_ty = self.module.lower_basic_type(&current_ty)?;
                    let struct_ty = aggregate_ty.into_struct_type();
                    ptr = self
                        .builder
                        .build_struct_gep(struct_ty, ptr, *index, "field_ptr")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    current_ty = projected_field_type(&current_ty, *index, self.module.mir)?;
                }
            }
        }
        Ok(ptr)
    }

    fn place_type(&self, place: &Place) -> Result<Type, BackendError> {
        let mut current_ty = self
            .function
            .locals
            .get(place.local.0 as usize)
            .map(|local| local.ty.clone())
            .ok_or_else(|| {
                BackendError::InvalidMir(format!("missing local type for `{}`", place.local.0))
            })?;
        for projection in &place.projections {
            match projection {
                Projection::Deref => match current_ty {
                    Type::Pointer { pointee, .. } => current_ty = pointee.as_ref().clone(),
                    _ => {
                        return Err(BackendError::InvalidMir(
                            "deref projection requires a pointer-typed place".to_string(),
                        ));
                    }
                },
                Projection::Index(_) => match current_ty {
                    Type::Slice { element, .. }
                    | Type::UnknownArray { element, .. }
                    | Type::FixedArray { element, .. } => current_ty = element.as_ref().clone(),
                    _ => {
                        return Err(BackendError::InvalidMir(
                            "index projection requires a slice, fixed array, or unknown-length array place"
                                .to_string(),
                        ));
                    }
                },
                Projection::Field(index) => {
                    current_ty = projected_field_type(&current_ty, *index, self.module.mir)?;
                }
            }
        }
        Ok(current_ty)
    }

    fn block(&self, id: BasicBlockId) -> Result<BasicBlock<'ctx>, BackendError> {
        self.blocks.get(id.0 as usize).copied().ok_or_else(|| {
            BackendError::InvalidMir(format!("missing LLVM basic block for MIR block `{}`", id.0))
        })
    }

    fn context(&self) -> &'ctx Context {
        self.module.context
    }

    fn lower_place_index_value(
        &mut self,
        index: &PlaceIndex,
    ) -> Result<IntValue<'ctx>, BackendError> {
        match index {
            PlaceIndex::Const(value) => Ok(self
                .lower_operand_with_type(&Operand::Const(Constant::Int(*value)), Some(&Type::U64))?
                .into_int_value()),
            PlaceIndex::Local(local) => Ok(self
                .lower_operand_with_type(
                    &Operand::Copy(Place {
                        local: *local,
                        projections: Vec::new(),
                    }),
                    Some(&Type::U64),
                )?
                .into_int_value()),
        }
    }

    fn assert_allocator_matches(
        &mut self,
        allocator_value: &Operand,
        expected: AllocatorKind,
    ) -> Result<StructValue<'ctx>, BackendError> {
        let allocator = self
            .lower_operand_with_type(allocator_value, Some(&Type::Allocator))?
            .into_struct_value();
        let kind = self
            .builder
            .build_extract_value(allocator, 0, "allocator_kind")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let expected = self
            .context()
            .i8_type()
            .const_int(allocator_tag(expected), false);
        let mismatch = self
            .builder
            .build_int_compare(IntPredicate::NE, kind, expected, "allocator_kind_mismatch")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(mismatch, "allocator kind mismatch")?;
        Ok(allocator)
    }

    fn lower_gc_allocator_state(
        &mut self,
        allocator_value: &Operand,
        expected: AllocatorKind,
    ) -> Result<PointerValue<'ctx>, BackendError> {
        let allocator = self.assert_allocator_matches(allocator_value, expected)?;
        let state = self
            .builder
            .build_extract_value(allocator, 1, "allocator_state")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        Ok(state)
    }
}

fn op_name(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Rem => "%",
        BinaryOp::FloatAdd => "+.",
        BinaryOp::FloatSub => "-.",
        BinaryOp::FloatMul => "*.",
        BinaryOp::FloatDiv => "/.",
        BinaryOp::FloatRem => "%.",
        BinaryOp::AddWrap => "+%",
        BinaryOp::SubWrap => "-%",
        BinaryOp::MulWrap => "*%",
        BinaryOp::BitAnd => "bAnd",
        BinaryOp::BitOr => "bOr",
        BinaryOp::BitXor => "bXor",
        BinaryOp::BitShl => "bShl",
        BinaryOp::BitShr => "bShr",
        BinaryOp::BitRotL => "bRotL",
        BinaryOp::BitRotR => "bRotR",
    }
}

fn operand_type(
    function: &MirFunction,
    operand: &Operand,
    mir: &MirModule,
) -> Result<Type, BackendError> {
    match operand {
        Operand::Const(Constant::Int(_)) => Ok(Type::ConstInt),
        Operand::Const(Constant::F32(_)) => Ok(Type::F32),
        Operand::Const(Constant::F64(_)) => Ok(Type::F64),
        Operand::Const(Constant::Bool(_)) => Ok(Type::Bool),
        Operand::Const(Constant::String(_)) => Ok(Type::String),
        Operand::Const(Constant::Allocator(_)) => Ok(Type::Allocator),
        Operand::Const(Constant::Null(ty)) => Ok(ty.clone()),
        Operand::Const(Constant::ProcRef { ty, .. }) => Ok(ty.clone()),
        Operand::Copy(place) => mir_place_type(function, place, mir),
    }
}

fn mir_place_type(
    function: &MirFunction,
    place: &Place,
    mir: &MirModule,
) -> Result<Type, BackendError> {
    let mut current_ty = function
        .locals
        .get(place.local.0 as usize)
        .map(|local| local.ty.clone())
        .ok_or_else(|| {
            BackendError::InvalidMir(format!("missing local type for `{}`", place.local.0))
        })?;
    for projection in &place.projections {
        match projection {
            Projection::Deref => match current_ty {
                Type::Pointer { pointee, .. } => current_ty = pointee.as_ref().clone(),
                _ => {
                    return Err(BackendError::InvalidMir(
                        "deref projection requires a pointer-typed place".to_string(),
                    ));
                }
            },
            Projection::Index(_) => match current_ty {
                Type::Slice { element, .. }
                | Type::UnknownArray { element, .. }
                | Type::FixedArray { element, .. } => current_ty = element.as_ref().clone(),
                _ => {
                    return Err(BackendError::InvalidMir(
                        "index projection requires an indexable place".to_string(),
                    ));
                }
            },
            Projection::Field(index) => {
                current_ty = projected_field_type(&current_ty, *index, mir)?;
            }
        }
    }
    Ok(current_ty)
}

fn display_type(ty: &Type) -> &'static str {
    match ty {
        Type::Type => "type",
        Type::Allocator => "Allocator",
        Type::Gc => "GC",
        Type::Abi => "Abi",
        Type::Target => "Target",
        Type::TargetKind => "TargetKind",
        Type::TargetArch => "TargetArch",
        Type::TargetOs => "TargetOs",
        Type::Link => "Link",
        Type::LinkSet => "LinkSet",
        Type::Bool => "bool",
        Type::I8 => "i8",
        Type::I16 => "i16",
        Type::I32 => "i32",
        Type::I64 => "i64",
        Type::U8 => "u8",
        Type::U16 => "u16",
        Type::U32 => "u32",
        Type::U64 => "u64",
        Type::F32 => "f32",
        Type::F64 => "f64",
        Type::String => "string",
        Type::Slice { .. } => "slice",
        Type::UnknownArray { .. } => "unknown-length array",
        Type::FixedArray { .. } => "fixed array",
        Type::Option(_) => "option",
        Type::ErrorUnion { .. } => "error union",
        Type::Pointer { .. } => "pointer",
        Type::Proc { .. } => "proc",
        Type::Aggregate(_) => "struct",
        Type::Module(_) => "module",
        Type::ConstInt => "untyped int",
        Type::ConstFloat => "untyped float",
        Type::Unit => "unit",
        Type::Unknown => "_",
    }
}

fn projected_field_type(ty: &Type, index: u32, mir: &MirModule) -> Result<Type, BackendError> {
    match ty {
        Type::Aggregate(aggregate) => {
            let shape = mir_struct_shape(mir, aggregate).ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "missing MIR struct shape for `{}`",
                    aggregate.name
                ))
            })?;
            shape
                .field_types
                .get(index as usize)
                .cloned()
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "field index {} out of bounds for `{}`",
                        index, aggregate.name
                    ))
                })
        }
        Type::Slice {
            element,
            zero_terminated: _,
            gc_managed,
            allocator,
            mutable,
        } => match index {
            0 => Ok(Type::U64),
            1 => Ok(Type::UnknownArray {
                element: element.clone(),
                zero_terminated: false,
                mutable: *mutable,
                gc_managed: *gc_managed,
                allocator: *allocator,
            }),
            other => Err(BackendError::InvalidMir(format!(
                "slice field index {other} out of bounds"
            ))),
        },
        Type::Option(inner) => match index {
            0 => Ok(Type::Bool),
            1 => Ok(inner.as_ref().clone()),
            other => Err(BackendError::InvalidMir(format!(
                "option field index {other} out of bounds"
            ))),
        },
        Type::ErrorUnion { error, payload } => match index {
            0 => Ok(Type::Bool),
            1 => Ok(error.as_ref().clone()),
            2 => Ok(payload.as_ref().clone()),
            other => Err(BackendError::InvalidMir(format!(
                "error union field index {other} out of bounds"
            ))),
        },
        Type::String => match index {
            0 => Ok(Type::U64),
            1 => Ok(Type::UnknownArray {
                element: Arc::new(Type::U8),
                zero_terminated: false,
                mutable: false,
                gc_managed: false,
                allocator: None,
            }),
            other => Err(BackendError::InvalidMir(format!(
                "string field index {other} out of bounds"
            ))),
        },
        other => Err(BackendError::Unsupported(format!(
            "field projection on `{}` is not implemented for LLVM",
            display_type(other)
        ))),
    }
}

fn lower_variant_value<'ctx, 'mir, 'm>(
    lowerer: &mut FunctionLowerer<'ctx, '_, 'mir, 'm>,
    ty: &Type,
    variant_index: u32,
    payload: Option<&Operand>,
) -> Result<BasicValueEnum<'ctx>, BackendError> {
    match ty {
        Type::Aggregate(aggregate) => {
            let struct_ty = lowerer
                .module
                .struct_types
                .get(&aggregate_key(aggregate))
                .copied()
                .or_else(|| llvm_struct_type(&lowerer.module.struct_types, aggregate))
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "missing LLVM tag type for `{}`",
                        aggregate.name
                    ))
                })?;
            let shape = mir_struct_shape(lowerer.module.mir, aggregate).ok_or_else(|| {
                BackendError::InvalidMir(format!("missing MIR tag shape for `{}`", aggregate.name))
            })?;
            let payload_slot = 1 + (variant_index as usize);
            let payload_ty = shape.field_types.get(payload_slot).ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "tag payload slot {} out of bounds for `{}`",
                    payload_slot, aggregate.name
                ))
            })?;
            let discr_ty = shape.field_types.first().ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "tag discriminant missing for `{}`",
                    aggregate.name
                ))
            })?;
            let discr_int_ty = lowerer.module.lower_basic_type(discr_ty)?.into_int_type();
            let mut aggregate_value = struct_ty.const_zero();
            aggregate_value = lowerer
                .builder
                .build_insert_value(
                    aggregate_value,
                    discr_int_ty.const_int(u64::from(variant_index), false),
                    0,
                    "tag_index",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_struct_value();
            if let Some(payload) = payload {
                let payload = lowerer.lower_operand_with_type(payload, Some(payload_ty))?;
                aggregate_value = lowerer
                    .builder
                    .build_insert_value(
                        aggregate_value,
                        payload,
                        payload_slot as u32,
                        "tag_payload",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
            }
            Ok(aggregate_value.into())
        }
        Type::Option(inner) => {
            let option_ty = lowerer.module.lower_basic_type(ty)?.into_struct_type();
            let mut aggregate = option_ty.get_undef();
            aggregate = lowerer
                .builder
                .build_insert_value(
                    aggregate,
                    lowerer
                        .context()
                        .bool_type()
                        .const_int(u64::from(variant_index), false),
                    0,
                    "option_tag",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_struct_value();
            match (variant_index, payload) {
                (0, None) => Ok(aggregate.into()),
                (1, Some(payload)) => {
                    let payload = lowerer.lower_operand_with_type(payload, Some(inner))?;
                    aggregate = lowerer
                        .builder
                        .build_insert_value(aggregate, payload, 1, "option_payload")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                        .into_struct_value();
                    Ok(aggregate.into())
                }
                (0, Some(_)) => Err(BackendError::InvalidMir(
                    "none variant cannot carry a payload".to_string(),
                )),
                (1, None) => Err(BackendError::InvalidMir(
                    "some variant requires a payload".to_string(),
                )),
                _ => Err(BackendError::InvalidMir(
                    "option variant index out of bounds".to_string(),
                )),
            }
        }
        Type::ErrorUnion { error, payload: ok } => {
            let union_ty = lowerer.module.lower_basic_type(ty)?.into_struct_type();
            let mut aggregate = union_ty.get_undef();
            aggregate = lowerer
                .builder
                .build_insert_value(
                    aggregate,
                    lowerer
                        .context()
                        .bool_type()
                        .const_int(u64::from(variant_index), false),
                    0,
                    "error_union_tag",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_struct_value();
            match (variant_index, payload) {
                (0, Some(payload)) => {
                    let payload = lowerer.lower_operand_with_type(payload, Some(error))?;
                    aggregate = lowerer
                        .builder
                        .build_insert_value(aggregate, payload, 1, "error_union_err")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                        .into_struct_value();
                    Ok(aggregate.into())
                }
                (1, Some(payload)) => {
                    let payload = lowerer.lower_operand_with_type(payload, Some(ok))?;
                    aggregate = lowerer
                        .builder
                        .build_insert_value(aggregate, payload, 2, "error_union_ok")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                        .into_struct_value();
                    Ok(aggregate.into())
                }
                (1, None) if ok.as_ref() == &Type::Unit => Ok(aggregate.into()),
                (0 | 1, None) => Err(BackendError::InvalidMir(
                    "error union variant requires a payload".to_string(),
                )),
                _ => Err(BackendError::InvalidMir(
                    "error union variant index out of bounds".to_string(),
                )),
            }
        }
        _ => Err(BackendError::InvalidMir(format!(
            "variant rvalue requires a variant type, got `{}`",
            display_type(ty)
        ))),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use ysa_mir::{
        BasicBlock, BasicBlockId, CallAbi, Constant, Local, LocalId, MirAggregateKind, MirFunction,
        MirModule, MirStruct, Operand, Place, Projection, Rvalue, SourceInfo, Statement,
        Terminator, lower_to_mir,
    };
    use ysa_sema::{AggregateType, BinaryOp, DeclId, ModuleKey, Type, analyze};
    use ysa_syntax::parse;

    use super::{
        CodegenOptions, ExecutionPlan, LlvmCodeModel, LlvmRelocationModel, Target, emit_llvm_ir,
        emit_object,
    };

    fn aggregate(name: &str) -> Type {
        Type::Aggregate(AggregateType {
            decl_id: DeclId(1),
            module_key: Some(ysa_sema::ModuleKey::SourcePath("test.ysa".to_string())),
            name: name.to_string(),
        })
    }

    #[test]
    fn linux_targets_map_to_expected_llvm_triples() {
        assert_eq!(
            Target::LINUX_X86_64.llvm_triple(),
            "x86_64-unknown-linux-gnu"
        );
        assert_eq!(
            Target::LINUX_AARCH64.llvm_triple(),
            "aarch64-unknown-linux-gnu"
        );
    }

    #[test]
    fn linux_targets_use_64_bit_pointers() {
        assert_eq!(Target::LINUX_X86_64.pointer_size(), 8);
        assert_eq!(Target::LINUX_AARCH64.pointer_size(), 8);
    }

    #[test]
    fn arm64_execution_uses_qemu() {
        let plan = ExecutionPlan::for_binary(Target::LINUX_AARCH64, "demo");
        assert_eq!(plan.program, "qemu-aarch64");
        assert_eq!(plan.args, vec!["demo".to_string()]);
    }

    #[test]
    fn host_x86_64_execution_runs_binary_directly() {
        let plan = ExecutionPlan::for_binary(Target::LINUX_X86_64, "demo");
        assert_eq!(plan.program, "demo");
        assert!(plan.args.is_empty());
    }

    #[test]
    fn default_codegen_options_target_linux_x86_64() {
        let options = CodegenOptions::default();
        assert_eq!(options.target, Target::LINUX_X86_64);
        assert!(!options.emit_ir);
        assert!(!options.optimize);
        assert_eq!(options.llvm.cpu, "generic");
        assert!(options.llvm.features.is_empty());
        assert_eq!(options.llvm.reloc_model, LlvmRelocationModel::Default);
        assert_eq!(options.llvm.code_model, LlvmCodeModel::Default);
    }

    #[test]
    fn emits_llvm_ir_for_direct_call_and_checked_add() {
        let module = demo_module();
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("target triple = \"x86_64-unknown-linux-gnu\""));
        assert!(ir.contains("define i32 @\"demo.ysa::add_one\"(i32"));
        assert!(ir.contains("define i32 @\"demo.ysa::main\"()"));
        assert!(ir.contains("call { i32, i1 } @llvm.sadd.with.overflow.i32"));
        assert!(ir.contains("call i32 @\"demo.ysa::add_one\""));
    }

    #[test]
    fn emits_llvm_ir_for_gc_allocations_across_calls() {
        let source = r#"
            bump :: proc() i32 {
                @withGC()
                return 1
            }

            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                single :: gc.allocator().create(i32)
                single^ = 7
                extra :: bump()
                return single^ + extra
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).unwrap();
        let statepoint_count = ir.matches("llvm.experimental.gc.statepoint").count()
            + ir.matches("llvm.gc.statepoint").count();

        assert!(ir.contains("gc \"statepoint-example\""), "{ir}");
        assert!(ir.contains("addrspace(1)"), "{ir}");
        assert!(
            ir.contains("declare ptr @ysa_gc_alloc_raw(ptr, i64, i64, ptr, i64)"),
            "{ir}"
        );
        assert!(ir.contains("declare ptr @ysa_gc_runtime_create()"), "{ir}");
        assert!(
            ir.contains("declare void @ysa_gc_runtime_destroy(ptr)"),
            "{ir}"
        );
        assert!(
            ir.contains("declare void @ysa_gc_register_current_thread(ptr)"),
            "{ir}"
        );
        assert!(
            ir.contains("declare void @ysa_gc_unregister_current_thread(ptr)"),
            "{ir}"
        );
        assert!(
            ir.contains("call void @ysa_gc_register_current_thread(ptr %gc_runtime_create)"),
            "{ir}"
        );
        assert!(
            ir.contains("call void @ysa_gc_unregister_current_thread(ptr %gc_runtime_create)"),
            "{ir}"
        );
        assert!(
            ir.contains("gc.statepoint") || ir.contains("experimental.gc.statepoint"),
            "{ir}"
        );
        assert!(ir.contains("@\"<memory>::bump\""), "{ir}");
        assert!(
            ir.contains("llvm.experimental.gc.result.i32") || ir.contains("llvm.gc.result"),
            "{ir}"
        );
        assert!(statepoint_count >= 2, "{ir}");
        assert!(
            ir.contains("gc.relocate") || ir.contains("experimental.gc.relocate"),
            "{ir}"
        );
        assert!(ir.contains("ysa_gc_write_barrier"), "{ir}");
        assert!(
            !ir.contains("i64 2882400000, i32 0, ptr elementtype(i32 ()) @\"<memory>::bump\""),
            "{ir}"
        );
    }

    #[test]
    fn leaves_non_gc_calls_out_of_statepoint_rewrite() {
        let source = r#"
            bump :: proc() i32 {
                return 1
            }

            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                single :: gc.allocator().create(i32)
                single^ = 7
                extra :: bump()
                return single^ + extra
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).unwrap();

        assert!(ir.contains("\"gc-leaf-function\""), "{ir}");
        assert!(
            ir.contains("%call = call i32 @\"<memory>::bump\"()"),
            "{ir}"
        );
        assert!(
            ir.contains("call void @ysa_gc_register_current_thread(ptr %gc_runtime_create)"),
            "{ir}"
        );
        assert!(
            ir.contains("call void @ysa_gc_unregister_current_thread(ptr %gc_runtime_create)"),
            "{ir}"
        );
        assert!(!ir.contains("gc.result.i32"), "{ir}");
    }

    #[test]
    fn leaves_runtime_gc_thread_hooks_out_of_non_gc_modules() {
        let source = r#"
            bump :: proc() i32 {
                return 1
            }

            main :: proc() i32 {
                return bump()
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).unwrap();

        assert!(!ir.contains("ysa_gc_register_current_thread"), "{ir}");
        assert!(!ir.contains("ysa_gc_unregister_current_thread"), "{ir}");
        assert!(!ir.contains("gc \"statepoint-example\""), "{ir}");
    }

    #[test]
    fn emits_llvm_ir_for_gc_collect_calls() {
        let source = r#"
            main :: proc() u64 {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                live :: alloc.create(i32)
                dead :: alloc.create(i32)
                live^ = 7
                dead = live
                return gc.collect()
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).unwrap();

        assert!(ir.contains("declare i64 @ysa_gc_collect(ptr)"), "{ir}");
        assert!(ir.contains("@ysa_gc_collect"), "{ir}");
        assert!(
            ir.contains("gc.statepoint") || ir.contains("experimental.gc.statepoint"),
            "{ir}"
        );
        assert!(
            ir.contains("gc.relocate") || ir.contains("experimental.gc.relocate"),
            "{ir}"
        );
        assert!(ir.contains("ysa_gc_write_barrier"), "{ir}");
        assert!(
            !ir.contains("i64 2882400000, i32 0, ptr elementtype(i64 ()) @ysa_gc_collect"),
            "{ir}"
        );
    }

    #[test]
    fn skips_write_barrier_for_stack_local_gc_pointer_assignments() {
        let source = r#"
            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                first :: alloc.create(i32)
                second :: alloc.create(i32)
                first^ = 7
                second = first
                gc.collect()
                return second^
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).unwrap();

        assert!(
            ir.contains("gc.relocate") || ir.contains("experimental.gc.relocate"),
            "{ir}"
        );
        assert!(!ir.contains("call void @ysa_gc_write_barrier"), "{ir}");
    }

    #[test]
    fn lowers_gc_enabled_functions_without_gc_allocations() {
        let source = r#"
            main :: proc() i32 {
                @withGC()
                return 5
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).unwrap();

        assert!(ir.contains("gc \"statepoint-example\""), "{ir}");
        assert!(ir.contains("ysa_gc_safepoint_poll"), "{ir}");
        assert!(
            !ir.contains("define ptr addrspace(1) @ysa_gc_alloc"),
            "{ir}"
        );
    }

    #[test]
    fn emits_gc_trace_helpers_for_nested_gc_fields() {
        let node_ty = aggregate("Node");
        let node_ptr_ty = Type::Pointer {
            pointee: Arc::new(node_ty.clone()),
            mutable: true,
            gc_managed: true,
            allocator: Some(ysa_sema::AllocatorKind::Gc),
        };
        let mut structs = HashMap::new();
        structs.insert(
            (
                ysa_sema::ModuleKey::SourcePath("test.ysa".to_string()),
                DeclId(1),
            ),
            ysa_mir::MirStruct {
                name: "Node".to_string(),
                kind: ysa_mir::MirAggregateKind::Struct,
                field_names: vec!["child".to_string()],
                field_types: vec![Type::Pointer {
                    pointee: Arc::new(Type::I32),
                    mutable: true,
                    gc_managed: true,
                    allocator: Some(ysa_sema::AllocatorKind::Gc),
                }],
            },
        );
        let module = MirModule {
            source_path: Some("test.ysa".to_string()),
            line_starts: vec![0],
            structs,
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "test.ysa::main".to_string(),
                gc_enabled: true,
                param_count: 0,
                locals: vec![Local {
                    name: "node".to_string(),
                    definition_span: None,
                    ty: node_ptr_ty.clone(),
                    mutable: false,
                }],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![Statement::Assign {
                        source: SourceInfo {
                            span: ysa_diagnostics::Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(0),
                            projections: vec![],
                        },
                        value: Rvalue::Alloc {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            allocator_value: Operand::Const(Constant::Allocator(
                                ysa_sema::AllocatorKind::Gc,
                            )),
                            ty: node_ptr_ty,
                            element_ty: node_ty,
                            count: Operand::Const(Constant::Int(1)),
                        },
                    }],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Const(Constant::Int(0))),
                    },
                }],
                return_type: Type::I32,
            }],
        };
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();

        assert!(
            ir.contains("declare void @ysa_gc_mark_edge(ptr, ptr)"),
            "{ir}"
        );
        assert!(ir.contains("define void @ysa_gc_trace_"), "{ir}");
        assert!(ir.contains("call void @ysa_gc_mark_edge"), "{ir}");
        assert!(ir.contains("ptr @ysa_gc_trace_"), "{ir}");
    }

    #[test]
    fn emits_llvm_ir_with_debug_metadata() {
        let module = demo_module();
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("!DICompileUnit"));
        assert!(ir.contains("distinct !DISubprogram"));
        assert!(ir.contains("!dbg !"));
        assert!(ir.contains("!DILocation("));
        assert!(ir.contains("!DILocalVariable(name: \"value\""));
        assert!(ir.contains("!DILocalVariable(name: \"result\""));
    }

    #[test]
    fn emits_llvm_ir_with_function_signature_debug_types() {
        let module = MirModule {
            source_path: Some("sig.ysa".to_string()),
            line_starts: vec![0],
            structs: HashMap::new(),
            functions: vec![MirFunction {
                name: "flag".to_string(),
                canonical_name: "sig.ysa::flag".to_string(),
                gc_enabled: false,
                param_count: 0,
                locals: vec![],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Const(Constant::Bool(true))),
                    },
                }],
                return_type: Type::Bool,
            }],
        };
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("!DISubprogram(name: \"flag\""));
        assert!(ir.contains("!DISubroutineType(flags: DIFlagPublic, types: !"));
        assert!(ir.contains("!DIBasicType(name: \"bool\""));
    }

    #[test]
    fn emits_llvm_ir_with_lexical_block_for_local_scope() {
        let module = MirModule {
            source_path: Some("scope.ysa".to_string()),
            line_starts: vec![0, 8],
            structs: HashMap::new(),
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "scope.ysa::main".to_string(),
                gc_enabled: false,
                param_count: 0,
                locals: vec![Local {
                    name: "inner".to_string(),
                    definition_span: Some(ysa_diagnostics::Span::new(8, 13)),
                    ty: Type::I32,
                    mutable: false,
                }],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Const(Constant::Int(0))),
                    },
                }],
                return_type: Type::I32,
            }],
        };
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("distinct !DILexicalBlock(scope: !"));
        assert!(ir.contains("line: 2, column: 1"));
        assert!(ir.contains("!DILocalVariable(name: \"inner\", scope: !"));
    }

    #[test]
    fn emits_llvm_ir_for_switch_control_flow() {
        let module = switch_module();
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("switch i1"));
    }

    #[test]
    fn emits_llvm_ir_for_string_match_control_flow() {
        let module = string_match_module();
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("call i32 @memcmp"));
        assert!(ir.contains("str_match_check_0"));
    }

    #[test]
    fn emits_object_for_x86_64() {
        let module = demo_module();
        let object = emit_object(&module, &CodegenOptions::default()).unwrap();
        assert!(!object.is_empty());
    }

    #[test]
    fn emits_object_for_aarch64() {
        let module = demo_module();
        let options = CodegenOptions {
            target: Target::LINUX_AARCH64,
            ..CodegenOptions::default()
        };
        let object = emit_object(&module, &options).unwrap();
        assert!(!object.is_empty());
    }

    fn demo_module() -> MirModule {
        MirModule {
            source_path: Some("demo.ysa".to_string()),
            line_starts: vec![0],
            structs: HashMap::new(),
            functions: vec![
                MirFunction {
                    name: "add_one".to_string(),
                    canonical_name: "demo.ysa::add_one".to_string(),
                    gc_enabled: false,
                    param_count: 1,
                    locals: vec![
                        Local {
                            name: "value".to_string(),
                            definition_span: None,
                            ty: Type::I32,
                            mutable: false,
                        },
                        Local {
                            name: "result".to_string(),
                            definition_span: None,
                            ty: Type::I32,
                            mutable: false,
                        },
                    ],
                    blocks: vec![BasicBlock {
                        id: BasicBlockId(0),
                        statements: vec![Statement::Assign {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(1),
                                projections: vec![],
                            },
                            value: Rvalue::Binary {
                                source: SourceInfo {
                                    span: ysa_diagnostics::Span::new(0, 0),
                                },
                                ty: Type::I32,
                                lhs: Operand::Copy(Place {
                                    local: LocalId(0),
                                    projections: vec![],
                                }),
                                op: BinaryOp::Add,
                                rhs: Operand::Const(Constant::Int(1)),
                            },
                        }],
                        terminator: Terminator::Return {
                            source: None,
                            value: Some(Operand::Copy(Place {
                                local: LocalId(1),
                                projections: vec![],
                            })),
                        },
                    }],
                    return_type: Type::I32,
                },
                MirFunction {
                    name: "main".to_string(),
                    canonical_name: "demo.ysa::main".to_string(),
                    gc_enabled: false,
                    param_count: 0,
                    locals: vec![Local {
                        name: "result".to_string(),
                        definition_span: None,
                        ty: Type::I32,
                        mutable: false,
                    }],
                    blocks: vec![BasicBlock {
                        id: BasicBlockId(0),
                        statements: vec![Statement::Assign {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(0),
                                projections: vec![],
                            },
                            value: Rvalue::Call {
                                source: SourceInfo {
                                    span: ysa_diagnostics::Span::new(0, 0),
                                },
                                ty: Type::I32,
                                callee: "demo.ysa::add_one".to_string(),
                                abi: CallAbi::Ysa,
                                safepoint: false,
                                args: vec![Operand::Const(Constant::Int(41))],
                            },
                        }],
                        terminator: Terminator::Return {
                            source: None,
                            value: Some(Operand::Copy(Place {
                                local: LocalId(0),
                                projections: vec![],
                            })),
                        },
                    }],
                    return_type: Type::I32,
                },
            ],
        }
    }

    fn string_match_module() -> MirModule {
        MirModule {
            source_path: Some("demo.ysa".to_string()),
            line_starts: vec![0],
            structs: HashMap::new(),
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "demo.ysa::main".to_string(),
                gc_enabled: false,
                param_count: 0,
                locals: vec![Local {
                    name: "value".to_string(),
                    definition_span: None,
                    ty: Type::String,
                    mutable: false,
                }],
                blocks: vec![
                    BasicBlock {
                        id: BasicBlockId(0),
                        statements: vec![Statement::Assign {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(0),
                                projections: vec![],
                            },
                            value: Rvalue::Use {
                                source: SourceInfo {
                                    span: ysa_diagnostics::Span::new(0, 0),
                                },
                                ty: Type::String,
                                operand: Operand::Const(Constant::String("yes".to_string())),
                            },
                        }],
                        terminator: Terminator::Switch {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            discr: Operand::Copy(Place {
                                local: LocalId(0),
                                projections: vec![],
                            }),
                            arms: vec![(Constant::String("yes".to_string()), BasicBlockId(1))],
                            otherwise: Some(BasicBlockId(2)),
                        },
                    },
                    BasicBlock {
                        id: BasicBlockId(1),
                        statements: vec![],
                        terminator: Terminator::Return {
                            source: None,
                            value: Some(Operand::Const(Constant::Int(1))),
                        },
                    },
                    BasicBlock {
                        id: BasicBlockId(2),
                        statements: vec![],
                        terminator: Terminator::Return {
                            source: None,
                            value: Some(Operand::Const(Constant::Int(0))),
                        },
                    },
                ],
                return_type: Type::I32,
            }],
        }
    }

    fn switch_module() -> MirModule {
        MirModule {
            source_path: Some("switch.ysa".to_string()),
            line_starts: vec![0],
            structs: HashMap::new(),
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "switch.ysa::main".to_string(),
                gc_enabled: false,
                param_count: 0,
                locals: vec![Local {
                    name: "flag".to_string(),
                    definition_span: None,
                    ty: Type::Bool,
                    mutable: false,
                }],
                blocks: vec![
                    BasicBlock {
                        id: BasicBlockId(0),
                        statements: vec![Statement::Assign {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(0),
                                projections: vec![],
                            },
                            value: Rvalue::Use {
                                source: SourceInfo {
                                    span: ysa_diagnostics::Span::new(0, 0),
                                },
                                ty: Type::Bool,
                                operand: Operand::Const(Constant::Bool(true)),
                            },
                        }],
                        terminator: Terminator::Switch {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            discr: Operand::Copy(Place {
                                local: LocalId(0),
                                projections: vec![],
                            }),
                            arms: vec![(Constant::Bool(true), BasicBlockId(1))],
                            otherwise: Some(BasicBlockId(2)),
                        },
                    },
                    BasicBlock {
                        id: BasicBlockId(1),
                        statements: vec![],
                        terminator: Terminator::Return {
                            source: None,
                            value: Some(Operand::Const(Constant::Int(1))),
                        },
                    },
                    BasicBlock {
                        id: BasicBlockId(2),
                        statements: vec![],
                        terminator: Terminator::Return {
                            source: None,
                            value: Some(Operand::Const(Constant::Int(0))),
                        },
                    },
                ],
                return_type: Type::I64,
            }],
        }
    }

    #[test]
    fn emits_llvm_ir_for_structs() {
        let mut structs = HashMap::new();
        structs.insert(
            (ModuleKey::SourcePath("test.ysa".to_string()), DeclId(1)),
            MirStruct {
                name: "Vec2".to_string(),
                kind: MirAggregateKind::Struct,
                field_names: vec!["x".to_string(), "y".to_string()],
                field_types: vec![Type::I32, Type::I32],
            },
        );
        let module = MirModule {
            source_path: Some("vec2.ysa".to_string()),
            line_starts: vec![0],
            structs,
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "vec2.ysa::main".to_string(),
                gc_enabled: false,
                param_count: 0,
                locals: vec![
                    Local {
                        name: "point".to_string(),
                        definition_span: None,
                        ty: aggregate("Vec2"),
                        mutable: true,
                    },
                    Local {
                        name: "value".to_string(),
                        definition_span: None,
                        ty: Type::I32,
                        mutable: false,
                    },
                ],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![
                        Statement::Assign {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(0),
                                projections: vec![],
                            },
                            value: Rvalue::AggregateStruct {
                                source: SourceInfo {
                                    span: ysa_diagnostics::Span::new(0, 0),
                                },
                                ty: aggregate("Vec2"),
                                fields: vec![
                                    Operand::Const(Constant::Int(1)),
                                    Operand::Const(Constant::Int(2)),
                                ],
                            },
                        },
                        Statement::Assign {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(1),
                                projections: vec![],
                            },
                            value: Rvalue::Binary {
                                source: SourceInfo {
                                    span: ysa_diagnostics::Span::new(0, 0),
                                },
                                ty: Type::I32,
                                lhs: Operand::Copy(Place {
                                    local: LocalId(0),
                                    projections: vec![Projection::Field(1)],
                                }),
                                op: BinaryOp::Add,
                                rhs: Operand::Const(Constant::Int(1)),
                            },
                        },
                    ],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Copy(Place {
                            local: LocalId(1),
                            projections: vec![],
                        })),
                    },
                }],
                return_type: Type::I32,
            }],
        };
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("%Vec2 = type { i32, i32 }"));
        assert!(ir.contains("getelementptr inbounds"));
        assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"Vec2\""));
        assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"x\""));
        assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"y\""));
    }

    #[test]
    fn emits_llvm_ir_with_tag_debug_field_metadata() {
        let mut structs = HashMap::new();
        structs.insert(
            (ModuleKey::SourcePath("tag.ysa".to_string()), DeclId(1)),
            MirStruct {
                name: "MyTag".to_string(),
                kind: MirAggregateKind::Tag,
                field_names: vec!["$tag".to_string(), "num".to_string()],
                field_types: vec![Type::U8, Type::I32],
            },
        );
        let module = MirModule {
            source_path: Some("tag.ysa".to_string()),
            line_starts: vec![0],
            structs,
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "tag.ysa::main".to_string(),
                gc_enabled: false,
                param_count: 0,
                locals: vec![Local {
                    name: "value".to_string(),
                    definition_span: None,
                    ty: Type::Aggregate(AggregateType {
                        decl_id: DeclId(1),
                        module_key: Some(ysa_sema::ModuleKey::SourcePath("tag.ysa".to_string())),
                        name: "MyTag".to_string(),
                    }),
                    mutable: false,
                }],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Const(Constant::Int(0))),
                    },
                }],
                return_type: Type::I32,
            }],
        };
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"MyTag\""));
        assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"tag\""));
        assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"num\""));
    }

    #[test]
    fn emits_llvm_ir_with_option_debug_field_metadata() {
        let module = MirModule {
            source_path: Some("option.ysa".to_string()),
            line_starts: vec![0],
            structs: HashMap::new(),
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "option.ysa::main".to_string(),
                gc_enabled: false,
                param_count: 0,
                locals: vec![Local {
                    name: "value".to_string(),
                    definition_span: None,
                    ty: Type::Option(Arc::new(Type::I32)),
                    mutable: false,
                }],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Const(Constant::Int(0))),
                    },
                }],
                return_type: Type::I32,
            }],
        };
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"?i32\""));
        assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"tag\""));
        assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"some\""));
    }

    #[test]
    fn emits_llvm_ir_with_error_union_debug_field_metadata() {
        let mut structs = HashMap::new();
        structs.insert(
            (ModuleKey::SourcePath("result.ysa".to_string()), DeclId(1)),
            MirStruct {
                name: "MyError".to_string(),
                kind: MirAggregateKind::Tag,
                field_names: vec!["$tag".to_string(), "not_found".to_string()],
                field_types: vec![Type::U8, Type::Unit],
            },
        );
        let module = MirModule {
            source_path: Some("result.ysa".to_string()),
            line_starts: vec![0],
            structs,
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "result.ysa::main".to_string(),
                gc_enabled: false,
                param_count: 0,
                locals: vec![Local {
                    name: "value".to_string(),
                    definition_span: None,
                    ty: Type::ErrorUnion {
                        error: Arc::new(Type::Aggregate(AggregateType {
                            decl_id: DeclId(1),
                            module_key: Some(ysa_sema::ModuleKey::SourcePath(
                                "result.ysa".to_string(),
                            )),
                            name: "MyError".to_string(),
                        })),
                        payload: Arc::new(Type::I32),
                    },
                    mutable: false,
                }],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Const(Constant::Int(0))),
                    },
                }],
                return_type: Type::I32,
            }],
        };
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"MyError!i32\""));
        assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"tag\""));
        assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"err\""));
        assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"ok\""));
    }

    #[test]
    fn emits_llvm_ir_with_string_debug_field_metadata() {
        let module = MirModule {
            source_path: Some("string.ysa".to_string()),
            line_starts: vec![0],
            structs: HashMap::new(),
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "string.ysa::main".to_string(),
                gc_enabled: false,
                param_count: 0,
                locals: vec![Local {
                    name: "value".to_string(),
                    definition_span: None,
                    ty: Type::String,
                    mutable: false,
                }],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Const(Constant::Int(0))),
                    },
                }],
                return_type: Type::I32,
            }],
        };
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"string\""));
        assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"len\""));
        assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"bytes\""));
    }

    #[test]
    fn emits_llvm_ir_with_slice_debug_field_metadata() {
        let module = MirModule {
            source_path: Some("slice.ysa".to_string()),
            line_starts: vec![0],
            structs: HashMap::new(),
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "slice.ysa::main".to_string(),
                gc_enabled: false,
                param_count: 0,
                locals: vec![Local {
                    name: "value".to_string(),
                    definition_span: None,
                    ty: Type::Slice {
                        element: Arc::new(Type::I32),
                        zero_terminated: false,
                        mutable: false,
                        gc_managed: false,
                        allocator: None,
                    },
                    mutable: false,
                }],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Const(Constant::Int(0))),
                    },
                }],
                return_type: Type::I32,
            }],
        };
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"[]i32\""));
        assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"len\""));
        assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"ptr\""));
    }
}
