//! //! GC runtime declarations and allocator wrappers.

use super::{
    AddressSpace, BackendError, FunctionType, FunctionValue, ModuleLowerer, PointerValue,
    StructType, Type, gc_address_space, module_uses_gc, type_contains_gc_trace_edges,
};

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    pub(super) fn module_uses_gc(&self) -> bool {
        module_uses_gc(self.mir)
    }

    pub(super) fn allocator_struct_type(&self) -> StructType<'ctx> {
        self.context.struct_type(
            &[
                self.context.i8_type().into(),
                self.context.ptr_type(AddressSpace::default()).into(),
            ],
            false,
        )
    }

    pub(super) fn declare_cached_function(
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

    pub(super) fn define_gc_safepoint_poll(&mut self) -> Result<(), BackendError> {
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

    pub(super) fn declare_gc_alloc_wrapper(&mut self) -> Result<(), BackendError> {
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

    pub(super) fn declare_gc_realloc_wrapper(&mut self) -> Result<(), BackendError> {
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

    pub(super) fn define_gc_alloc_wrapper(&mut self) -> Result<(), BackendError> {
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

    pub(super) fn define_gc_realloc_wrapper(&mut self) -> Result<(), BackendError> {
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

    pub(super) fn declare_runtime_gc_alloc_raw(&mut self) -> Result<(), BackendError> {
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

    pub(super) fn declare_runtime_gc_realloc_raw(&mut self) -> Result<(), BackendError> {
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

    pub(super) fn declare_runtime_arena_alloc_raw(&mut self) -> Result<(), BackendError> {
        let usize_ty = self.pointer_sized_int_type()?;
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = ptr_ty.fn_type(&[usize_ty.into(), usize_ty.into()], false);
        let name = if self.kernel_allocators {
            "ysa_kernel_arena_alloc_raw"
        } else {
            "ysa_arena_alloc_raw"
        };
        self.declare_cached_function(name, fn_type, true);
        Ok(())
    }

    pub(super) fn declare_libc_calloc(&mut self) -> Result<(), BackendError> {
        let usize_ty = self.pointer_sized_int_type()?;
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = ptr_ty.fn_type(&[usize_ty.into(), usize_ty.into()], false);
        let name = if self.kernel_allocators {
            "ysa_kernel_calloc_raw"
        } else {
            "calloc"
        };
        self.declare_cached_function(name, fn_type, true);
        Ok(())
    }

    pub(super) fn declare_libc_free(&mut self) {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self.context.void_type().fn_type(&[ptr_ty.into()], false);
        let name = if self.kernel_allocators {
            "ysa_kernel_free"
        } else {
            "free"
        };
        self.declare_cached_function(name, fn_type, true);
    }

    pub(super) fn declare_runtime_c_realloc_raw(&mut self) -> Result<(), BackendError> {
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
        let name = if self.kernel_allocators {
            "ysa_kernel_realloc_raw"
        } else {
            "ysa_c_realloc_raw"
        };
        self.declare_cached_function(name, fn_type, true);
        Ok(())
    }

    pub(super) fn declare_runtime_gc_mark_edge(&mut self) {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self
            .context
            .void_type()
            .fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
        self.declare_cached_function("ysa_gc_mark_edge", fn_type, true);
    }

    pub(super) fn gc_trace_callback_ptr(
        &self,
        ty: &Type,
    ) -> Result<PointerValue<'ctx>, BackendError> {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        if !type_contains_gc_trace_edges(ty, self.mir) {
            return Ok(ptr_ty.const_zero());
        }
        let function = self.ensure_gc_trace_function(ty)?;
        Ok(function.as_global_value().as_pointer_value())
    }

    pub(super) fn declare_runtime_gc_safepoint_poll(&mut self) {
        let fn_type = self.context.void_type().fn_type(&[], false);
        self.declare_cached_function("ysa_gc_safepoint_poll", fn_type, false);
    }

    pub(super) fn declare_runtime_gc_exit_managed(&mut self) {
        let fn_type = self.context.void_type().fn_type(&[], false);
        self.declare_cached_function("ysa_gc_exit_managed", fn_type, true);
    }

    pub(super) fn declare_runtime_gc_enter_managed(&mut self) {
        let fn_type = self.context.void_type().fn_type(&[], false);
        self.declare_cached_function("ysa_gc_enter_managed", fn_type, true);
    }

    pub(super) fn declare_runtime_gc_begin_unsafe_ffi(&mut self) {
        let fn_type = self.context.void_type().fn_type(&[], false);
        self.declare_cached_function("ysa_gc_begin_unsafe_ffi", fn_type, true);
    }

    pub(super) fn declare_runtime_gc_end_unsafe_ffi(&mut self) {
        let fn_type = self.context.void_type().fn_type(&[], false);
        self.declare_cached_function("ysa_gc_end_unsafe_ffi", fn_type, true);
    }

    pub(super) fn declare_runtime_gc_write_barrier(&mut self) {
        let raw_ptr = self.context.ptr_type(AddressSpace::default());
        let gc_ptr = self.context.ptr_type(AddressSpace::from(1u16));
        let fn_type = self
            .context
            .void_type()
            .fn_type(&[raw_ptr.into(), gc_ptr.into()], false);
        self.declare_cached_function("ysa_gc_write_barrier", fn_type, true);
    }

    pub(super) fn declare_runtime_gc_collect(&mut self) -> Result<(), BackendError> {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self
            .pointer_sized_int_type()?
            .fn_type(&[ptr_ty.into()], false);
        self.declare_cached_function("ysa_gc_collect", fn_type, false);
        Ok(())
    }
    pub(super) fn declare_runtime_gc_register_current_thread(&mut self) {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self.context.void_type().fn_type(&[ptr_ty.into()], false);
        self.declare_cached_function("ysa_gc_register_current_thread", fn_type, false);
    }

    pub(super) fn declare_runtime_gc_unregister_current_thread(&mut self) {
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self.context.void_type().fn_type(&[ptr_ty.into()], false);
        self.declare_cached_function("ysa_gc_unregister_current_thread", fn_type, false);
    }
}
