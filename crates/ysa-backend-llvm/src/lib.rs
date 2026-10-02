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
    AddressSpace, AtomicOrdering, IntPredicate,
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
    CallAbi, CallTarget, Constant, FunctionId, MirAggregateKind, MirFunction, MirModule, Operand,
    Rvalue, SourceInfo, Statement, Terminator,
};
use ysa_sema::{AggregateKey, AggregateType, AllocatorKind, BinaryOp, ModuleKey, Type};
pub use ysa_target::{Target, TargetArch, TargetKind, TargetOs};

#[cfg(test)]
mod tests;

mod asm_lowering;
mod assertion;
mod assertion_values;
mod debug_info;
mod entry_wrapper;
mod function_lowerer;
mod function_lowerer_alloc;
mod function_lowerer_atomic;
mod function_lowerer_gc_access;
mod function_lowerer_gc_threads;
mod function_lowerer_native_boundary;
mod function_lowerer_ops;
mod function_lowerer_roots;
mod function_lowerer_rvalue;
mod function_lowerer_values;
mod gc;
mod gc_call;
mod gc_declarations;
mod gc_tag;
mod gc_trace;
mod kernel_alloc;
mod lowering_helpers;
mod module_setup;
mod native_abi;
mod native_exports;
mod target;
mod types_intrinsics;
use debug_info::{
    create_debug_info, debug_subroutine_type, debug_type_for, function_debug_line,
    insert_debug_declare, lexical_scope_for_span,
};
use gc::{
    allocator_tag, function_uses_gc, gc_address_space, gc_trace_key, module_uses_gc,
    type_contains_gc_trace_edges,
};
use lowering_helpers::{
    display_type, lower_variant_value, op_name, operand_type, place_type_from_locals,
    projected_field_type,
};
pub use target::{
    CodegenOptions, ENTRY_WRAPPER_NAME, EntryOptions, ExecutionPlan, KernelRuntime, LlvmCodeModel,
    LlvmRelocationModel, LlvmTargetOptions,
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
    /// An error annotated with the source range that produced it.
    Located {
        /// The wrapped backend error.
        error: Box<BackendError>,
        /// Source location of the MIR statement that failed to lower.
        source: Box<BackendSource>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Source location attached to a backend error.
pub struct BackendSource {
    /// Source file containing the MIR statement, when known.
    pub source_path: Option<String>,
    /// Source range of the MIR statement.
    pub span: Span,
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

    fn with_source_path(mut self, source_path: Option<&str>) -> Self {
        if self.source_path.is_none() {
            self.source_path = source_path.map(str::to_owned);
        }
        self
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
        .map_err(BackendFailure::from)
        .map_err(|failure| failure.with_source_path(module.source_path.as_deref()))?;
    let llvm_module = lower_module(&context, module, &target_machine, options.target, options)
        .map_err(|failure| failure.with_source_path(module.source_path.as_deref()))?;
    verify_module(&llvm_module)
        .map_err(|failure| failure.with_source_path(module.source_path.as_deref()))?;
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
        .map_err(BackendFailure::from)
        .map_err(|failure| failure.with_source_path(module.source_path.as_deref()))?;
    let llvm_module = lower_module(&context, module, &target_machine, options.target, options)
        .map_err(|failure| failure.with_source_path(module.source_path.as_deref()))?;
    verify_module(&llvm_module)
        .map_err(|failure| failure.with_source_path(module.source_path.as_deref()))?;
    let buffer = target_machine
        .write_to_memory_buffer(&llvm_module, FileType::Object)
        .map_err(|error| capture_failure(BackendError::Llvm(error.to_string()), &llvm_module))
        .map_err(|failure| failure.with_source_path(module.source_path.as_deref()))?;
    Ok(buffer.as_slice().to_vec())
}

fn validate_target_features(
    mir: &MirModule,
    target: Target,
    options: &CodegenOptions,
) -> Result<(), BackendFailure> {
    if target.os() != ysa_target::TargetOs::Linux
        && (options.entry.kernel_start || options.entry.kernel_runtime.uses_kernel_allocators())
    {
        return Err(BackendFailure::from(BackendError::Unsupported(
            "kernel startup requires a Linux target".to_string(),
        ))
        .with_source_path(mir.source_path.as_deref()));
    }
    Ok(())
}

fn lower_module<'ctx>(
    context: &'ctx Context,
    mir: &MirModule,
    target_machine: &TargetMachine,
    target: Target,
    options: &CodegenOptions,
) -> Result<Module<'ctx>, BackendFailure> {
    validate_target_features(mir, target, options)?;
    let optimize = options.optimize;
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
        let mut lowerer = ModuleLowerer::new(
            context,
            builder,
            &llvm_module,
            mir,
            target,
            options.entry.kernel_runtime.uses_kernel_allocators(),
        );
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
            .define_native_export_wrappers()
            .map_err(|error| capture_failure(error, &llvm_module))?;
        lowerer
            .define_kernel_allocators(options.entry.kernel_runtime.defines_runtime())
            .map_err(|error| capture_failure(error, &llvm_module))?;
        if options.entry.wrapper {
            lowerer
                .define_entry_wrapper()
                .map_err(|error| capture_failure(error, &llvm_module))?;
            if options.entry.kernel_start {
                lowerer
                    .define_kernel_start()
                    .map_err(|error| capture_failure(error, &llvm_module))?;
            }
        }
        lowerer
            .define_environment_accessor(options.entry.kernel_runtime.uses_kernel_allocators())
            .map_err(|error| capture_failure(error, &llvm_module))?;
        if options.entry.kernel_start {
            lowerer
                .define_kernel_strlen()
                .map_err(|error| capture_failure(error, &llvm_module))?;
        }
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
        lowerer
            .define_global_asm(options.entry.kernel_start)
            .map_err(|error| capture_failure(error, &llvm_module))?;
        if let Some(debug) = lowerer.debug.as_ref() {
            debug.builder.finalize();
        }
    }
    if module_uses_gc(mir) {
        // LLVM's statepoint rewriting must see optimized SSA so it computes liveness for the
        // pointer values the machine backend will actually use. Running general optimization after
        // rewriting can fold relocated base pointers into derived pointers and erase their
        // `gc-live` entries, producing an empty stack map for a genuinely live allocation.
        // LLVM 22 can crash while lowering a rewritten statepoint when a dangling local-variable
        // debug record refers to a value folded by the rewrite. Keep source line tables for
        // diagnostics and traces, but drop variable records before machine-code selection.
        let pipeline = if optimize {
            "function(place-safepoints),default<O2>"
        } else {
            // LLVM 22's fixpoint verifier aborts on valid GC stress IR after one
            // InstCombine iteration; the pass itself still runs in this mode.
            "function(place-safepoints),function(mem2reg),function(instcombine<no-verify-fixpoint>)"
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
    let (source_path, span, error) = match error {
        BackendError::Located { error, source } => (source.source_path, Some(source.span), *error),
        other => (None, None, other),
    };
    BackendFailure {
        error,
        source_path,
        span,
        llvm_ir: Some(module.print_to_string().to_string()),
    }
}

fn function_source_path(function: &MirFunction) -> Option<&str> {
    match &function.canonical_path.module {
        ModuleKey::SourcePath(path) => Some(path),
        ModuleKey::Builtin(_) | ModuleKey::Synthetic(_) => None,
    }
}

struct ModuleLowerer<'ctx, 'mir, 'm> {
    context: &'ctx Context,
    builder: Builder<'ctx>,
    module: &'m Module<'ctx>,
    mir: &'mir MirModule,
    target: Target,
    kernel_allocators: bool,
    target_data: TargetData,
    debug: Option<ModuleDebugInfo<'ctx>>,
    debug_aggregate_types: RefCell<HashMap<AggregateKey, DIDerivedType<'ctx>>>,
    gc_trace_functions: RefCell<HashMap<String, FunctionValue<'ctx>>>,
    assertion_writer: std::cell::Cell<Option<FunctionValue<'ctx>>>,
    assertion_exit: std::cell::Cell<Option<FunctionValue<'ctx>>>,
    assertion_integer_writer: std::cell::Cell<Option<FunctionValue<'ctx>>>,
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

#[derive(Clone, Copy)]
enum ExternReturnAbi<'ctx> {
    Void,
    Direct(BasicTypeEnum<'ctx>),
    Indirect {
        aggregate_ty: BasicTypeEnum<'ctx>,
        align: u64,
    },
}

struct FunctionLowerer<'ctx, 'a, 'mir, 'm> {
    module: &'a ModuleLowerer<'ctx, 'mir, 'm>,
    builder: &'a Builder<'ctx>,
    function: &'mir MirFunction,
    current_source_span: Option<ysa_diagnostics::Span>,
    llvm_function: FunctionValue<'ctx>,
    debug_scope: Option<DISubprogram<'ctx>>,
    lexical_blocks: RefCell<HashMap<(u32, u32), DILexicalBlock<'ctx>>>,
    blocks: Vec<BasicBlock<'ctx>>,
    gc_allocator: Option<PointerValue<'ctx>>,
    locals: Vec<PointerValue<'ctx>>,
    gc_roots: Option<function_lowerer_roots::GcRoots<'ctx>>,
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

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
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

    fn declare_runtime_gc_join_thread(&mut self) {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self
            .context
            .i32_type()
            .fn_type(&[ptr_ty.into(), self.context.i64_type().into()], false);
        self.declare_cached_function("ysa_gc_join_thread", fn_type, false);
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
            params,
            ..
        } = value
        else {
            return Ok(());
        };
        match callee {
            CallTarget::Function(id) => {
                let function = self.mir_function_value(*id)?;
                // A YSA callee can enter native code and let another thread collect,
                // even when it does not explicitly enable GC itself.
                // Aggregate calls record their roots through a non-leaf result adapter.
                self.set_gc_leaf_attribute(function, self.gc_call_needs_result_storage(function));
                return Ok(());
            }
            CallTarget::Extern(symbol)
                if self.symbol_function_values.get(symbol).copied().is_some() =>
            {
                let function = self.symbol_function_values[symbol];
                let leaf = if matches!(abi, CallAbi::Ysa) {
                    self.gc_call_needs_result_storage(function)
                } else {
                    !*safepoint
                };
                self.set_gc_leaf_attribute(function, leaf);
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
            self.set_gc_leaf_attribute(
                llvm_function,
                self.gc_call_needs_result_storage(llvm_function),
            );
            self.symbol_function_values
                .insert(callee_symbol, llvm_function);
            return Ok(());
        }

        self.declare_missing_native_c_call_target(ty, params, *safepoint, callee_symbol)
    }

    fn declare_missing_native_c_call_target(
        &mut self,
        return_type: &Type,
        params: &[Type],
        safepoint: bool,
        callee_symbol: String,
    ) -> Result<(), BackendError> {
        let param_abi = params
            .iter()
            .map(|ty| self.lower_extern_param_abi(ExternAbiKind::NativeC, ty))
            .collect::<Result<Vec<_>, _>>()?;
        let mut param_types = param_abi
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
        let return_abi = self.lower_extern_return_abi(ExternAbiKind::NativeC, return_type)?;
        if matches!(return_abi, ExternReturnAbi::Indirect { .. }) {
            param_types.insert(
                0,
                self.context
                    .ptr_type(AddressSpace::default())
                    .as_basic_type_enum()
                    .into(),
            );
        }
        let fn_type = match return_abi {
            ExternReturnAbi::Direct(return_ty) => return_ty.fn_type(&param_types, false),
            ExternReturnAbi::Void | ExternReturnAbi::Indirect { .. } => {
                self.context.void_type().fn_type(&param_types, false)
            }
        };
        let llvm_function = self
            .module
            .add_function(callee_symbol.as_str(), fn_type, None);
        if let ExternReturnAbi::Indirect {
            aggregate_ty,
            align,
        } = return_abi
        {
            self.apply_sret_function_attributes(llvm_function, aggregate_ty, align)?;
        }
        self.set_gc_leaf_attribute(llvm_function, !safepoint);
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
}
