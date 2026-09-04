//! C-ABI wrappers for explicitly exported YSA procedures.

use inkwell::{
    AddressSpace,
    types::{BasicMetadataTypeEnum, BasicType, FunctionType},
    values::BasicMetadataValueEnum,
};
use ysa_sema::Type;

use crate::{
    BackendError, ExternAbiKind, ExternParamAbi, ExternReturnAbi, MirFunction, ModuleLowerer,
    module_setup::native_export_uses_direct_definition,
};

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    pub(super) fn declare_native_export_wrappers(&mut self) -> Result<(), BackendError> {
        for index in 0..self.mir.functions.len() {
            let function = &self.mir.functions[index];
            let Some(export) = function
                .export
                .as_ref()
                .filter(|export| !native_export_uses_direct_definition(export))
            else {
                continue;
            };
            let (fn_type, return_abi) = self.native_export_signature(function)?;
            let wrapper = if let Some(existing) = self.module.get_function(&export.symbol) {
                if existing.get_type() != fn_type {
                    return Err(BackendError::InvalidMir(format!(
                        "native export `{}` conflicts with an incompatible declaration",
                        export.symbol
                    )));
                }
                existing
            } else {
                self.module.add_function(&export.symbol, fn_type, None)
            };
            if let ExternReturnAbi::Indirect {
                aggregate_ty,
                align,
            } = return_abi
            {
                self.apply_sret_function_attributes(wrapper, aggregate_ty, align)?;
            }
            self.symbol_function_values
                .insert(export.symbol.clone(), wrapper);
            for alias in &export.aliases {
                self.symbol_function_values.insert(alias.clone(), wrapper);
            }
        }
        Ok(())
    }

    pub(super) fn define_native_export_wrappers(&self) -> Result<(), BackendError> {
        for (index, function) in self.mir.functions.iter().enumerate() {
            let Some(export) = function
                .export
                .as_ref()
                .filter(|export| !native_export_uses_direct_definition(export))
            else {
                continue;
            };
            let wrapper = self.module.get_function(&export.symbol).ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "native export wrapper `{}` was not declared",
                    export.symbol
                ))
            })?;
            if wrapper.count_basic_blocks() != 0 {
                return Err(BackendError::InvalidMir(format!(
                    "native export wrapper `{}` is already defined",
                    export.symbol
                )));
            }
            let internal = self.mir_function_value(crate::FunctionId(
                u32::try_from(index).map_err(|_| {
                    BackendError::InvalidMir("native export function index exceeds u32".to_string())
                })?,
            ))?;
            self.define_native_export_wrapper(function, wrapper, internal)?;
            self.configure_export_symbol(export, wrapper)?;
        }
        Ok(())
    }

    fn native_export_signature(
        &self,
        function: &MirFunction,
    ) -> Result<(FunctionType<'ctx>, ExternReturnAbi<'ctx>), BackendError> {
        let mut params = function
            .locals
            .iter()
            .take(function.param_count)
            .map(|local| {
                match self.lower_extern_param_abi(ExternAbiKind::NativeC, &local.ty)? {
                    ExternParamAbi::Direct(ty) => Ok(BasicMetadataTypeEnum::from(ty)),
                    ExternParamAbi::Split { .. } => Err(BackendError::Unsupported(format!(
                        "native export `{}` has an aggregate parameter; aggregate C definition parameters are not supported yet",
                        function.name
                    ))),
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        let return_abi =
            self.lower_extern_return_abi(ExternAbiKind::NativeC, &function.return_type)?;
        if matches!(return_abi, ExternReturnAbi::Indirect { .. }) {
            params.insert(
                0,
                self.context
                    .ptr_type(AddressSpace::default())
                    .as_basic_type_enum()
                    .into(),
            );
        }
        let fn_type = match return_abi {
            ExternReturnAbi::Direct(ty) => ty.fn_type(&params, false),
            ExternReturnAbi::Void | ExternReturnAbi::Indirect { .. } => {
                self.context.void_type().fn_type(&params, false)
            }
        };
        Ok((fn_type, return_abi))
    }

    fn define_native_export_wrapper(
        &self,
        function: &MirFunction,
        wrapper: inkwell::values::FunctionValue<'ctx>,
        internal: inkwell::values::FunctionValue<'ctx>,
    ) -> Result<(), BackendError> {
        let (_, return_abi) = self.native_export_signature(function)?;
        let entry = self.context.append_basic_block(wrapper, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let param_offset = usize::from(matches!(return_abi, ExternReturnAbi::Indirect { .. }));
        let mut args = Vec::with_capacity(function.param_count);
        for index in 0..function.param_count {
            let wrapper_param = wrapper
                .get_nth_param(crate::llvm_index(
                    index + param_offset,
                    "native export parameter",
                )?)
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "native export `{}` is missing parameter {index}",
                        function.name
                    ))
                })?;
            let internal_param = internal
                .get_nth_param(crate::llvm_index(index, "internal export parameter")?)
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "internal procedure `{}` is missing parameter {index}",
                        function.name
                    ))
                })?;
            if wrapper_param.get_type() != internal_param.get_type() {
                return Err(BackendError::Unsupported(format!(
                    "native export `{}` parameter {index} requires an ABI conversion that is not supported yet",
                    function.name
                )));
            }
            args.push(BasicMetadataValueEnum::from(wrapper_param));
        }
        let call = builder
            .build_call(internal, &args, "ysa_export_call")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        match return_abi {
            ExternReturnAbi::Void => builder
                .build_return(None)
                .map(|_| ())
                .map_err(|error| BackendError::Llvm(error.to_string())),
            ExternReturnAbi::Direct(abi_ty) => {
                let value = call.try_as_basic_value().basic().ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "native export `{}` did not produce a return value",
                        function.name
                    ))
                })?;
                let value = if matches!(function.return_type, Type::Aggregate(_)) {
                    self.reinterpret_aggregate_prefix(&builder, value, abi_ty, "c_export_return")?
                } else if value.get_type() == abi_ty {
                    value
                } else {
                    return Err(BackendError::Unsupported(format!(
                        "native export `{}` requires an unsupported scalar return conversion",
                        function.name
                    )));
                };
                builder
                    .build_return(Some(&value))
                    .map(|_| ())
                    .map_err(|error| BackendError::Llvm(error.to_string()))
            }
            ExternReturnAbi::Indirect { aggregate_ty, .. } => {
                let destination = wrapper
                    .get_nth_param(0)
                    .ok_or_else(|| {
                        BackendError::InvalidMir(format!(
                            "native export `{}` is missing its hidden return pointer",
                            function.name
                        ))
                    })?
                    .into_pointer_value();
                let value = call.try_as_basic_value().basic().ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "native export `{}` did not produce an aggregate return value",
                        function.name
                    ))
                })?;
                if value.get_type() != aggregate_ty {
                    return Err(BackendError::InvalidMir(format!(
                        "native export `{}` aggregate return type does not match its sret type",
                        function.name
                    )));
                }
                builder
                    .build_store(destination, value)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                builder
                    .build_return(None)
                    .map(|_| ())
                    .map_err(|error| BackendError::Llvm(error.to_string()))
            }
        }
    }
}
