//! Type lowering and LLVM intrinsic declarations.

use ysa_mir::MirAggregateKind;
use ysa_sema::Type;

use super::{
    AddressSpace, BackendError, BasicType, BasicTypeEnum, BinaryOp, FunctionValue, ModuleLowerer,
    display_type, gc_address_space, op_name,
};

impl ModuleLowerer<'_, '_, '_> {
    /// Returns the bit width of a scalar member as stored in union overlap.
    pub(super) fn member_storage_width(&self, ty: &Type) -> Result<u32, BackendError> {
        match ty {
            Type::F32 => Ok(32),
            Type::F64 => Ok(64),
            other => self.bit_width(other),
        }
    }

    /// Returns whether the aggregate lowers to overlapping union storage.
    pub(super) fn aggregate_is_union(&self, ty: &Type) -> bool {
        let Type::Aggregate(aggregate) = ty else {
            return false;
        };
        let Some(key) = self.mir.structs.key_for_aggregate(aggregate) else {
            return false;
        };
        self.mir
            .structs
            .iter()
            .any(|(stored_key, shape)| *stored_key == *key && shape.kind == MirAggregateKind::Union)
    }
}

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    pub(super) fn lower_basic_type(&self, ty: &Type) -> Result<BasicTypeEnum<'ctx>, BackendError> {
        match ty {
            Type::Bool => Ok(self.context.bool_type().into()),
            Type::I8 | Type::U8 => Ok(self.context.i8_type().into()),
            Type::I16 | Type::U16 => Ok(self.context.i16_type().into()),
            Type::I32 | Type::U32 => Ok(self.context.i32_type().into()),
            Type::I64 | Type::U64 | Type::USize | Type::ISize | Type::ConstInt => {
                Ok(self.context.i64_type().into())
            }
            Type::Flags { repr, .. } => self.lower_basic_type(&repr.storage_type()),
            Type::ConstFloat => Err(BackendError::InvalidMir(
                "untyped float reached LLVM lowering".to_string(),
            )),
            Type::F32 => Ok(self.context.f32_type().into()),
            Type::F64 => Ok(self.context.f64_type().into()),
            Type::Pointer { gc_managed, .. } | Type::UnknownArray { gc_managed, .. } => {
                Ok(self.context.ptr_type(gc_address_space(*gc_managed)).into())
            }
            Type::FixedArray { element, len } => {
                let element = self.lower_basic_type(element)?;
                let len = u32::try_from(*len).map_err(|_| {
                    BackendError::InvalidMir(format!("fixed array length `{len}` is too large"))
                })?;
                Ok(element.array_type(len).into())
            }
            Type::Slice { gc_managed, .. } => {
                let len = self.context.i64_type().into();
                let ptr = self.context.ptr_type(gc_address_space(*gc_managed)).into();
                Ok(self.context.struct_type(&[len, ptr], false).into())
            }
            Type::Option(inner) => {
                let tag = self.context.bool_type().into();
                let payload = self.lower_basic_type(inner)?;
                Ok(self.context.struct_type(&[tag, payload], false).into())
            }
            Type::ErrorUnion { error, payload } => {
                let tag = self.context.bool_type().into();
                let error = self.lower_basic_type(error)?;
                let payload = self.lower_basic_type(payload)?;
                Ok(self
                    .context
                    .struct_type(&[tag, error, payload], false)
                    .into())
            }
            Type::Atomic(inner) if matches!(inner.as_ref(), Type::Bool) => {
                Ok(self.context.i8_type().into())
            }
            Type::Atomic(inner) => self.lower_basic_type(inner),
            Type::String => {
                let len = self.context.i64_type().into();
                let ptr = self.context.ptr_type(AddressSpace::default()).into();
                Ok(self.context.struct_type(&[len, ptr], false).into())
            }
            Type::Allocator | Type::Gc => Ok(self.allocator_struct_type().into()),
            Type::Proc { .. } | Type::DynamicProtocol(_) => {
                let pointer = self.context.ptr_type(AddressSpace::default()).into();
                Ok(self.context.struct_type(&[pointer, pointer], false).into())
            }
            Type::Aggregate(aggregate) => self
                .struct_type_for_aggregate(aggregate)
                .map(Into::into)
                .ok_or_else(|| {
                    let identity = aggregate.resolved_key().map_or_else(
                        || "unresolved identity".to_string(),
                        |key| format!("{} declaration {}", key.module.display(), key.decl_id.0),
                    );
                    BackendError::InvalidMir(format!(
                        "missing struct shape for `{}` ({identity}; {aggregate:?})",
                        aggregate.name,
                    ))
                }),
            Type::Unit => Ok(self.context.struct_type(&[], false).into()),
            Type::Type | Type::Abi | Type::Link | Type::LinkSet => Err(BackendError::Unsupported(
                "cannot lower compile-time-only values to LLVM".to_string(),
            )),
            Type::MemoryOrder => Err(BackendError::Unsupported(
                "cannot lower atomic memory-order values to LLVM".to_string(),
            )),
            Type::Module(_) => Err(BackendError::Unsupported(
                "cannot lower module values to LLVM".to_string(),
            )),
            Type::Unknown => Err(BackendError::InvalidMir(
                "cannot lower unknown type to LLVM".to_string(),
            )),
        }
    }

    pub(super) fn lower_return_type(
        &self,
        ty: &Type,
    ) -> Result<Option<BasicTypeEnum<'ctx>>, BackendError> {
        match ty {
            Type::Unit => Ok(None),
            _ => self.lower_basic_type(ty).map(Some),
        }
    }

    #[expect(
        clippy::unused_self,
        reason = "integer classification belongs to the target lowering interface"
    )]
    pub(super) fn is_signed_int(&self, ty: &Type) -> bool {
        matches!(
            ty,
            Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::ISize | Type::ConstInt
        )
    }

    #[expect(
        clippy::unused_self,
        reason = "integer width classification belongs to the target lowering interface"
    )]
    pub(super) fn bit_width(&self, ty: &Type) -> Result<u32, BackendError> {
        match ty {
            Type::Bool => Ok(1),
            Type::I8 | Type::U8 => Ok(8),
            Type::I16 | Type::U16 => Ok(16),
            Type::I32 | Type::U32 => Ok(32),
            Type::I64 | Type::U64 | Type::USize | Type::ISize | Type::ConstInt => Ok(64),
            Type::Flags { repr, .. } => Ok(repr.bit_width()),
            other => Err(BackendError::Unsupported(format!(
                "bit width is not defined for `{}`",
                display_type(other)
            ))),
        }
    }

    pub(super) fn integer_type_for(
        &self,
        ty: &Type,
    ) -> Result<inkwell::types::IntType<'ctx>, BackendError> {
        match ty {
            Type::Bool => Ok(self.context.bool_type()),
            Type::I8 | Type::U8 => Ok(self.context.i8_type()),
            Type::I16 | Type::U16 => Ok(self.context.i16_type()),
            Type::I32 | Type::U32 => Ok(self.context.i32_type()),
            Type::I64 | Type::U64 | Type::USize | Type::ISize | Type::ConstInt => {
                Ok(self.context.i64_type())
            }
            Type::Flags { repr, .. } => self.integer_type_for(&repr.storage_type()),
            other => Err(BackendError::Unsupported(format!(
                "integer lowering is not implemented for `{}`",
                display_type(other)
            ))),
        }
    }

    pub(super) fn get_or_declare_trap(&self) -> FunctionValue<'ctx> {
        if let Some(function) = self.module.get_function("llvm.trap") {
            return function;
        }
        let fn_type = self.context.void_type().fn_type(&[], false);
        self.module.add_function("llvm.trap", fn_type, None)
    }

    pub(super) fn get_or_declare_overflow_intrinsic(
        &self,
        ty: &Type,
        op: BinaryOp,
    ) -> Result<FunctionValue<'ctx>, BackendError> {
        let width = self.bit_width(ty)?;
        let prefix = match op {
            BinaryOp::Add => {
                if self.is_signed_int(ty) {
                    "llvm.sadd.with.overflow"
                } else {
                    "llvm.uadd.with.overflow"
                }
            }
            BinaryOp::Sub => {
                if self.is_signed_int(ty) {
                    "llvm.ssub.with.overflow"
                } else {
                    "llvm.usub.with.overflow"
                }
            }
            BinaryOp::Mul => {
                if self.is_signed_int(ty) {
                    "llvm.smul.with.overflow"
                } else {
                    "llvm.umul.with.overflow"
                }
            }
            other => {
                return Err(BackendError::InvalidMir(format!(
                    "overflow intrinsic requested for non-overflow op `{}`",
                    op_name(other)
                )));
            }
        };
        let name = format!("{prefix}.i{width}");
        if let Some(function) = self.module.get_function(&name) {
            return Ok(function);
        }
        let int_type = self.integer_type_for(ty)?;
        let result_type = self
            .context
            .struct_type(&[int_type.into(), self.context.bool_type().into()], false);
        let fn_type = result_type.fn_type(&[int_type.into(), int_type.into()], false);
        Ok(self.module.add_function(&name, fn_type, None))
    }

    pub(super) fn get_or_declare_memcmp(&self) -> FunctionValue<'ctx> {
        if let Some(function) = self.module.get_function("memcmp") {
            return function;
        }
        let ptr = self.context.ptr_type(AddressSpace::default());
        let size = self.context.i64_type();
        let fn_type = self
            .context
            .i32_type()
            .fn_type(&[ptr.into(), ptr.into(), size.into()], false);
        self.module.add_function("memcmp", fn_type, None)
    }
}
