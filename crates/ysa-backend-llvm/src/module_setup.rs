//! `ModuleLowerer` construction, declaration passes, and struct definition.

use std::{ffi::CString, num::NonZeroU32};

use inkwell::{
    GlobalVisibility,
    llvm_sys::{
        LLVMLinkage, LLVMVisibility,
        core::{LLVMAddAlias2, LLVMSetLinkage, LLVMSetVisibility},
    },
    module::Linkage,
    types::AsTypeRef,
    values::AsValueRef,
};

use super::{
    AddressSpace, AggregateType, AllocatorKind, BackendError, BasicMetadataTypeEnum, BasicType,
    Builder, CallTarget, Constant, Context, FunctionId, FunctionLowerer, FunctionValue, HashMap,
    MirAggregateKind, MirFunction, MirModule, Module, ModuleLowerer, Operand, RefCell, Rvalue,
    Statement, StructType, Target, TargetData, create_debug_info, function_uses_gc, llvm_index,
};

impl<'ctx, 'mir, 'm> ModuleLowerer<'ctx, 'mir, 'm> {
    pub(super) fn new(
        context: &'ctx Context,
        builder: Builder<'ctx>,
        module: &'m Module<'ctx>,
        mir: &'mir MirModule,
        target: Target,
        kernel_allocators: bool,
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
            kernel_allocators,
            target_data: TargetData::create(&module.get_data_layout().as_str().to_string_lossy()),
            debug,
            debug_aggregate_types: RefCell::new(HashMap::new()),
            gc_trace_functions: RefCell::new(HashMap::new()),
            assertion_writer: std::cell::Cell::new(None),
            assertion_integer_writer: std::cell::Cell::new(None),
            struct_types,
            mir_function_values: Vec::new(),
            symbol_function_values: HashMap::new(),
        }
    }

    #[expect(
        clippy::unused_self,
        reason = "this query belongs to the module-lowering policy interface"
    )]
    pub(super) fn function_uses_gc_hidden_param(&self, function: &MirFunction) -> bool {
        function_uses_gc(function)
    }

    pub(super) fn function_id_uses_gc_hidden_param(
        &self,
        id: FunctionId,
    ) -> Result<bool, BackendError> {
        self.mir
            .function(id)
            .map(function_uses_gc)
            .ok_or_else(|| BackendError::InvalidMir(format!("unknown MIR function `{id:?}`")))
    }

    pub(super) fn struct_type_for_aggregate(
        &self,
        aggregate: &AggregateType,
    ) -> Option<StructType<'ctx>> {
        let key = self.mir.structs.key_for_aggregate(aggregate)?;
        self.struct_types.get(key).copied()
    }

    pub(super) fn mir_function_value(
        &self,
        id: FunctionId,
    ) -> Result<FunctionValue<'ctx>, BackendError> {
        self.mir_function_values
            .get(id.0 as usize)
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir(format!("missing declared MIR function `{id:?}`"))
            })
    }

    pub(super) fn call_target_function(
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
    pub(super) fn function_symbol_name(&self, function: &MirFunction) -> String {
        function.export.as_ref().map_or_else(
            || function.canonical_path.mangle(),
            |export| {
                if native_export_uses_direct_definition(export) {
                    export.symbol.clone()
                } else {
                    function.canonical_path.mangle()
                }
            },
        )
    }

    pub(super) fn call_target_display(&self, target: &CallTarget) -> Result<String, BackendError> {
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

    pub(super) fn call_target_uses_gc_hidden_param(
        &self,
        target: &CallTarget,
    ) -> Result<bool, BackendError> {
        match target {
            CallTarget::Function(id) => self.function_id_uses_gc_hidden_param(*id),
            CallTarget::Extern(_) => Ok(false),
        }
    }

    pub(super) fn declare_functions(&mut self) -> Result<(), BackendError> {
        self.mir_function_values.clear();
        self.declare_mir_functions()?;
        self.declare_native_export_wrappers()?;
        for function in &self.mir.functions {
            for block in &function.blocks {
                for statement in &block.statements {
                    let (Statement::Assign { value, .. } | Statement::Eval { value, .. }) =
                        statement
                    else {
                        continue;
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
                    if matches!(value, Rvalue::GcJoin { .. }) {
                        self.declare_runtime_gc_join_thread();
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

    fn declare_mir_functions(&mut self) -> Result<(), BackendError> {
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
            self.configure_mir_function(function, llvm_function)?;
            if function
                .export
                .as_ref()
                .is_some_and(native_export_uses_direct_definition)
            {
                self.record_export_symbols(function, llvm_function);
            }
            self.mir_function_values.push(llvm_function);
        }
        Ok(())
    }

    pub(super) fn record_export_symbols(
        &mut self,
        function: &MirFunction,
        llvm_function: FunctionValue<'ctx>,
    ) {
        let Some(export) = &function.export else {
            return;
        };
        self.symbol_function_values
            .insert(export.symbol.clone(), llvm_function);
        for alias in &export.aliases {
            self.symbol_function_values
                .insert(alias.clone(), llvm_function);
        }
    }

    fn configure_mir_function(
        &self,
        function: &ysa_mir::MirFunction,
        llvm_function: inkwell::values::FunctionValue<'ctx>,
    ) -> Result<(), BackendError> {
        if function
            .export
            .as_ref()
            .is_some_and(|export| !native_export_uses_direct_definition(export))
        {
            llvm_function.set_linkage(Linkage::Internal);
        }
        if let Some(export) = function
            .export
            .as_ref()
            .filter(|export| native_export_uses_direct_definition(export))
        {
            self.configure_export_symbol(export, llvm_function)?;
        }
        let requires_gc = function_requires_gc_statepoints(function) || function_uses_gc(function);
        let has_inline_asm = function_contains_inline_asm(function);
        if self.module_uses_gc() || requires_gc {
            llvm_function.set_gc("statepoint-example");
            self.set_gc_stack_walk_attributes(llvm_function);
            if has_inline_asm {
                self.set_noinline_attribute(llvm_function);
            }
        } else {
            self.set_gc_leaf_attribute(llvm_function, true);
            if self.module_uses_gc() || has_inline_asm {
                self.set_gc_stack_walk_attributes(llvm_function);
            }
            if has_inline_asm {
                self.set_noinline_attribute(llvm_function);
            }
        }
        Ok(())
    }

    pub(super) fn configure_export_symbol(
        &self,
        export: &ysa_mir::MirExport,
        llvm_function: FunctionValue<'ctx>,
    ) -> Result<(), BackendError> {
        if self.target.os() == ysa_target::TargetOs::Windows && !export.hidden {
            llvm_function
                .as_global_value()
                .set_dll_storage_class(inkwell::DLLStorageClass::Export);
        }
        if export.weak {
            llvm_function.set_linkage(Linkage::WeakAny);
        }
        if export.hidden {
            llvm_function
                .as_global_value()
                .set_visibility(GlobalVisibility::Hidden);
        }
        llvm_function.set_section(export.section.as_deref());
        self.define_export_aliases(export, llvm_function)
    }

    fn define_export_aliases(
        &self,
        export: &ysa_mir::MirExport,
        llvm_function: FunctionValue<'ctx>,
    ) -> Result<(), BackendError> {
        for alias in &export.aliases {
            let alias_name = CString::new(alias.as_str()).map_err(|_| {
                BackendError::InvalidMir(format!("native alias `{alias}` contains a null byte"))
            })?;
            // SAFETY: the module, function type, and aliasee belong to this LLVM
            // context, and `alias_name` remains alive for the duration of the C call.
            let llvm_alias = unsafe {
                LLVMAddAlias2(
                    self.module.as_mut_ptr(),
                    llvm_function.get_type().as_type_ref(),
                    0,
                    llvm_function.as_value_ref(),
                    alias_name.as_ptr(),
                )
            };
            if llvm_alias.is_null() {
                return Err(BackendError::Llvm(format!(
                    "LLVM failed to create native alias `{alias}`"
                )));
            }
            // SAFETY: `LLVMAddAlias2` returned a non-null global alias owned by
            // this module; LLVM permits linkage and visibility on global aliases.
            unsafe {
                if export.weak {
                    LLVMSetLinkage(llvm_alias, LLVMLinkage::LLVMWeakAnyLinkage);
                }
                if export.hidden {
                    LLVMSetVisibility(llvm_alias, LLVMVisibility::LLVMHiddenVisibility);
                }
            }
        }
        Ok(())
    }

    pub(super) fn define_structs(&mut self) -> Result<(), BackendError> {
        for (decl_id, shape) in self.mir.structs.iter() {
            let struct_type = self.struct_types.get(decl_id).copied().ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "missing LLVM struct placeholder for `{}`",
                    shape.name
                ))
            })?;
            if shape.kind == MirAggregateKind::Union {
                // Union storage is one max-width integer: members overlap at
                // offset zero and every member is a scalar no wider than the
                // storage, so loads and stores through bitcast pointers give
                // exact little-endian overlap semantics.
                let mut width = 8u32;
                for ty in &shape.field_types {
                    width = width.max(self.member_storage_width(ty)?);
                }
                let storage = self
                    .context
                    .custom_width_int_type(NonZeroU32::new(width).ok_or_else(|| {
                        BackendError::InvalidMir("union storage width is zero".into())
                    })?)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                struct_type.set_body(&[storage.into()], false);
                continue;
            }
            let field_types = shape
                .field_types
                .iter()
                .map(|ty| self.lower_basic_type(ty))
                .collect::<Result<Vec<_>, _>>()?;
            struct_type.set_body(&field_types, false);
        }
        Ok(())
    }

    pub(super) fn lower_functions(&self) -> Result<(), BackendError> {
        for (index, function) in self.mir.functions.iter().enumerate() {
            let llvm_function =
                self.mir_function_value(FunctionId(llvm_index(index, "MIR function index")?))?;
            let mut lowerer = FunctionLowerer::new(self, function, llvm_function)?;
            lowerer.lower()?;
        }
        Ok(())
    }
}

pub(super) fn native_export_uses_direct_definition(export: &ysa_mir::MirExport) -> bool {
    export.symbol == "_start" || export.aliases.iter().any(|alias| alias == "_start")
}

fn function_contains_inline_asm(function: &ysa_mir::MirFunction) -> bool {
    function.blocks.iter().any(|block| {
        block
            .statements
            .iter()
            .any(|statement| matches!(statement, Statement::Asm { .. }))
    })
}

fn function_requires_gc_statepoints(function: &ysa_mir::MirFunction) -> bool {
    function.return_type.uses_gc_managed_refs()
        || function
            .locals
            .iter()
            .any(|local| local.ty.uses_gc_managed_refs())
        || function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                let value = match statement {
                    Statement::Assign { value, .. } | Statement::Eval { value, .. } => value,
                    Statement::Asm { .. } => return false,
                };
                value.result_type().uses_gc_managed_refs()
                    || matches!(
                        value,
                        Rvalue::GcEnable { .. }
                            | Rvalue::InitGc { .. }
                            | Rvalue::GcAllocator { .. }
                            | Rvalue::GcSpawn { .. }
                            | Rvalue::GcJoin { .. }
                            | Rvalue::Collect { .. }
                            | Rvalue::Call {
                                safepoint: true,
                                ..
                            }
                    )
            })
        })
}
