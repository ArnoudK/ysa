//! Statepoint calls use explicit storage for aggregate results.

use inkwell::{
    AddressSpace,
    module::Linkage,
    types::BasicTypeEnum,
    values::{BasicMetadataValueEnum, BasicValueEnum, FunctionValue},
};

use super::{BackendError, FunctionLowerer, ModuleLowerer};

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    pub(super) fn gc_call_needs_result_storage(&self, function: FunctionValue<'ctx>) -> bool {
        self.module_uses_gc()
            && matches!(
                function.get_type().get_return_type(),
                Some(BasicTypeEnum::StructType(_) | BasicTypeEnum::ArrayType(_))
            )
    }

    pub(super) fn gc_result_adapter(
        &self,
        function: FunctionValue<'ctx>,
    ) -> Result<FunctionValue<'ctx>, BackendError> {
        let name = format!("__ysa_gc_result.{}", function.get_name().to_string_lossy());
        if let Some(adapter) = self.module.get_function(&name) {
            return Ok(adapter);
        }
        let mut parameters = function.get_type().get_param_types();
        parameters.push(self.context.ptr_type(AddressSpace::default()).into());
        let adapter = self.module.add_function(
            &name,
            self.context.void_type().fn_type(&parameters, false),
            Some(Linkage::Internal),
        );
        self.set_gc_stack_walk_attributes(adapter);
        // LLVM statepoint lowering cannot reliably return aggregates directly.
        // Keep this frame intact so the caller's void statepoint records its live roots.
        self.set_noinline_attribute(adapter);
        let builder = self.context.create_builder();
        builder.position_at_end(self.context.append_basic_block(adapter, "entry"));
        let mut arguments = adapter.get_param_iter().collect::<Vec<_>>();
        let output = arguments
            .pop()
            .ok_or_else(|| {
                BackendError::InvalidMir("GC result adapter is missing its output parameter".into())
            })?
            .into_pointer_value();
        let arguments = arguments
            .into_iter()
            .map(BasicMetadataValueEnum::from)
            .collect::<Vec<_>>();
        let call = builder
            .build_call(function, &arguments, "result")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let result = call.try_as_basic_value().basic().ok_or_else(|| {
            BackendError::InvalidMir("GC result adapter called a function without a result".into())
        })?;
        builder
            .build_store(output, result)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_return(None)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(adapter)
    }
}

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    pub(super) fn lower_gc_aggregate_call(
        &mut self,
        function: FunctionValue<'ctx>,
        mut arguments: Vec<BasicMetadataValueEnum<'ctx>>,
        source: &ysa_mir::SourceInfo,
        symbol: &str,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let result_type = function.get_type().get_return_type().ok_or_else(|| {
            BackendError::InvalidMir("GC aggregate call has no return type".into())
        })?;
        let entry = self.llvm_function.get_first_basic_block().ok_or_else(|| {
            BackendError::InvalidMir("GC aggregate caller has no entry block".into())
        })?;
        let storage_builder = self.context().create_builder();
        if let Some(first) = entry.get_first_instruction() {
            storage_builder.position_before(&first);
        } else {
            storage_builder.position_at_end(entry);
        }
        // One result slot per call site, including calls inside loops.
        let output = storage_builder
            .build_alloca(result_type, "gc_call_result")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        arguments.push(output.into());
        let adapter = self.module.gc_result_adapter(function)?;
        let call = self
            .builder
            .build_call(adapter, &arguments, "")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.module
            .annotate_safepoint_callsite(call, self.function, source, symbol);
        self.builder
            .build_load(result_type, output, "gc_call_value")
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }
}
