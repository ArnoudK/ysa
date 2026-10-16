//! Process environment state shared by hosted and kernel-direct startup.

use super::{AddressSpace, AtomicOrdering, BackendError, ModuleLowerer};
use inkwell::module::Linkage;

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    /// Exposes the process environment table through one ABI in hosted and
    /// kernel-direct programs.
    pub(super) fn define_environment_accessor(
        &mut self,
        kernel_direct: bool,
    ) -> Result<(), BackendError> {
        let Some(function) = self.module.get_function("ysa_environment_base") else {
            return Ok(());
        };
        if function.count_basic_blocks() != 0 {
            return Ok(());
        }
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let environment = if kernel_direct {
            self.define_kernel_environ_global()
        } else if let Some(environment) = self.module.get_global("environ") {
            environment
        } else {
            self.module
                .add_global(pointer_ty, Some(AddressSpace::default()), "environ")
        };
        function.set_linkage(Linkage::LinkOnceODR);
        let entry = self.context.append_basic_block(function, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let base = builder
            .build_load(pointer_ty, environment.as_pointer_value(), "environment")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_return(Some(&base))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.define_environment_lock()?;
        self.define_environment_unlock()?;
        self.define_environment_commit(environment)?;
        Ok(())
    }

    fn define_environment_lock(&mut self) -> Result<(), BackendError> {
        let Some(function) = self.module.get_function("ysa_environment_lock") else {
            return Ok(());
        };
        if function.count_basic_blocks() != 0 {
            return Ok(());
        }
        let i32_ty = self.context.i32_type();
        let lock = self.environment_lock_global();
        function.set_linkage(Linkage::LinkOnceODR);
        let entry = self.context.append_basic_block(function, "entry");
        let retry = self.context.append_basic_block(function, "retry");
        let acquired = self.context.append_basic_block(function, "acquired");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        builder
            .build_unconditional_branch(retry)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder.position_at_end(retry);
        let exchanged = builder
            .build_cmpxchg(
                lock.as_pointer_value(),
                i32_ty.const_zero(),
                i32_ty.const_int(1, false),
                AtomicOrdering::Acquire,
                AtomicOrdering::Monotonic,
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let succeeded = builder
            .build_extract_value(exchanged, 1, "lock_acquired")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        builder
            .build_conditional_branch(succeeded, acquired, retry)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder.position_at_end(acquired);
        builder
            .build_return(None)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn define_environment_unlock(&mut self) -> Result<(), BackendError> {
        let Some(function) = self.module.get_function("ysa_environment_unlock") else {
            return Ok(());
        };
        if function.count_basic_blocks() != 0 {
            return Ok(());
        }
        let lock = self.environment_lock_global();
        function.set_linkage(Linkage::LinkOnceODR);
        let entry = self.context.append_basic_block(function, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let store = builder
            .build_store(
                lock.as_pointer_value(),
                self.context.i32_type().const_zero(),
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        store
            .set_atomic_ordering(AtomicOrdering::Release)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_return(None)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn define_environment_commit(
        &mut self,
        environment: inkwell::values::GlobalValue<'ctx>,
    ) -> Result<(), BackendError> {
        let Some(function) = self.module.get_function("ysa_environment_commit") else {
            return Ok(());
        };
        if function.count_basic_blocks() != 0 {
            return Ok(());
        }
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let owned = if let Some(global) = self.module.get_global("ysa_environment_owned") {
            global
        } else {
            let global = self.module.add_global(
                pointer_ty,
                Some(AddressSpace::default()),
                "ysa_environment_owned",
            );
            global.set_linkage(Linkage::LinkOnceODR);
            global.set_initializer(&pointer_ty.const_null());
            global
        };
        let length_ty = self.context.i64_type();
        let owned_len = if let Some(global) = self.module.get_global("ysa_environment_owned_len") {
            global
        } else {
            let global = self
                .module
                .add_global(length_ty, None, "ysa_environment_owned_len");
            global.set_linkage(Linkage::LinkOnceODR);
            global.set_initializer(&length_ty.const_zero());
            global
        };
        function.set_linkage(Linkage::LinkOnceODR);
        let entry = self.context.append_basic_block(function, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let replacement = function
            .get_first_param()
            .ok_or_else(|| {
                BackendError::InvalidMir(
                    "ysa_environment_commit requires a replacement table".to_string(),
                )
            })?
            .into_pointer_value();
        let replacement_len = function
            .get_nth_param(1)
            .ok_or_else(|| {
                BackendError::InvalidMir(
                    "ysa_environment_commit requires a replacement length".into(),
                )
            })?
            .into_int_value();
        let previous_len_out = function
            .get_nth_param(2)
            .ok_or_else(|| {
                BackendError::InvalidMir(
                    "ysa_environment_commit requires a previous length output".into(),
                )
            })?
            .into_pointer_value();
        let previous = builder
            .build_load(pointer_ty, owned.as_pointer_value(), "previous_environment")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let previous_len = builder
            .build_load(
                length_ty,
                owned_len.as_pointer_value(),
                "previous_environment_length",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_store(previous_len_out, previous_len)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_store(environment.as_pointer_value(), replacement)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_store(owned.as_pointer_value(), replacement)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_store(owned_len.as_pointer_value(), replacement_len)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_return(Some(&previous))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn environment_lock_global(&self) -> inkwell::values::GlobalValue<'ctx> {
        if let Some(global) = self.module.get_global("ysa_environment_lock_word") {
            return global;
        }
        let i32_ty = self.context.i32_type();
        let global = self.module.add_global(
            i32_ty,
            Some(AddressSpace::default()),
            "ysa_environment_lock_word",
        );
        global.set_linkage(Linkage::LinkOnceODR);
        global.set_initializer(&i32_ty.const_zero());
        global
    }

    pub(super) fn define_kernel_environ_global(&mut self) -> inkwell::values::GlobalValue<'ctx> {
        if let Some(existing) = self.module.get_global("ysa_kernel_environ") {
            return existing;
        }
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let global = self.module.add_global(
            pointer_ty,
            Some(AddressSpace::default()),
            "ysa_kernel_environ",
        );
        global.set_linkage(Linkage::LinkOnceODR);
        global.set_initializer(&pointer_ty.const_null());
        global
    }
}
