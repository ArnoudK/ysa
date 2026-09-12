//! //! Native entry wrapper for executables.

use super::{
    AddressSpace, AtomicOrdering, AttributeLoc, BackendError, BasicMetadataTypeEnum,
    BasicMetadataValueEnum, BasicType, Builder, ENTRY_WRAPPER_NAME, FunctionId, IntPredicate,
    ModuleLowerer, PointerValue, TargetArch, Type, llvm_index,
};
use inkwell::{
    module::Linkage,
    values::{BasicValueEnum, IntValue},
};

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    pub(super) fn define_entry_wrapper(&self) -> Result<(), BackendError> {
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
        // The C boundary uses scalars so host aggregate ABI rules cannot change it.
        let wrapper_param_types: Vec<BasicMetadataTypeEnum<'ctx>> = if main.param_count == 1 {
            vec![
                self.context.i64_type().into(),
                self.context.ptr_type(AddressSpace::default()).into(),
            ]
        } else {
            Vec::new()
        };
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
        let mut args: Vec<BasicMetadataValueEnum<'ctx>> = if main.param_count == 1 {
            let count = wrapper_function
                .get_nth_param(0)
                .ok_or_else(|| {
                    BackendError::InvalidMir("entry wrapper is missing argument count".to_string())
                })?
                .into_int_value();
            let data = wrapper_function
                .get_nth_param(1)
                .ok_or_else(|| {
                    BackendError::InvalidMir("entry wrapper is missing argument data".to_string())
                })?
                .into_pointer_value();
            vec![self.slice_aggregate(&builder, count, data)?.into()]
        } else {
            Vec::new()
        };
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

    pub(super) fn create_entry_gc_runtime(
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

    pub(super) fn register_entry_gc_thread(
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

    pub(super) fn cleanup_entry_gc_runtime(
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
}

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
        self.define_environment_commit(environment, kernel_direct)?;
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
        kernel_direct: bool,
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
        let free_name = if kernel_direct {
            crate::kernel_alloc::KERNEL_FREE_SYMBOL
        } else {
            "free"
        };
        let free = if let Some(function) = self.module.get_function(free_name) {
            function
        } else {
            self.module.add_function(
                free_name,
                self.context
                    .void_type()
                    .fn_type(&[pointer_ty.into()], false),
                None,
            )
        };
        function.set_linkage(Linkage::LinkOnceODR);
        let entry = self.context.append_basic_block(function, "entry");
        let release_old = self.context.append_basic_block(function, "release_old");
        let done = self.context.append_basic_block(function, "done");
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
        let previous = builder
            .build_load(pointer_ty, owned.as_pointer_value(), "previous_environment")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        builder
            .build_store(environment.as_pointer_value(), replacement)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_store(owned.as_pointer_value(), replacement)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let has_previous = builder
            .build_is_not_null(previous, "has_previous_environment")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_conditional_branch(has_previous, release_old, done)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder.position_at_end(release_old);
        builder
            .build_call(free, &[previous.into()], "")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_unconditional_branch(done)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder.position_at_end(done);
        builder
            .build_return(None)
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

    /// Emits kernel-direct startup: a small assembly `_start` stub walks the
    /// initial process stack (argc, argument pointers, terminator,
    /// environment pointers) and calls `ysa_kernel_main` with plain values;
    /// the rest of startup is ordinary IR that builds the argument slice,
    /// records the environment base, calls the entry wrapper, and terminates
    /// through the `exit_group` syscall (231 on one architecture, 94 on the other).
    #[expect(
        clippy::too_many_lines,
        reason = "startup walks argc/argv/envp and constructs the argument slice inline"
    )]
    pub(super) fn define_kernel_start(&mut self) -> Result<(), BackendError> {
        // Modules without `main` also skip the entry wrapper; only the module
        // that owns program startup emits `_start`.
        let Some(wrapper) = self.module.get_function(ENTRY_WRAPPER_NAME) else {
            return Ok(());
        };
        let wrapper_takes_arguments = wrapper.count_params() != 0;
        self.define_kernel_strlen()?;

        let i64_ty = self.context.i64_type();
        let i32_ty = self.context.i32_type();
        let i8_ty = self.context.i8_type();
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let usize_ty = self.pointer_sized_int_type()?;

        let main_fn = self.module.add_function(
            "ysa_kernel_main",
            i32_ty.fn_type(
                &[usize_ty.into(), pointer_ty.into(), pointer_ty.into()],
                false,
            ),
            None,
        );

        let environ_global = self.define_kernel_environ_global();

        let entry = self.context.append_basic_block(main_fn, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let params: Vec<_> = main_fn.get_param_iter().collect();
        let argc = params[0].into_int_value();
        let arguments_array = params[1].into_pointer_value();
        let environment = params[2].into_pointer_value();

        builder
            .build_store(environ_global.as_pointer_value(), environment)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        let mut status: IntValue<'ctx> = i32_ty.const_zero();
        if wrapper_takes_arguments {
            let calloc = self
                .module
                .get_function(crate::kernel_alloc::KERNEL_CALLOC_SYMBOL)
                .ok_or_else(|| {
                    BackendError::InvalidMir(
                        "kernel-direct startup requires the kernel allocator".to_string(),
                    )
                })?;
            let one = i64_ty.const_int(1, false);

            // The program name precedes the arguments. Linux normally supplies
            // it, but keep argc == 0 deterministic instead of underflowing.
            let decremented_count = builder
                .build_int_sub(argc, one, "argument_count")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let has_program_name = builder
                .build_int_compare(
                    IntPredicate::UGT,
                    argc,
                    i64_ty.const_zero(),
                    "has_program_name",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let count = builder
                .build_select(
                    has_program_name,
                    decremented_count,
                    i64_ty.const_zero(),
                    "argument_count_safe",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_int_value();
            let byte_count = builder
                .build_int_mul(count, i64_ty.const_int(16, false), "slice_bytes")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let strings_buffer = builder
                .build_call(calloc, &[byte_count.into(), one.into()], "strings_buffer")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .try_as_basic_value()
                .basic()
                .ok_or_else(|| BackendError::InvalidMir("kernel calloc produced no value".into()))?
                .into_pointer_value();

            // Skip the program name; the slice mirrors the C shim behavior.
            let arguments_base = unsafe {
                builder
                    .build_gep(pointer_ty, arguments_array, &[one], "arguments_base")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
            };

            let index_alloca = builder
                .build_alloca(i64_ty, "index")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            builder
                .build_store(index_alloca, i64_ty.const_zero())
                .map_err(|error| BackendError::Llvm(error.to_string()))?;

            let fill_header = self.context.append_basic_block(main_fn, "fill_header");
            let fill_body = self.context.append_basic_block(main_fn, "fill_body");
            let fill_done = self.context.append_basic_block(main_fn, "fill_done");

            builder
                .build_unconditional_branch(fill_header)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;

            builder.position_at_end(fill_header);
            let current_index = builder
                .build_load(i64_ty, index_alloca, "current_index")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_int_value();
            let more_to_fill = builder
                .build_int_compare(IntPredicate::ULT, current_index, count, "more")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            builder
                .build_conditional_branch(more_to_fill, fill_body, fill_done)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;

            builder.position_at_end(fill_body);
            let slot_offset = builder
                .build_int_mul(current_index, i64_ty.const_int(16, false), "slot_offset")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let slot = unsafe {
                builder
                    .build_gep(i8_ty, strings_buffer, &[slot_offset], "slot")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
            };
            let argument_slot = unsafe {
                builder
                    .build_gep(
                        pointer_ty,
                        arguments_base,
                        &[current_index],
                        "argument_slot",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
            };
            let argument = builder
                .build_load(pointer_ty, argument_slot, "argument_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_pointer_value();

            let next_index = builder
                .build_int_add(current_index, one, "next_index")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            builder
                .build_store(index_alloca, next_index)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;

            let strlen_fn = self
                .module
                .get_function(crate::kernel_alloc::KERNEL_STRLEN_SYMBOL)
                .ok_or_else(|| BackendError::InvalidMir("missing kernel strlen".to_string()))?;
            let string_length = builder
                .build_call(strlen_fn, &[argument.into()], "string_length")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .try_as_basic_value()
                .basic()
                .ok_or_else(|| BackendError::InvalidMir("kernel strlen produced no value".into()))?
                .into_int_value();

            builder
                .build_store(slot, string_length)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let eight = builder
                .build_int_add(slot_offset, i64_ty.const_int(8, false), "plus_eight")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let ptr_slot = unsafe {
                builder
                    .build_gep(i8_ty, strings_buffer, &[eight], "ptr_slot")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
            };
            builder
                .build_store(ptr_slot, argument)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;

            builder
                .build_unconditional_branch(fill_header)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;

            builder.position_at_end(fill_done);
            let call = builder
                .build_call(wrapper, &[count.into(), strings_buffer.into()], "main_call")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let value = call
                .try_as_basic_value()
                .basic()
                .ok_or_else(|| BackendError::InvalidMir("main call produced no value".into()))?
                .into_int_value();
            status = Self::kernel_exit_status(&builder, value, i32_ty)?;
        } else {
            // The wrapper returns main's value directly for scalar returns.
            let call = builder
                .build_call(wrapper, &[], "main_call")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            if let Some(value) = call.try_as_basic_value().basic() {
                let value = value.into_int_value();
                status = Self::kernel_exit_status(&builder, value, i32_ty)?;
            }
        }

        let status_wide = builder
            .build_int_z_extend(status, i64_ty, "status_wide")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.call_exit_group(&builder, status_wide)?;
        builder
            .build_unreachable()
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn kernel_exit_status(
        builder: &Builder<'ctx>,
        value: IntValue<'ctx>,
        i32_ty: inkwell::types::IntType<'ctx>,
    ) -> Result<IntValue<'ctx>, BackendError> {
        match value.get_type().get_bit_width() {
            1 => builder
                .build_select(
                    value,
                    i32_ty.const_zero(),
                    i32_ty.const_int(1, false),
                    "bool_status",
                )
                .map(|status| status.into_int_value())
                .map_err(|error| BackendError::Llvm(error.to_string())),
            width if width > 32 => builder
                .build_int_truncate(value, i32_ty, "status_trunc")
                .map_err(|error| BackendError::Llvm(error.to_string())),
            _ => builder
                .build_int_z_extend_or_bit_cast(value, i32_ty, "status_widen")
                .map_err(|error| BackendError::Llvm(error.to_string())),
        }
    }

    /// Emits module-level assembly and, in kernel mode, the architecture-specific
    /// `_start` stub that forwards the initial stack layout into `ysa_kernel_main`.
    pub(super) fn define_global_asm(&mut self, kernel_start: bool) -> Result<(), BackendError> {
        let mut lines: Vec<&str> = self.mir.global_asm.iter().map(String::as_str).collect();
        if !kernel_start {
            self.module.set_inline_assembly(&lines.join("\n"));
            return Ok(());
        }
        // Only the module that owns program startup (the one with `main`)
        // defines `_start`.
        if self.module.get_function(ENTRY_WRAPPER_NAME).is_none() {
            self.module.set_inline_assembly(&lines.join("\n"));
            return Ok(());
        }
        let start_lines: &[&str] = match self.target.arch() {
            TargetArch::X86_64 => &[
                ".text",
                ".globl _start",
                ".type _start,@function",
                "_start:",
                "xor %ebp, %ebp",
                "mov (%rsp), %rdi",
                "lea 8(%rsp), %rsi",
                "lea 16(%rsp,%rdi,8), %rdx",
                "and $-16, %rsp",
                "call ysa_kernel_main",
                "hlt",
            ],
            TargetArch::Aarch64 => &[
                ".text",
                ".globl _start",
                ".type _start,@function",
                "_start:",
                "ldr x0, [sp]",
                "add x1, sp, 8",
                "add x2, x1, x0, lsl #3",
                "add x2, x2, 8",
                "bl ysa_kernel_main",
                "brk #0",
            ],
            TargetArch::None => {
                return Err(BackendError::Unsupported(
                    "kernel-direct startup requires a native target".to_string(),
                ));
            }
        };
        lines.extend_from_slice(start_lines);
        self.module.set_inline_assembly(&lines.join("\n"));
        Ok(())
    }

    fn define_kernel_environ_global(&mut self) -> inkwell::values::GlobalValue<'ctx> {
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

    fn slice_aggregate(
        &self,
        builder: &Builder<'ctx>,
        length: IntValue<'ctx>,
        data: PointerValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let slice_ty = self.context.struct_type(
            &[
                self.context.i64_type().into(),
                self.context.ptr_type(AddressSpace::default()).into(),
            ],
            false,
        );
        let aggregate = slice_ty.get_undef();
        let with_length = builder
            .build_insert_value(aggregate, length, 0, "slice_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let with_data = builder
            .build_insert_value(with_length, data, 1, "slice_data")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(with_data.into_struct_value().into())
    }
}
