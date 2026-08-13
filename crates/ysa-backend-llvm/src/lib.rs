//! LLVM code generation for validated YSA MIR.
//!
//! This crate is the compiler's audited LLVM FFI boundary. Unsafe operations are restricted to
//! Inkwell and LLVM C API calls whose preconditions are established by MIR validation and explicit
//! bounds checks immediately before pointer construction.

#![allow(
    unsafe_code,
    reason = "audited LLVM/Inkwell FFI boundary; each unsafe operation documents its preconditions"
)]
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use inkwell::{
    AddressSpace, AtomicOrdering,
    attributes::{Attribute, AttributeLoc},
    basic_block::BasicBlock,
    builder::Builder,
    context::Context,
    debug_info::{
        DICompileUnit, DIDerivedType, DIFile, DILexicalBlock, DISubprogram, DebugInfoBuilder,
    },
    module::Module,
    passes::PassBuilderOptions,
    targets::{FileType, TargetData, TargetMachine},
    types::{AnyType, BasicMetadataTypeEnum, BasicType, BasicTypeEnum, FunctionType, StructType},
    values::{BasicMetadataValueEnum, BasicValue, FunctionValue, IntValue, PointerValue},
};
use ysa_diagnostics::Span;
use ysa_mir::{
    CallAbi, CallTarget, Constant, FunctionId, MirFunction, MirModule, Operand, Rvalue, SourceInfo,
    Statement, Terminator,
};
use ysa_sema::{AggregateKey, AggregateType, AllocatorKind, BinaryOp, Type};
pub use ysa_target::{Target, TargetArch, TargetKind, TargetOs};

mod debug_info;
mod function_lowerer;
mod function_lowerer_alloc;
mod function_lowerer_atomic;
mod function_lowerer_gc_access;
mod function_lowerer_gc_threads;
mod function_lowerer_native_boundary;
mod function_lowerer_ops;
mod function_lowerer_rvalue;
mod function_lowerer_values;
mod gc;
mod lowering_helpers;
mod native_abi;
mod target;
use debug_info::{
    create_debug_info, debug_subroutine_type, debug_type_for, function_debug_line,
    insert_debug_declare, lexical_scope_for_span,
};
use gc::{
    allocator_tag, function_uses_gc, gc_address_space, gc_trace_key, module_uses_gc,
    points_into_gc_heap, type_contains_gc_trace_edges,
};
use lowering_helpers::{
    display_type, lower_variant_value, op_name, operand_type, place_type_from_locals,
    projected_field_type,
};
pub use target::{
    CodegenOptions, ENTRY_WRAPPER_NAME, ExecutionPlan, LlvmCodeModel, LlvmRelocationModel,
    LlvmTargetOptions,
};
use target::{create_target_machine, initialize_llvm};

fn llvm_index(index: usize, context: &str) -> Result<u32, BackendError> {
    u32::try_from(index)
        .map_err(|_| BackendError::InvalidMir(format!("{context} exceeds LLVM's u32 index space")))
}

