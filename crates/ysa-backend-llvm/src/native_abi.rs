use std::num::NonZeroU32;

use inkwell::{
    attributes::{Attribute, AttributeLoc},
    builder::Builder,
    types::{AnyType, BasicTypeEnum},
    values::{BasicValueEnum, CallSiteValue, FunctionValue, PointerValue},
};
use ysa_sema::{
    AggregateType, NativeCAbiRegisterKind, NativeCAggregateFields, NativeCAggregatePassMode,
    NativeCAggregateReturnMode, Type, classify_native_c_aggregate_pass_mode,
    classify_native_c_aggregate_return_mode,
};

use crate::{
    BackendError, ExternAbiKind, ExternParamAbi, ExternReturnAbi, ModuleLowerer, mir_struct_shape,
};

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    pub(super) fn lower_extern_param_abi(
        &self,
        abi: ExternAbiKind,
        ty: &Type,
    ) -> Result<ExternParamAbi<'ctx>, BackendError> {
        match abi {
            ExternAbiKind::NativeC => self.lower_native_c_param_abi(ty),
        }
    }

    pub(super) fn lower_extern_return_abi(
        &self,
        abi: ExternAbiKind,
        ty: &Type,
    ) -> Result<ExternReturnAbi<'ctx>, BackendError> {
        match ty {
            Type::Unit => Ok(ExternReturnAbi::Void),
            _ => match abi {
                ExternAbiKind::NativeC => self.lower_native_c_return_abi(ty),
            },
        }
    }

    /// The representation of a tag that declares one, which crosses the C ABI
    /// in place of the tag.
    pub(super) fn native_c_tag_repr(&self, ty: &Type) -> Option<&Type> {
        let Type::Aggregate(aggregate) = ty else {
            return None;
        };
        match mir_struct_shape(self.mir, aggregate)?.native_c_fields() {
            NativeCAggregateFields::Tag(discriminant) => Some(discriminant),
            NativeCAggregateFields::Struct(_)
            | NativeCAggregateFields::Union
            | NativeCAggregateFields::UnrepresentedTag => None,
        }
    }

    fn lower_native_c_param_abi(&self, ty: &Type) -> Result<ExternParamAbi<'ctx>, BackendError> {
        if let Some(repr) = self.native_c_tag_repr(ty) {
            return self.lower_basic_type(repr).map(ExternParamAbi::Direct);
        }
        match ty {
            Type::Aggregate(aggregate) => self.lower_native_c_aggregate_param_abi(aggregate),
            Type::Proc { .. } => Ok(ExternParamAbi::Direct(
                self.context
                    .ptr_type(inkwell::AddressSpace::default())
                    .into(),
            )),
            _ => self.lower_basic_type(ty).map(ExternParamAbi::Direct),
        }
    }

    fn lower_native_c_return_abi(&self, ty: &Type) -> Result<ExternReturnAbi<'ctx>, BackendError> {
        if let Some(repr) = self.native_c_tag_repr(ty) {
            return self.lower_basic_type(repr).map(ExternReturnAbi::Direct);
        }
        match ty {
            Type::Aggregate(aggregate) => self.lower_native_c_aggregate_return_abi(aggregate),
            Type::Proc { .. } => Ok(ExternReturnAbi::Direct(
                self.context
                    .ptr_type(inkwell::AddressSpace::default())
                    .into(),
            )),
            _ => self.lower_basic_type(ty).map(ExternReturnAbi::Direct),
        }
    }

    fn lower_native_c_aggregate_param_abi(
        &self,
        aggregate: &AggregateType,
    ) -> Result<ExternParamAbi<'ctx>, BackendError> {
        match self.classify_native_c_aggregate_pass_mode(aggregate)? {
            NativeCAggregatePassMode::Direct(reg) => {
                Ok(ExternParamAbi::Direct(self.register_abi_type(reg)?))
            }
            NativeCAggregatePassMode::Split(regs) => {
                let field_types = regs
                    .into_iter()
                    .map(|reg| self.register_abi_type(reg))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(ExternParamAbi::Split {
                    coercion_ty: self.context.struct_type(&field_types, false),
                    field_types,
                })
            }
        }
    }

    fn lower_native_c_aggregate_return_abi(
        &self,
        aggregate: &AggregateType,
    ) -> Result<ExternReturnAbi<'ctx>, BackendError> {
        match self.classify_native_c_aggregate_return_mode(aggregate)? {
            NativeCAggregateReturnMode::Registers(NativeCAggregatePassMode::Direct(reg)) => {
                self.register_abi_type(reg).map(ExternReturnAbi::Direct)
            }
            NativeCAggregateReturnMode::Registers(NativeCAggregatePassMode::Split(regs)) => {
                let field_types = regs
                    .into_iter()
                    .map(|reg| self.register_abi_type(reg))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(ExternReturnAbi::Direct(
                    self.context.struct_type(&field_types, false).into(),
                ))
            }
            NativeCAggregateReturnMode::Aggregate => self
                .lower_basic_type(&Type::Aggregate(aggregate.clone()))
                .map(ExternReturnAbi::Direct),
            NativeCAggregateReturnMode::Indirect { align, .. } => Ok(ExternReturnAbi::Indirect {
                aggregate_ty: self.lower_basic_type(&Type::Aggregate(aggregate.clone()))?,
                align,
            }),
        }
    }

    fn classify_native_c_aggregate_pass_mode(
        &self,
        aggregate: &AggregateType,
    ) -> Result<NativeCAggregatePassMode, BackendError> {
        classify_native_c_aggregate_pass_mode(aggregate, self.target, |aggregate| {
            mir_struct_shape(self.mir, aggregate).map(ysa_mir::MirStruct::native_c_fields)
        })
        .map_err(BackendError::Unsupported)
    }

    fn classify_native_c_aggregate_return_mode(
        &self,
        aggregate: &AggregateType,
    ) -> Result<NativeCAggregateReturnMode, BackendError> {
        classify_native_c_aggregate_return_mode(aggregate, self.target, |aggregate| {
            mir_struct_shape(self.mir, aggregate).map(ysa_mir::MirStruct::native_c_fields)
        })
        .map_err(BackendError::Unsupported)
    }

    fn integer_abi_type(&self, size: u64) -> Result<BasicTypeEnum<'ctx>, BackendError> {
        let bits = u32::try_from(size.checked_mul(8).ok_or_else(|| {
            BackendError::InvalidMir(format!("integer ABI size `{size}` overflows"))
        })?)
        .map_err(|_| BackendError::InvalidMir(format!("integer ABI size `{size}` is too large")))?;
        let width = NonZeroU32::new(bits).ok_or_else(|| {
            BackendError::InvalidMir("integer ABI size cannot be zero".to_string())
        })?;
        if size > 8 {
            return Err(BackendError::InvalidMir(format!(
                "integer ABI size `{size}` exceeds one register"
            )));
        }
        self.context
            .custom_width_int_type(width)
            .map(Into::into)
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }

    fn register_abi_type(
        &self,
        reg: NativeCAbiRegisterKind,
    ) -> Result<BasicTypeEnum<'ctx>, BackendError> {
        match reg {
            NativeCAbiRegisterKind::Integer { size } => self.integer_abi_type(size),
            NativeCAbiRegisterKind::Float32 => Ok(self.context.f32_type().into()),
            NativeCAbiRegisterKind::Float64 => Ok(self.context.f64_type().into()),
            NativeCAbiRegisterKind::Vector2F32 => Ok(self.context.f32_type().vec_type(2).into()),
        }
    }

    pub(super) fn apply_sret_function_attributes(
        &self,
        function: FunctionValue<'ctx>,
        aggregate_ty: BasicTypeEnum<'ctx>,
        align: u64,
    ) -> Result<(), BackendError> {
        let (sret, alignment) = self.sret_attributes(aggregate_ty, align)?;
        function.add_attribute(AttributeLoc::Param(0), sret);
        function.add_attribute(AttributeLoc::Param(0), alignment);
        Ok(())
    }

    pub(super) fn apply_sret_call_attributes(
        &self,
        call: CallSiteValue<'ctx>,
        aggregate_ty: BasicTypeEnum<'ctx>,
        align: u64,
    ) -> Result<(), BackendError> {
        let (sret, alignment) = self.sret_attributes(aggregate_ty, align)?;
        call.add_attribute(AttributeLoc::Param(0), sret);
        call.add_attribute(AttributeLoc::Param(0), alignment);
        Ok(())
    }

    fn sret_attributes(
        &self,
        aggregate_ty: BasicTypeEnum<'ctx>,
        align: u64,
    ) -> Result<(Attribute, Attribute), BackendError> {
        let sret_kind = Attribute::get_named_enum_kind_id("sret");
        let align_kind = Attribute::get_named_enum_kind_id("align");
        if sret_kind == 0 || align_kind == 0 {
            return Err(BackendError::Llvm(
                "LLVM does not expose required `sret` and `align` attributes".to_string(),
            ));
        }
        Ok((
            self.context
                .create_type_attribute(sret_kind, aggregate_ty.as_any_type_enum()),
            self.context.create_enum_attribute(align_kind, align),
        ))
    }

    /// Reserves temporary storage once per call site, including calls in loops.
    pub(super) fn entry_alloca(
        &self,
        function: FunctionValue<'ctx>,
        ty: BasicTypeEnum<'ctx>,
        name: &str,
    ) -> Result<PointerValue<'ctx>, BackendError> {
        let entry = function.get_first_basic_block().ok_or_else(|| {
            BackendError::InvalidMir("temporary storage requires a function entry block".into())
        })?;
        let builder = self.context.create_builder();
        if let Some(first) = entry.get_first_instruction() {
            builder.position_before(&first);
        } else {
            builder.position_at_end(entry);
        }
        builder
            .build_alloca(ty, name)
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }

    pub(super) fn reinterpret_aggregate_prefix(
        &self,
        builder: &Builder<'ctx>,
        value: BasicValueEnum<'ctx>,
        destination_ty: BasicTypeEnum<'ctx>,
        name: &str,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let source_ty = value.get_type();
        if source_ty == destination_ty {
            return Ok(value);
        }
        let source_size = self
            .target_data
            .get_store_size(&source_ty.as_any_type_enum());
        let destination_size = self
            .target_data
            .get_store_size(&destination_ty.as_any_type_enum());
        if source_size == 0 || destination_size == 0 {
            return Err(BackendError::InvalidMir(
                "cannot reinterpret a zero-sized native aggregate".to_string(),
            ));
        }
        let source_align = self
            .target_data
            .get_abi_alignment(&source_ty.as_any_type_enum());
        let destination_align = self
            .target_data
            .get_abi_alignment(&destination_ty.as_any_type_enum());
        let function = builder
            .get_insert_block()
            .and_then(inkwell::basic_block::BasicBlock::get_parent)
            .ok_or_else(|| BackendError::InvalidMir("ABI coercion requires a function".into()))?;
        let source = self.entry_alloca(function, source_ty, &format!("{name}_source"))?;
        builder
            .build_store(source, value)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let destination =
            self.entry_alloca(function, destination_ty, &format!("{name}_destination"))?;
        if destination_size > source_size {
            builder
                .build_memset(
                    destination,
                    destination_align,
                    self.context.i8_type().const_zero(),
                    self.context.i64_type().const_int(destination_size, false),
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
        }
        builder
            .build_memcpy(
                destination,
                destination_align,
                source,
                source_align,
                self.context
                    .i64_type()
                    .const_int(source_size.min(destination_size), false),
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_load(destination_ty, destination, name)
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }
}
