//! GC runtime declarations and typed root visitors.

use super::{
    AddressSpace, BackendError, FunctionType, FunctionValue, ModuleLowerer, PointerValue, Type,
    type_contains_gc_trace_edges,
};

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    pub(super) fn declare_runtime_gc_roots(&mut self) {
        let ptr = self.context.ptr_type(AddressSpace::default());
        let signature = self.context.void_type().fn_type(&[ptr.into()], false);
        self.declare_cached_function("ysa_gc_root_push", signature, true);
        self.declare_cached_function("ysa_gc_root_pop", signature, true);
    }

    pub(super) fn module_uses_gc(&self) -> bool {
        self.mir.uses_gc()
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
        let fn_type = self
            .context
            .void_type()
            .fn_type(&[raw_ptr.into(), raw_ptr.into()], false);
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