fn llvm_len_u64(len: usize, context: &str) -> Result<u64, BackendError> {
    u64::try_from(len)
        .map_err(|_| BackendError::InvalidMir(format!("{context} exceeds LLVM's u64 size space")))
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Backend failure category.
pub enum BackendError {
    /// The MIR feature is not supported by this backend.
    Unsupported(String),
    /// MIR validation rejected the input module.
    InvalidMir(String),
    /// LLVM rejected construction, verification, or emission.
    Llvm(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Backend error together with optional generated IR for diagnostics.
pub struct BackendFailure {
    /// Structured backend error.
    pub error: BackendError,
    /// Source file associated with the failure, when known.
    pub source_path: Option<String>,
    /// Source range associated with the failure, when known.
    pub span: Option<Span>,
    /// Partially generated LLVM IR, when available for diagnostics.
    pub llvm_ir: Option<String>,
}

impl From<BackendError> for BackendFailure {
    fn from(error: BackendError) -> Self {
        Self {
            error,
            source_path: None,
            span: None,
            llvm_ir: None,
        }
    }
}

impl BackendFailure {
    fn from_validation(error: ysa_mir::MirValidationError) -> Self {
        let message = error.to_string();
        Self {
            source_path: error.source_path,
            span: error.span,
            error: BackendError::InvalidMir(message),
            llvm_ir: None,
        }
    }
}

/// Validates MIR and emits textual LLVM IR.
///
/// # Errors
///
/// Returns a backend failure when MIR is invalid, lowering is unsupported, or LLVM rejects IR.
pub fn emit_llvm_ir(
    module: &MirModule,
    options: &CodegenOptions,
) -> Result<String, BackendFailure> {
    ysa_mir::validate_mir(module).map_err(BackendFailure::from_validation)?;
    initialize_llvm();
    let context = Context::create();
    let target_machine = create_target_machine(options.target, options.optimize, &options.llvm)
        .map_err(BackendFailure::from)?;
    let llvm_module = lower_module(
        &context,
        module,
        &target_machine,
        options.target,
        options.optimize,
    )?;
    verify_module(&llvm_module)?;
    Ok(llvm_module.print_to_string().to_string())
}

/// Validates MIR and emits a target object file.
///
/// # Errors
///
/// Returns a backend failure when MIR is invalid, lowering is unsupported, or LLVM cannot emit
/// the requested target object.
pub fn emit_object(
    module: &MirModule,
    options: &CodegenOptions,
) -> Result<Vec<u8>, BackendFailure> {
    ysa_mir::validate_mir(module).map_err(BackendFailure::from_validation)?;
    initialize_llvm();
    let context = Context::create();
    let target_machine = create_target_machine(options.target, options.optimize, &options.llvm)
        .map_err(BackendFailure::from)?;
    let llvm_module = lower_module(
        &context,
        module,
        &target_machine,
        options.target,
        options.optimize,
    )?;
    verify_module(&llvm_module)?;
    let buffer = target_machine
        .write_to_memory_buffer(&llvm_module, FileType::Object)
        .map_err(|error| capture_failure(BackendError::Llvm(error.to_string()), &llvm_module))?;
    Ok(buffer.as_slice().to_vec())
}

fn lower_module<'ctx>(
    context: &'ctx Context,
    mir: &MirModule,
    target_machine: &TargetMachine,
    target: Target,
    optimize: bool,
) -> Result<Module<'ctx>, BackendFailure> {
    let module_name = mir.source_path.as_deref().unwrap_or("ysa");
    let llvm_module = context.create_module(module_name);
    let triple = target.llvm_triple().ok_or_else(|| {
        capture_failure(
            BackendError::Unsupported(format!(
                "target `{}` does not support native LLVM code generation",
                target.name()
            )),
            &llvm_module,
        )
    })?;
    llvm_module.set_triple(&inkwell::targets::TargetTriple::create(triple));
    llvm_module.set_data_layout(&target_machine.get_target_data().get_data_layout());

    let builder = context.create_builder();
    {
        let mut lowerer = ModuleLowerer::new(context, builder, &llvm_module, mir, target);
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
            if lowerer.symbol_function_values.contains_key("ysa_gc_alloc") {
                lowerer
                    .define_gc_alloc_wrapper()
                    .map_err(|error| capture_failure(error, &llvm_module))?;
            }
            if lowerer
                .symbol_function_values
                .contains_key("ysa_gc_realloc")
            {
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
        // LLVM's statepoint rewriting must see optimized SSA so it computes liveness for the
        // pointer values the machine backend will actually use. Running general optimization after
        // rewriting can fold relocated base pointers into derived pointers and erase their
        // `gc-live` entries, producing an empty stack map for a genuinely live allocation.
        let pipeline = if optimize {
            "default<O2>,function(place-safepoints),module(rewrite-statepoints-for-gc)"
        } else {
            "function(mem2reg),function(place-safepoints),module(rewrite-statepoints-for-gc)"
        };
        llvm_module
            .run_passes(pipeline, target_machine, PassBuilderOptions::create())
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
        source_path: None,
        span: None,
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
    debug_aggregate_types: RefCell<HashMap<AggregateKey, DIDerivedType<'ctx>>>,
    gc_trace_functions: RefCell<HashMap<String, FunctionValue<'ctx>>>,
    struct_types: HashMap<AggregateKey, StructType<'ctx>>,
    mir_function_values: Vec<FunctionValue<'ctx>>,
    symbol_function_values: HashMap<String, FunctionValue<'ctx>>,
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
    mir.structs.get_aggregate(aggregate)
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

impl<'ctx, 'mir, 'm> ModuleLowerer<'ctx, 'mir, 'm> {
    fn new(
        context: &'ctx Context,
        builder: Builder<'ctx>,
        module: &'m Module<'ctx>,
        mir: &'mir MirModule,
        target: Target,
    ) -> Self {
        let mut struct_types = HashMap::new();
        for (decl_id, shape) in mir.structs.iter() {
            struct_types.insert(decl_id.clone(), context.opaque_struct_type(&shape.name));
        }
        let debug = create_debug_info(context, module, mir);
        Self {
            context,
            builder,
            module,
            mir,
            target,
            target_data: TargetData::create(&module.get_data_layout().as_str().to_string_lossy()),
            debug,
            debug_aggregate_types: RefCell::new(HashMap::new()),
            gc_trace_functions: RefCell::new(HashMap::new()),
            struct_types,
            mir_function_values: Vec::new(),
            symbol_function_values: HashMap::new(),
        }
    }

    #[expect(
        clippy::unused_self,
        reason = "this query belongs to the module-lowering policy interface"
    )]
    fn function_uses_gc_hidden_param(&self, function: &MirFunction) -> bool {
        function_uses_gc(function)
    }

    fn function_id_uses_gc_hidden_param(&self, id: FunctionId) -> Result<bool, BackendError> {
        self.mir
            .function(id)
            .map(function_uses_gc)
            .ok_or_else(|| BackendError::InvalidMir(format!("unknown MIR function `{id:?}`")))
    }

    fn struct_type_for_aggregate(&self, aggregate: &AggregateType) -> Option<StructType<'ctx>> {
        let key = self.mir.structs.key_for_aggregate(aggregate)?;
        self.struct_types.get(key).copied()
    }

    fn mir_function_value(&self, id: FunctionId) -> Result<FunctionValue<'ctx>, BackendError> {
        self.mir_function_values
            .get(id.0 as usize)
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir(format!("missing declared MIR function `{id:?}`"))
            })
    }

    fn call_target_function(
        &self,
        target: &CallTarget,
    ) -> Result<FunctionValue<'ctx>, BackendError> {
        match target {
            CallTarget::Function(id) => self.mir_function_value(*id),
            CallTarget::Extern(symbol) => self
                .symbol_function_values
                .get(symbol)
                .copied()
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!("missing declared callee `{symbol}`"))
                }),
        }
    }

    #[expect(
        clippy::unused_self,
        reason = "symbol naming belongs to the module-lowering policy interface"
    )]
    fn function_symbol_name(&self, function: &MirFunction) -> String {
        function.export.as_ref().map_or_else(
            || function.canonical_path.mangle(),
            |export| export.symbol.clone(),
        )
    }

    fn call_target_display(&self, target: &CallTarget) -> Result<String, BackendError> {
        match target {
            CallTarget::Function(id) => self
                .mir
                .function(*id)
                .map(|function| self.function_symbol_name(function))
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!("unknown MIR function target `{id:?}`"))
                }),
            CallTarget::Extern(symbol) => Ok(symbol.clone()),
        }
    }

    fn call_target_uses_gc_hidden_param(&self, target: &CallTarget) -> Result<bool, BackendError> {
        match target {
            CallTarget::Function(id) => self.function_id_uses_gc_hidden_param(*id),
            CallTarget::Extern(_) => Ok(false),
        }
    }

    fn declare_functions(&mut self) -> Result<(), BackendError> {
        self.mir_function_values.clear();
        for function in &self.mir.functions {
            let mut param_types = function
                .locals
                .iter()
                .take(function.param_count)
                .map(|local| self.lower_basic_type(&local.ty))
                .collect::<Result<Vec<_>, _>>()?;
            if self.function_uses_gc_hidden_param(function) {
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
            let symbol_name = self.function_symbol_name(function);
            let llvm_function = self.module.add_function(&symbol_name, fn_type, None);
            if self.module_uses_gc() || function_uses_gc(function) {
                llvm_function.set_gc("statepoint-example");
                self.set_gc_stack_walk_attributes(llvm_function);
            } else {
                self.set_gc_leaf_attribute(llvm_function, true);
            }
            self.mir_function_values.push(llvm_function);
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
                            self.declare_runtime_gc_mark_edge();
                        }
                        match allocator_value {
                            Operand::Const(Constant::Allocator(AllocatorKind::C)) => {
                                self.declare_libc_calloc()?;
                            }
                            Operand::Const(Constant::Allocator(AllocatorKind::Arena)) => {
                                self.declare_runtime_arena_alloc_raw()?;
                            }
                            Operand::Const(Constant::Allocator(
                                AllocatorKind::Stack | AllocatorKind::Gc,
                            )) => {}
                            _ => {
                                self.declare_runtime_arena_alloc_raw()?;
                                self.declare_libc_calloc()?;
                            }
                        }
                    }
                    if let Rvalue::Realloc { .. } = value {
                        self.declare_gc_realloc_wrapper()?;
                        self.declare_runtime_gc_mark_edge();
                        self.declare_runtime_c_realloc_raw()?;
                    }
                    if let Rvalue::Free { .. } = value {
                        self.declare_libc_free();
                    }
                    if matches!(value, Rvalue::GcSpawn { .. }) {
                        self.declare_runtime_gc_spawn_thread();
                    }
                    self.declare_missing_call_target(function, value)?;
                }
            }
        }
        if self.module_uses_gc() {
            self.declare_runtime_gc_safepoint_poll();
            self.declare_runtime_gc_exit_managed();
            self.declare_runtime_gc_enter_managed();
            self.declare_runtime_gc_begin_unsafe_ffi();
            self.declare_runtime_gc_end_unsafe_ffi();
            self.declare_runtime_gc_collect()?;
            self.declare_runtime_gc_write_barrier();
            self.declare_runtime_gc_runtime_create();
            self.declare_runtime_gc_runtime_destroy();
            self.declare_runtime_gc_register_current_thread();
            self.declare_runtime_gc_unregister_current_thread();
            self.declare_runtime_gc_current_thread_is_registered();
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

    fn declare_cached_function(
        &mut self,
        name: &str,
        fn_type: FunctionType<'ctx>,
        gc_leaf: bool,
    ) -> FunctionValue<'ctx> {
        if let Some(function) = self.symbol_function_values.get(name).copied() {
            return function;
        }
        let function = self.module.add_function(name, fn_type, None);
        self.set_gc_leaf_attribute(function, gc_leaf);
        self.symbol_function_values
            .insert(name.to_string(), function);
        function
    }

    fn define_gc_safepoint_poll(&mut self) -> Result<(), BackendError> {
        if self.module.get_function("gc.safepoint_poll").is_some() {
            return Ok(());
        }
        self.declare_runtime_gc_safepoint_poll();
        let function = self.module.add_function(
            "gc.safepoint_poll",
            self.context.void_type().fn_type(&[], false),
            None,
        );
        let block = self.context.append_basic_block(function, "entry");
        self.builder.position_at_end(block);
        self.builder.unset_current_debug_location();
        let runtime_poll = self
            .symbol_function_values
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
        if self.symbol_function_values.contains_key("ysa_gc_alloc") {
            return Ok(());
        }
        self.declare_runtime_gc_alloc_raw()?;
        let usize_ty = self.pointer_sized_int_type()?;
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
        self.set_noinline_attribute(function);
        self.symbol_function_values
            .insert("ysa_gc_alloc".to_string(), function);
        Ok(())
    }

    fn declare_gc_realloc_wrapper(&mut self) -> Result<(), BackendError> {
        if self.symbol_function_values.contains_key("ysa_gc_realloc") {
            return Ok(());
        }
        self.declare_runtime_gc_realloc_raw()?;
        let usize_ty = self.pointer_sized_int_type()?;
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
        self.set_noinline_attribute(function);
        self.symbol_function_values
            .insert("ysa_gc_realloc".to_string(), function);
        Ok(())
    }

    fn define_gc_alloc_wrapper(&mut self) -> Result<(), BackendError> {
        let function = self
            .symbol_function_values
            .get("ysa_gc_alloc")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_alloc`".to_string())
            })?;
        if function.count_basic_blocks() != 0 {
            return Ok(());
        }

        let runtime_alloc = self
            .symbol_function_values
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
            .symbol_function_values
            .get("ysa_gc_realloc")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_realloc`".to_string())
            })?;
        if function.count_basic_blocks() != 0 {
            return Ok(());
        }

        let runtime_realloc = self
            .symbol_function_values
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
        let usize_ty = self.pointer_sized_int_type()?;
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
        self.declare_cached_function("ysa_gc_alloc_raw", fn_type, false);
        Ok(())
    }

    fn declare_runtime_gc_realloc_raw(&mut self) -> Result<(), BackendError> {
        let usize_ty = self.pointer_sized_int_type()?;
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
        self.declare_cached_function("ysa_gc_realloc_raw", fn_type, false);
        Ok(())
    }

    fn declare_runtime_arena_alloc_raw(&mut self) -> Result<(), BackendError> {
        let usize_ty = self.pointer_sized_int_type()?;
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = ptr_ty.fn_type(&[usize_ty.into(), usize_ty.into()], false);
        self.declare_cached_function("ysa_arena_alloc_raw", fn_type, true);
        Ok(())
    }

    fn declare_libc_calloc(&mut self) -> Result<(), BackendError> {
        let usize_ty = self.pointer_sized_int_type()?;
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = ptr_ty.fn_type(&[usize_ty.into(), usize_ty.into()], false);
        self.declare_cached_function("calloc", fn_type, true);
        Ok(())
    }

    fn declare_libc_free(&mut self) {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self.context.void_type().fn_type(&[ptr_ty.into()], false);
        self.declare_cached_function("free", fn_type, true);
    }

    fn declare_runtime_c_realloc_raw(&mut self) -> Result<(), BackendError> {
        let usize_ty = self.pointer_sized_int_type()?;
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
        self.declare_cached_function("ysa_c_realloc_raw", fn_type, true);
        Ok(())
    }

    fn declare_runtime_gc_mark_edge(&mut self) {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self
            .context
            .void_type()
            .fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
        self.declare_cached_function("ysa_gc_mark_edge", fn_type, true);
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

        let usize_ty = self.pointer_sized_int_type()?;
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
            .build_alloca(self.pointer_sized_int_type()?, "trace_index")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_store(index_ptr, self.pointer_sized_int_type()?.const_zero())
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_unconditional_branch(loop_check)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(loop_check);
        let index = builder
            .build_load(self.pointer_sized_int_type()?, index_ptr, "trace_index")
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
                self.pointer_sized_int_type()?.const_int(1, false),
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
        let element_size = self.pointer_sized_int_type()?.const_int(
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
                self.emit_aggregate_trace_edges(builder, aggregate, storage_ptr, context_ptr)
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
            Type::ErrorUnion { error, payload } => self.emit_error_union_trace_edges(
                builder,
                ty,
                error,
                payload,
                storage_ptr,
                context_ptr,
            ),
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

    fn emit_aggregate_trace_edges(
        &self,
        builder: &Builder<'ctx>,
        aggregate: &ysa_sema::AggregateType,
        storage_ptr: PointerValue<'ctx>,
        context_ptr: PointerValue<'ctx>,
    ) -> Result<(), BackendError> {
        let shape = mir_struct_shape(self.mir, aggregate).ok_or_else(|| {
            BackendError::InvalidMir(format!("missing MIR struct shape for `{}`", aggregate.name))
        })?;
        let key = self
            .mir
            .structs
            .key_for_aggregate(aggregate)
            .ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "aggregate `{}` has unresolved semantic identity",
                    aggregate.name
                ))
            })?;
        let struct_ty = self.struct_types.get(&key).copied().ok_or_else(|| {
            BackendError::InvalidMir(format!("missing LLVM struct type for `{}`", aggregate.name))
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
                .build_struct_gep(
                    struct_ty,
                    typed_ptr,
                    llvm_index(index, "GC trace field index")?,
                    "trace_field_ptr",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.emit_gc_trace_edges(builder, field_ty, field_ptr, context_ptr)?;
        }
        Ok(())
    }

    fn emit_error_union_trace_edges(
        &self,
        builder: &Builder<'ctx>,
        ty: &Type,
        error: &Type,
        payload: &Type,
        storage_ptr: PointerValue<'ctx>,
        context_ptr: PointerValue<'ctx>,
    ) -> Result<(), BackendError> {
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
        let current_fn = builder
            .get_insert_block()
            .and_then(inkwell::basic_block::BasicBlock::get_parent)
            .ok_or_else(|| BackendError::InvalidMir("missing trace parent function".to_string()))?;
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

    fn emit_mark_edge_from_storage(
        &self,
        builder: &Builder<'ctx>,
        ty: &Type,
        storage_ptr: PointerValue<'ctx>,
        context_ptr: PointerValue<'ctx>,
    ) -> Result<(), BackendError> {
        let mark_edge = self
            .symbol_function_values
            .get("ysa_gc_mark_edge")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_mark_edge`".to_string())
            })?;
        let loaded_value = builder
            .build_load(self.lower_basic_type(ty)?, storage_ptr, "trace_edge")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        loaded_value
            .as_instruction_value()
            .ok_or_else(|| BackendError::Llvm("LLVM trace load is not an instruction".into()))?
            .set_atomic_ordering(AtomicOrdering::Acquire)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let loaded = loaded_value.into_pointer_value();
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
            .symbol_function_values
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
        let gc_ptr_value = builder
            .build_load(
                slice_ty.get_field_type_at_index(1).ok_or_else(|| {
                    BackendError::InvalidMir(
                        "GC slice pointer field is missing from lowered type".to_string(),
                    )
                })?,
                ptr_field,
                "trace_slice_edge",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        gc_ptr_value
            .as_instruction_value()
            .ok_or_else(|| {
                BackendError::Llvm("LLVM slice trace load is not an instruction".into())
            })?
            .set_atomic_ordering(AtomicOrdering::Acquire)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let gc_ptr = gc_ptr_value.into_pointer_value();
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

    fn declare_runtime_gc_safepoint_poll(&mut self) {
        let fn_type = self.context.void_type().fn_type(&[], false);
        self.declare_cached_function("ysa_gc_safepoint_poll", fn_type, false);
    }

    fn declare_runtime_gc_exit_managed(&mut self) {
        let fn_type = self.context.void_type().fn_type(&[], false);
        self.declare_cached_function("ysa_gc_exit_managed", fn_type, true);
    }

    fn declare_runtime_gc_enter_managed(&mut self) {
        let fn_type = self.context.void_type().fn_type(&[], false);
        self.declare_cached_function("ysa_gc_enter_managed", fn_type, true);
    }

    fn declare_runtime_gc_begin_unsafe_ffi(&mut self) {
        let fn_type = self.context.void_type().fn_type(&[], false);
        self.declare_cached_function("ysa_gc_begin_unsafe_ffi", fn_type, true);
    }

    fn declare_runtime_gc_end_unsafe_ffi(&mut self) {
        let fn_type = self.context.void_type().fn_type(&[], false);
        self.declare_cached_function("ysa_gc_end_unsafe_ffi", fn_type, true);
    }

    fn declare_runtime_gc_write_barrier(&mut self) {
        let raw_ptr = self.context.ptr_type(AddressSpace::default());
        let gc_ptr = self.context.ptr_type(AddressSpace::from(1u16));
        let fn_type = self
            .context
            .void_type()
            .fn_type(&[raw_ptr.into(), gc_ptr.into()], false);
        self.declare_cached_function("ysa_gc_write_barrier", fn_type, true);
    }

    fn declare_runtime_gc_collect(&mut self) -> Result<(), BackendError> {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self
            .pointer_sized_int_type()?
            .fn_type(&[ptr_ty.into()], false);
        self.declare_cached_function("ysa_gc_collect", fn_type, false);
        Ok(())
    }

    fn declare_runtime_gc_register_current_thread(&mut self) {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self.context.void_type().fn_type(&[ptr_ty.into()], false);
        self.declare_cached_function("ysa_gc_register_current_thread", fn_type, false);
    }

    fn declare_runtime_gc_unregister_current_thread(&mut self) {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self.context.void_type().fn_type(&[ptr_ty.into()], false);
        self.declare_cached_function("ysa_gc_unregister_current_thread", fn_type, false);
    }

    fn declare_runtime_gc_current_thread_is_registered(&mut self) {
        let fn_type = self.context.i8_type().fn_type(&[], false);
        self.declare_cached_function("ysa_gc_current_thread_is_registered", fn_type, true);
    }

    fn declare_runtime_gc_spawn_thread(&mut self) {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self.context.i32_type().fn_type(
            &[ptr_ty.into(), ptr_ty.into(), ptr_ty.into(), ptr_ty.into()],
            false,
        );
        self.declare_cached_function("ysa_gc_spawn_thread", fn_type, false);
    }

    fn declare_runtime_gc_runtime_create(&mut self) {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = ptr_ty.fn_type(&[], false);
        self.declare_cached_function("ysa_gc_runtime_create", fn_type, false);
    }

    fn declare_runtime_gc_runtime_destroy(&mut self) {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self.context.void_type().fn_type(&[ptr_ty.into()], false);
        self.declare_cached_function("ysa_gc_runtime_destroy", fn_type, false);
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
            c_variadic,
            fixed_param_count,
            ..
        } = value
        else {
            return Ok(());
        };
        match callee {
            CallTarget::Function(id) => {
                let function = self.mir_function_value(*id)?;
                self.set_gc_leaf_attribute(function, !*safepoint);
                return Ok(());
            }
            CallTarget::Extern(symbol)
                if self.symbol_function_values.get(symbol).copied().is_some() =>
            {
                let function = self.symbol_function_values[symbol];
                self.set_gc_leaf_attribute(function, !*safepoint);
                return Ok(());
            }
            CallTarget::Extern(_) => {}
        }

        let callee_symbol = self.call_target_display(callee)?;
        if matches!(abi, CallAbi::Ysa) {
            let mut param_types = args
                .iter()
                .map(|operand| operand_type(function, operand, self.mir))
                .collect::<Result<Vec<_>, _>>()?
                .iter()
                .map(|ty| self.lower_basic_type(ty))
                .collect::<Result<Vec<_>, _>>()?;
            if self.call_target_uses_gc_hidden_param(callee)? {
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
            let llvm_function = self
                .module
                .add_function(callee_symbol.as_str(), fn_type, None);
            self.set_gc_leaf_attribute(llvm_function, !*safepoint);
            self.symbol_function_values
                .insert(callee_symbol, llvm_function);
            return Ok(());
        }

        let param_abi = args
            .iter()
            .take(*fixed_param_count)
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
            Some(return_ty) => return_ty.fn_type(&param_types, *c_variadic),
            None => self.context.void_type().fn_type(&param_types, *c_variadic),
        };
        let llvm_function = self
            .module
            .add_function(callee_symbol.as_str(), fn_type, None);
        self.set_gc_leaf_attribute(llvm_function, !*safepoint);
        self.symbol_function_values
            .insert(callee_symbol, llvm_function);
        Ok(())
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

    fn set_gc_stack_walk_attributes(&self, function: FunctionValue<'ctx>) {
        function.add_attribute(
            AttributeLoc::Function,
            self.context.create_string_attribute("frame-pointer", "all"),
        );
        let unwind_table = Attribute::get_named_enum_kind_id("uwtable");
        assert!(
            unwind_table != 0,
            "LLVM does not expose the `uwtable` attribute"
        );
        function.add_attribute(
            AttributeLoc::Function,
            self.context.create_enum_attribute(unwind_table, 2),
        );
    }

    fn set_noinline_attribute(&self, function: FunctionValue<'ctx>) {
        function.add_attribute(AttributeLoc::Function, self.noinline_attribute());
    }

    fn noinline_attribute(&self) -> Attribute {
        let kind = Attribute::get_named_enum_kind_id("noinline");
        assert!(kind != 0, "LLVM does not expose the `noinline` attribute");
        self.context.create_enum_attribute(kind, 0)
    }

    fn pointer_sized_int_type(&self) -> Result<inkwell::types::IntType<'ctx>, BackendError> {
        match self.target.pointer_size() {
            Some(8) => Ok(self.context.i64_type()),
            Some(other) => Err(BackendError::Unsupported(format!(
                "unsupported pointer size `{other}`"
            ))),
            None => Err(BackendError::Unsupported(format!(
                "target `{}` does not have a native pointer representation",
                self.target.name()
            ))),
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
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        let function_symbol = self.function_symbol_name(function);
        for byte in function_symbol.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        for byte in callee.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        for value in [source.span.start as u64, source.span.end as u64] {
            for byte in value.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
        }
        let hash = hash & i64::MAX as u64;
        let hash = hash & i64::MAX as u64;
        if hash == 0 { 1 } else { hash }
    }

    fn define_structs(&mut self) -> Result<(), BackendError> {
        for (decl_id, shape) in self.mir.structs.iter() {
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
        for (index, function) in self.mir.functions.iter().enumerate() {
            let llvm_function =
                self.mir_function_value(FunctionId(llvm_index(index, "MIR function index")?))?;
            let mut lowerer = FunctionLowerer::new(self, function, llvm_function)?;
            lowerer.lower()?;
        }
        Ok(())
    }

    fn define_entry_wrapper(&self) -> Result<(), BackendError> {
        let Some((main_id, main)) = self
            .mir
            .functions
            .iter()
            .enumerate()
            .find(|(_, function)| function.name == "main")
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
        let wrapped =
            self.mir_function_value(FunctionId(llvm_index(main_id, "main function index")?))?;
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
        let wrapper_function = self.module.add_function(ENTRY_WRAPPER_NAME, fn_type, None);
        if self.module_uses_gc() {
            self.set_gc_stack_walk_attributes(wrapper_function);
        }
        let entry = self.context.append_basic_block(wrapper_function, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let gc_runtime = self.create_entry_gc_runtime(&builder)?;
        self.register_entry_gc_thread(&builder, gc_runtime)?;
        let mut args = wrapper_function
            .get_param_iter()
            .map(Into::into)
            .collect::<Vec<BasicMetadataValueEnum<'ctx>>>();
        if self.function_uses_gc_hidden_param(main) {
            let gc_runtime = gc_runtime.ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "function `{}` needs GC runtime argument but none was created",
                    self.function_symbol_name(main)
                ))
            })?;
            args.push(gc_runtime.into());
        }
        let call = builder
            .build_call(wrapped, &args, "entry_call")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        // Keep managed code inside the registration lifetime. If LLVM inlines `main` into this
        // native boundary, PlaceSafepoints adds an entry poll before the runtime and thread exist.
        call.add_attribute(AttributeLoc::Function, self.noinline_attribute());
        self.cleanup_entry_gc_runtime(&builder, gc_runtime)?;
        if main.return_type == Type::Unit {
            builder
                .build_return(None)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
        } else {
            let value = call.try_as_basic_value().basic().ok_or_else(|| {
                BackendError::InvalidMir(
                    "entry wrapper call did not produce a return value".to_string(),
                )
            })?;
            builder
                .build_return(Some(&value))
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
        }
        Ok(())
    }

    fn create_entry_gc_runtime(
        &self,
        builder: &Builder<'ctx>,
    ) -> Result<Option<PointerValue<'ctx>>, BackendError> {
        if !self.module_uses_gc() {
            return Ok(None);
        }
        let create = self
            .symbol_function_values
            .get("ysa_gc_runtime_create")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir(
                    "missing declared callee `ysa_gc_runtime_create`".to_string(),
                )
            })?;
        let runtime = builder
            .build_call(create, &[], "gc_runtime_create")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| {
                BackendError::InvalidMir(
                    "ysa_gc_runtime_create did not produce a value".to_string(),
                )
            })?
            .into_pointer_value();
        Ok(Some(runtime))
    }

    fn register_entry_gc_thread(
        &self,
        builder: &Builder<'ctx>,
        runtime: Option<PointerValue<'ctx>>,
    ) -> Result<(), BackendError> {
        if !self.module_uses_gc() {
            return Ok(());
        }
        let runtime = runtime.ok_or_else(|| {
            BackendError::InvalidMir(
                "entry wrapper needs GC runtime before thread registration".to_string(),
            )
        })?;
        let register = self
            .symbol_function_values
            .get("ysa_gc_register_current_thread")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir(
                    "missing declared callee `ysa_gc_register_current_thread`".to_string(),
                )
            })?;
        builder
            .build_call(register, &[runtime.into()], "gc_register_thread")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn cleanup_entry_gc_runtime(
        &self,
        builder: &Builder<'ctx>,
        runtime: Option<PointerValue<'ctx>>,
    ) -> Result<(), BackendError> {
        if !self.module_uses_gc() {
            return Ok(());
        }
        let runtime = runtime.ok_or_else(|| {
            BackendError::InvalidMir(
                "entry wrapper needs GC runtime before thread cleanup".to_string(),
            )
        })?;
        let unregister = self
            .symbol_function_values
            .get("ysa_gc_unregister_current_thread")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir(
                    "missing declared callee `ysa_gc_unregister_current_thread`".to_string(),
                )
            })?;
        builder
            .build_call(unregister, &[runtime.into()], "gc_unregister_thread")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let destroy = self
            .symbol_function_values
            .get("ysa_gc_runtime_destroy")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir(
                    "missing declared callee `ysa_gc_runtime_destroy`".to_string(),
                )
            })?;
        builder
            .build_call(destroy, &[runtime.into()], "gc_runtime_destroy")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn lower_basic_type(&self, ty: &Type) -> Result<BasicTypeEnum<'ctx>, BackendError> {
        match ty {
            Type::Bool => Ok(self.context.bool_type().into()),
            Type::I8 | Type::U8 => Ok(self.context.i8_type().into()),
            Type::I16 | Type::U16 => Ok(self.context.i16_type().into()),
            Type::I32 | Type::U32 => Ok(self.context.i32_type().into()),
            Type::I64 | Type::U64 | Type::ConstInt => Ok(self.context.i64_type().into()),
            Type::Flags { repr, .. } => self.lower_basic_type(&repr.storage_type()),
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
            Type::Atomic(inner) if matches!(inner.as_ref(), Type::Bool) => {
                Ok(self.context.i8_type().into())
            }
            Type::Atomic(inner) => self.lower_basic_type(inner),
            Type::String => {
                let len = self.context.i64_type().into();
                let ptr = self.context.ptr_type(AddressSpace::default()).into();
                Ok(self.context.struct_type(&[len, ptr], false).into())
            }
            Type::Allocator | Type::Gc => Ok(self.allocator_struct_type().into()),
            Type::Proc { .. } | Type::DynamicProtocol(_) => {
                let pointer = self.context.ptr_type(AddressSpace::default()).into();
                Ok(self.context.struct_type(&[pointer, pointer], false).into())
            }
            Type::Aggregate(aggregate) => self
                .struct_type_for_aggregate(aggregate)
                .map(Into::into)
                .ok_or_else(|| {
                    let identity = aggregate.resolved_key().map_or_else(
                        || "unresolved identity".to_string(),
                        |key| format!("{} declaration {}", key.module.display(), key.decl_id.0),
                    );
                    BackendError::InvalidMir(format!(
                        "missing struct shape for `{}` ({identity}; {aggregate:?})",
                        aggregate.name,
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
            Type::MemoryOrder => Err(BackendError::Unsupported(
                "cannot lower atomic memory-order values to LLVM".to_string(),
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

    #[expect(
        clippy::unused_self,
        reason = "integer classification belongs to the target lowering interface"
    )]
    fn is_signed_int(&self, ty: &Type) -> bool {
        matches!(
            ty,
            Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::ConstInt
        )
    }

    #[expect(
        clippy::unused_self,
        reason = "integer width classification belongs to the target lowering interface"
    )]
    fn bit_width(&self, ty: &Type) -> Result<u32, BackendError> {
        match ty {
            Type::Bool => Ok(1),
            Type::I8 | Type::U8 => Ok(8),
            Type::I16 | Type::U16 => Ok(16),
            Type::I32 | Type::U32 => Ok(32),
            Type::I64 | Type::U64 | Type::ConstInt => Ok(64),
            Type::Flags { repr, .. } => Ok(repr.bit_width()),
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
            Type::Flags { repr, .. } => self.integer_type_for(&repr.storage_type()),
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

#[cfg(test)]
mod tests;
