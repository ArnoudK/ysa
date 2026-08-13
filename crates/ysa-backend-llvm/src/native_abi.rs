use inkwell::types::BasicTypeEnum;
use ysa_sema::{
    AggregateType, NativeCAbiRegisterKind, NativeCAggregatePassMode, Type,
    classify_native_c_aggregate_pass_mode,
};

use crate::{BackendError, ExternAbiKind, ExternParamAbi, ModuleLowerer, mir_struct_shape};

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

    pub(super) fn lower_extern_return_type(
        &self,
        abi: ExternAbiKind,
        ty: &Type,
    ) -> Result<Option<BasicTypeEnum<'ctx>>, BackendError> {
        match ty {
            Type::Unit => Ok(None),
            _ => match abi {
                ExternAbiKind::NativeC => self.lower_native_c_return_abi_type(ty).map(Some),
            },
        }
    }

    fn lower_native_c_param_abi(&self, ty: &Type) -> Result<ExternParamAbi<'ctx>, BackendError> {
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

    fn lower_native_c_return_abi_type(
        &self,
        ty: &Type,
    ) -> Result<BasicTypeEnum<'ctx>, BackendError> {
        match ty {
            Type::Aggregate(aggregate) => self.lower_native_c_aggregate_return_abi_type(aggregate),
            Type::Proc { .. } => Ok(self
                .context
                .ptr_type(inkwell::AddressSpace::default())
                .into()),
            _ => self.lower_basic_type(ty),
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

    fn lower_native_c_aggregate_return_abi_type(
        &self,
        aggregate: &AggregateType,
    ) -> Result<BasicTypeEnum<'ctx>, BackendError> {
        match self.classify_native_c_aggregate_pass_mode(aggregate)? {
            NativeCAggregatePassMode::Direct(reg) => self.register_abi_type(reg),
            NativeCAggregatePassMode::Split(regs) => {
                let field_types = regs
                    .into_iter()
                    .map(|reg| self.register_abi_type(reg))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(self.context.struct_type(&field_types, false).into())
            }
        }
    }

    fn classify_native_c_aggregate_pass_mode(
        &self,
        aggregate: &AggregateType,
    ) -> Result<NativeCAggregatePassMode, BackendError> {
        classify_native_c_aggregate_pass_mode(aggregate, self.target, |aggregate| {
            mir_struct_shape(self.mir, aggregate).map(|shape| shape.field_types.as_slice())
        })
        .map_err(BackendError::Unsupported)
    }

    fn integer_abi_type(&self, size: u64) -> Result<BasicTypeEnum<'ctx>, BackendError> {
        match size {
            1 => Ok(self.context.i8_type().into()),
            2 => Ok(self.context.i16_type().into()),
            4 => Ok(self.context.i32_type().into()),
            8 => Ok(self.context.i64_type().into()),
            _ => Err(BackendError::InvalidMir(format!(
                "invalid integer ABI size `{size}`"
            ))),
        }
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
}
