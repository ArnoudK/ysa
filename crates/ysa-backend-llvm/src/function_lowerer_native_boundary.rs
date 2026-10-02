//! GC state transitions around calls into native code.

use inkwell::IntPredicate;

use super::{BackendError, FunctionLowerer};

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    pub(super) fn begin_native_call(
        &mut self,
        source: &ysa_mir::SourceInfo,
        unsafe_borrow: bool,
    ) -> Result<(), BackendError> {
        if !self.module.module_uses_gc() {
            return Ok(());
        }
        let continuation = self.branch_on_gc_registration("ffi_exit")?;
        let poll = self.runtime_hook("ysa_gc_safepoint_poll", "GC root-capture poll")?;
        let poll_call = self
            .builder
            .build_call(poll, &[], "ffi_root_capture")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.module.annotate_safepoint_callsite(
            poll_call,
            self.function,
            source,
            "native-call root capture",
        );
        self.call_runtime_hook("ysa_gc_exit_managed", "ffi_exit_managed")?;
        if unsafe_borrow {
            self.call_runtime_hook("ysa_gc_begin_unsafe_ffi", "ffi_begin_unsafe")?;
        }
        self.finish_optional_transition(continuation)
    }

    pub(super) fn end_native_call(&mut self, unsafe_borrow: bool) -> Result<(), BackendError> {
        if !self.module.module_uses_gc() {
            return Ok(());
        }
        let continuation = self.branch_on_gc_registration("ffi_enter")?;
        // Re-enter managed code while the unsafe borrow still excludes collection. Native
        // allocation results are then safe to publish into typed roots before the next poll.
        self.call_runtime_hook("ysa_gc_enter_managed", "ffi_enter_managed")?;
        if unsafe_borrow {
            self.call_runtime_hook("ysa_gc_end_unsafe_ffi", "ffi_end_unsafe")?;
        }
        self.finish_optional_transition(continuation)
    }

    fn branch_on_gc_registration(
        &mut self,
        name: &str,
    ) -> Result<inkwell::basic_block::BasicBlock<'ctx>, BackendError> {
        let registered = self.runtime_hook(
            "ysa_gc_current_thread_is_registered",
            "GC thread-registration query",
        )?;
        let registered = self
            .builder
            .build_call(registered, &[], "gc_thread_registered")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| {
                BackendError::InvalidMir("GC registration query returned no value".into())
            })?
            .into_int_value();
        let is_registered = self
            .builder
            .build_int_compare(
                IntPredicate::NE,
                registered,
                registered.get_type().const_zero(),
                "gc_thread_is_registered",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let transition = self
            .context()
            .append_basic_block(self.llvm_function, &format!("{name}_registered"));
        let continuation = self
            .context()
            .append_basic_block(self.llvm_function, &format!("{name}_done"));
        self.builder
            .build_conditional_branch(is_registered, transition, continuation)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder.position_at_end(transition);
        Ok(continuation)
    }

    fn finish_optional_transition(
        &mut self,
        continuation: inkwell::basic_block::BasicBlock<'ctx>,
    ) -> Result<(), BackendError> {
        self.builder
            .build_unconditional_branch(continuation)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder.position_at_end(continuation);
        Ok(())
    }

    fn runtime_hook(
        &self,
        symbol: &str,
        description: &str,
    ) -> Result<inkwell::values::FunctionValue<'ctx>, BackendError> {
        self.module
            .symbol_function_values
            .get(symbol)
            .copied()
            .ok_or_else(|| BackendError::InvalidMir(format!("missing {description} `{symbol}`")))
    }

    fn call_runtime_hook(&self, symbol: &str, name: &str) -> Result<(), BackendError> {
        let hook = self.runtime_hook(symbol, "GC runtime hook")?;
        self.builder
            .build_call(hook, &[], name)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }
}
