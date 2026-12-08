//! C-ABI entry points for YSA procedures that native code calls: explicit
//! exports, and procedures passed to C as callbacks. An entry point has the
//! procedure's native C signature; it converts each argument from the C ABI to
//! YSA's own calling convention, calls the procedure, and converts the result
//! back. Native code never calls a YSA procedure directly, because the two
//! conventions pass aggregates differently.

use inkwell::{
    AddressSpace,
    builder::Builder,
    module::Linkage,
    types::{BasicMetadataTypeEnum, BasicType, FunctionType},
    values::{BasicMetadataValueEnum, BasicValueEnum, FunctionValue},
};
use ysa_mir::{CallAbi, Constant, Operand, Rvalue, Statement};
use ysa_sema::Type;

use crate::{
    BackendError, ExternAbiKind, ExternParamAbi, ExternReturnAbi, FunctionId, MirFunction,
    ModuleLowerer, module_setup::native_export_uses_direct_definition,
};

/// The native C signature of one entry point.
struct NativeEntrySignature<'ctx> {
    fn_type: FunctionType<'ctx>,
    params: Vec<ExternParamAbi<'ctx>>,
    return_abi: ExternReturnAbi<'ctx>,
}

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    /// Declares an entry point for every exported procedure and every
    /// procedure passed to C as a callback.
    pub(super) fn declare_native_entries(&mut self) -> Result<(), BackendError> {
        self.native_callback_entries = vec![None; self.mir.functions.len()];
        for index in 0..self.mir.functions.len() {
            let function = &self.mir.functions[index];
            let Some(export) = function
                .export
                .as_ref()
                .filter(|export| !native_export_uses_direct_definition(export))
            else {
                continue;
            };
            let signature = self.native_entry_signature(function)?;
            let entry = if let Some(existing) = self.module.get_function(&export.symbol) {
                if existing.get_type() != signature.fn_type {
                    return Err(BackendError::InvalidMir(format!(
                        "native export `{}` conflicts with an incompatible declaration",
                        export.symbol
                    )));
                }
                existing
            } else {
                self.module
                    .add_function(&export.symbol, signature.fn_type, None)
            };
            self.apply_native_entry_attributes(entry, signature.return_abi)?;
            self.symbol_function_values
                .insert(export.symbol.clone(), entry);
            for alias in &export.aliases {
                self.symbol_function_values.insert(alias.clone(), entry);
            }
        }
        for id in self.native_callback_targets() {
            let function = self.mir.function(id).ok_or_else(|| {
                BackendError::InvalidMir(format!("unknown C callback target `{id:?}`"))
            })?;
            let signature = self.native_entry_signature(function)?;
            let name = format!("{}.c_callback", self.function_symbol_name(function));
            let entry = self
                .module
                .add_function(&name, signature.fn_type, Some(Linkage::Internal));
            self.apply_native_entry_attributes(entry, signature.return_abi)?;
            let slot = self
                .native_callback_entries
                .get_mut(id.0 as usize)
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!("unknown C callback target `{id:?}`"))
                })?;
            *slot = Some(entry);
        }
        Ok(())
    }

    /// Defines the entry points that `declare_native_entries` declared.
    pub(super) fn define_native_entries(&self) -> Result<(), BackendError> {
        for (index, function) in self.mir.functions.iter().enumerate() {
            let Some(export) = function
                .export
                .as_ref()
                .filter(|export| !native_export_uses_direct_definition(export))
            else {
                continue;
            };
            let entry = self.module.get_function(&export.symbol).ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "native export wrapper `{}` was not declared",
                    export.symbol
                ))
            })?;
            if entry.count_basic_blocks() != 0 {
                return Err(BackendError::InvalidMir(format!(
                    "native export wrapper `{}` is already defined",
                    export.symbol
                )));
            }
            self.define_native_entry(function, function_id(index)?, entry)?;
            self.configure_export_symbol(export, entry)?;
        }
        for (index, entry) in self.native_callback_entries.iter().enumerate() {
            let Some(entry) = *entry else {
                continue;
            };
            let function = &self.mir.functions[index];
            self.define_native_entry(function, function_id(index)?, entry)?;
        }
        Ok(())
    }

    /// The entry point native code calls in place of the procedure `id`.
    pub(super) fn native_callback_entry(
        &self,
        id: FunctionId,
    ) -> Result<FunctionValue<'ctx>, BackendError> {
        self.native_callback_entries
            .get(id.0 as usize)
            .copied()
            .flatten()
            .ok_or_else(|| {
                BackendError::InvalidMir(format!("C callback `{id:?}` has no entry point"))
            })
    }

    /// The procedures passed directly as arguments of native C calls.
    fn native_callback_targets(&self) -> Vec<FunctionId> {
        let mut targets = Vec::new();
        for function in &self.mir.functions {
            for block in &function.blocks {
                for statement in &block.statements {
                    let (Statement::Assign { value, .. } | Statement::Eval { value, .. }) =
                        statement
                    else {
                        continue;
                    };
                    let Rvalue::Call { abi, args, .. } = value else {
                        continue;
                    };
                    if matches!(abi, CallAbi::Ysa) {
                        continue;
                    }
                    for arg in args.iter() {
                        if let Operand::Const(Constant::ProcRef { function, .. }) = arg
                            && !targets.contains(function)
                        {
                            targets.push(*function);
                        }
                    }
                }
            }
        }
        targets
    }

    fn native_entry_signature(
        &self,
        function: &MirFunction,
    ) -> Result<NativeEntrySignature<'ctx>, BackendError> {
        let return_abi =
            self.lower_extern_return_abi(ExternAbiKind::NativeC, &function.return_type)?;
        let mut llvm_params = Vec::<BasicMetadataTypeEnum<'ctx>>::new();
        if matches!(return_abi, ExternReturnAbi::Indirect { .. }) {
            llvm_params.push(self.context.ptr_type(AddressSpace::default()).into());
        }
        let mut params = Vec::with_capacity(function.param_count);
        for local in function.locals.iter().take(function.param_count) {
            let abi = self.lower_extern_param_abi(ExternAbiKind::NativeC, &local.ty)?;
            match &abi {
                ExternParamAbi::Direct(ty) => llvm_params.push((*ty).into()),
                ExternParamAbi::Split { field_types, .. } => {
                    llvm_params.extend(
                        field_types
                            .iter()
                            .map(|ty| BasicMetadataTypeEnum::from(*ty)),
                    );
                }
            }
            params.push(abi);
        }
        let fn_type = match return_abi {
            ExternReturnAbi::Direct(ty) => ty.fn_type(&llvm_params, false),
            ExternReturnAbi::Void | ExternReturnAbi::Indirect { .. } => {
                self.context.void_type().fn_type(&llvm_params, false)
            }
        };
        Ok(NativeEntrySignature {
            fn_type,
            params,
            return_abi,
        })
    }

    fn apply_native_entry_attributes(
        &self,
        entry: FunctionValue<'ctx>,
        return_abi: ExternReturnAbi<'ctx>,
    ) -> Result<(), BackendError> {
        if let ExternReturnAbi::Indirect {
            aggregate_ty,
            align,
        } = return_abi
        {
            self.apply_sret_function_attributes(entry, aggregate_ty, align)?;
        }
        Ok(())
    }

    fn define_native_entry(
        &self,
        function: &MirFunction,
        id: FunctionId,
        entry: FunctionValue<'ctx>,
    ) -> Result<(), BackendError> {
        if self.function_uses_gc_hidden_param(function) {
            return Err(BackendError::Unsupported(format!(
                "native code cannot call `{}` because it uses the garbage collector",
                function.name
            )));
        }
        let internal = self.mir_function_value(id)?;
        let signature = self.native_entry_signature(function)?;
        let block = self.context.append_basic_block(entry, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(block);
        let mut next = usize::from(matches!(
            signature.return_abi,
            ExternReturnAbi::Indirect { .. }
        ));
        let mut args = Vec::with_capacity(function.param_count);
        for (index, (local, abi)) in function
            .locals
            .iter()
            .take(function.param_count)
            .zip(&signature.params)
            .enumerate()
        {
            let internal_ty = internal
                .get_nth_param(crate::llvm_index(index, "internal entry parameter")?)
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "procedure `{}` is missing parameter {index}",
                        function.name
                    ))
                })?
                .get_type();
            let value = match abi {
                ExternParamAbi::Direct(_) => {
                    let value = entry_param(entry, next, function)?;
                    next += 1;
                    value
                }
                ExternParamAbi::Split {
                    coercion_ty,
                    field_types,
                } => {
                    let mut coerced = coercion_ty.get_undef();
                    for field in 0..field_types.len() {
                        let part = entry_param(entry, next, function)?;
                        next += 1;
                        coerced = builder
                            .build_insert_value(
                                coerced,
                                part,
                                crate::llvm_index(field, "ABI field index")?,
                                "c_entry_split",
                            )
                            .map_err(|error| BackendError::Llvm(error.to_string()))?
                            .into_struct_value();
                    }
                    coerced.into()
                }
            };
            let value =
                self.decode_native_entry_arg(&builder, value, internal_ty, &local.ty, function)?;
            self.check_tags_from_native(
                &builder,
                entry,
                value,
                &local.ty,
                &format!(
                    "{}: checked operation failed in {}: native code passed `{}`",
                    native_entry_location(function, local),
                    function.name,
                    local.name
                ),
            )?;
            args.push(BasicMetadataValueEnum::from(value));
        }
        let call = builder
            .build_call(internal, &args, "c_entry_call")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.return_from_native_entry(&builder, entry, call, signature.return_abi, function)
    }

    /// Converts one argument from its C form to the procedure's own type.
    fn decode_native_entry_arg(
        &self,
        builder: &Builder<'ctx>,
        value: BasicValueEnum<'ctx>,
        internal_ty: inkwell::types::BasicTypeEnum<'ctx>,
        ty: &Type,
        function: &MirFunction,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if value.get_type() == internal_ty {
            return Ok(value);
        }
        if matches!(ty, Type::Aggregate(_)) {
            return self.reinterpret_aggregate_prefix(builder, value, internal_ty, "c_entry_arg");
        }
        Err(BackendError::Unsupported(format!(
            "native code cannot call `{}`: its `{}` parameter needs an ABI conversion that is not supported yet",
            function.name,
            ty.display()
        )))
    }

    fn return_from_native_entry(
        &self,
        builder: &Builder<'ctx>,
        entry: FunctionValue<'ctx>,
        call: inkwell::values::CallSiteValue<'ctx>,
        return_abi: ExternReturnAbi<'ctx>,
        function: &MirFunction,
    ) -> Result<(), BackendError> {
        let result = || {
            call.try_as_basic_value().basic().ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "procedure `{}` did not produce a return value",
                    function.name
                ))
            })
        };
        match return_abi {
            ExternReturnAbi::Void => {
                builder
                    .build_return(None)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
            }
            ExternReturnAbi::Direct(abi_ty) => {
                let value = result()?;
                let value = if matches!(function.return_type, Type::Aggregate(_)) {
                    self.reinterpret_aggregate_prefix(builder, value, abi_ty, "c_entry_return")?
                } else if value.get_type() == abi_ty {
                    value
                } else {
                    return Err(BackendError::Unsupported(format!(
                        "native code cannot call `{}`: its result needs an ABI conversion that is not supported yet",
                        function.name
                    )));
                };
                builder
                    .build_return(Some(&value))
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
            }
            ExternReturnAbi::Indirect { aggregate_ty, .. } => {
                let destination = entry_param(entry, 0, function)?.into_pointer_value();
                let value = result()?;
                if value.get_type() != aggregate_ty {
                    return Err(BackendError::InvalidMir(format!(
                        "procedure `{}` returns a different aggregate than its sret type",
                        function.name
                    )));
                }
                builder
                    .build_store(destination, value)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                builder
                    .build_return(None)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
            }
        }
        Ok(())
    }
}

/// Where a parameter of `function` is declared, for failure messages.
/// Where `local` is declared, in the same form as other checked failures.
fn native_entry_location(function: &MirFunction, local: &ysa_mir::Local) -> String {
    local
        .definition_span
        .and_then(|span| {
            let file = function.source.as_ref()?;
            file.text.get(..span.start)?;
            Some(file.display_span(span))
        })
        .unwrap_or_else(|| "<source unavailable>".to_string())
}

fn entry_param<'ctx>(
    entry: FunctionValue<'ctx>,
    index: usize,
    function: &MirFunction,
) -> Result<BasicValueEnum<'ctx>, BackendError> {
    entry
        .get_nth_param(crate::llvm_index(index, "native entry parameter")?)
        .ok_or_else(|| {
            BackendError::InvalidMir(format!(
                "native entry for `{}` is missing parameter {index}",
                function.name
            ))
        })
}

fn function_id(index: usize) -> Result<FunctionId, BackendError> {
    u32::try_from(index)
        .map(FunctionId)
        .map_err(|_| BackendError::InvalidMir("MIR function index exceeds u32".to_string()))
}
