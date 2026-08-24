//! //! Native entry wrapper for executables.

use super::{
    AttributeLoc, BackendError, BasicMetadataTypeEnum, BasicMetadataValueEnum, BasicType, Builder,
    ENTRY_WRAPPER_NAME, FunctionId, ModuleLowerer, PointerValue, Type, llvm_index,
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
