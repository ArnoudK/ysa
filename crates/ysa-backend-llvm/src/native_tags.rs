//! Checks on tag values that native code hands to YSA.
//!
//! A tag that declares its representation crosses the C ABI as an integer, and
//! native code can pass any integer. A discriminant outside the declared
//! variants would reach a `match` that assumes it cannot happen, so every tag
//! that arrives by value is checked where it enters: an extern call's result,
//! and the arguments of a callback or export. A failed check stops the program
//! with a message.

use inkwell::{
    IntPredicate,
    builder::Builder,
    values::{BasicValueEnum, FunctionValue, IntValue},
};
use ysa_mir::MirAggregateKind;
use ysa_sema::Type;

use crate::{BackendError, FunctionLowerer, ModuleLowerer, mir_struct_shape};

/// One tag inside a value: where it sits and how many variants it has.
pub(super) struct IncomingTag {
    /// Field and element indices from the value to the tag.
    path: Vec<u32>,
    variants: u64,
    /// The tag's declared name.
    pub(super) name: String,
}

impl IncomingTag {
    pub(super) fn message(&self) -> String {
        format!("a `{}` outside its {} variants", self.name, self.variants)
    }

    /// Whether this tag, at its place in `value`, is outside its variants.
    pub(super) fn outside_variants<'ctx>(
        &self,
        builder: &Builder<'ctx>,
        value: BasicValueEnum<'ctx>,
    ) -> Result<IntValue<'ctx>, BackendError> {
        let mut current = value;
        for &index in self.path.iter().chain(std::iter::once(&0)) {
            current = match current {
                BasicValueEnum::StructValue(aggregate) => builder
                    .build_extract_value(aggregate, index, "incoming_tag")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?,
                BasicValueEnum::ArrayValue(array) => builder
                    .build_extract_value(array, index, "incoming_tag")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?,
                _ => {
                    return Err(BackendError::InvalidMir(format!(
                        "`{}` is not reachable inside a native value",
                        self.name
                    )));
                }
            };
        }
        let BasicValueEnum::IntValue(discriminant) = current else {
            return Err(BackendError::InvalidMir(format!(
                "the discriminant of `{}` is not an integer",
                self.name
            )));
        };
        builder
            .build_int_compare(
                IntPredicate::UGE,
                discriminant,
                discriminant.get_type().const_int(self.variants, false),
                "tag_outside_variants",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }
}

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    /// The represented tags that a value of type `ty` contains, directly or in
    /// struct fields and array elements.
    pub(super) fn incoming_tags(&self, ty: &Type) -> Result<Vec<IncomingTag>, BackendError> {
        let mut tags = Vec::new();
        self.collect_incoming_tags(ty, &mut Vec::new(), &mut tags)?;
        Ok(tags)
    }

    fn collect_incoming_tags(
        &self,
        ty: &Type,
        path: &mut Vec<u32>,
        tags: &mut Vec<IncomingTag>,
    ) -> Result<(), BackendError> {
        match ty {
            Type::Aggregate(aggregate) => {
                let shape = mir_struct_shape(self.mir, aggregate).ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "missing MIR struct shape for `{}`",
                        aggregate.name
                    ))
                })?;
                match shape.kind {
                    MirAggregateKind::Tag {
                        explicit_repr: true,
                    } => tags.push(IncomingTag {
                        path: path.clone(),
                        variants: u64::try_from(shape.field_types.len().saturating_sub(1))
                            .map_err(|_| {
                                BackendError::InvalidMir("tag variant count exceeds u64".into())
                            })?,
                        name: aggregate.name.to_string(),
                    }),
                    MirAggregateKind::Struct => {
                        for (index, field) in shape.field_types.iter().enumerate() {
                            path.push(crate::llvm_index(index, "struct field index")?);
                            self.collect_incoming_tags(field, path, tags)?;
                            path.pop();
                        }
                    }
                    MirAggregateKind::Tag { .. }
                    | MirAggregateKind::Flags
                    | MirAggregateKind::Union
                    | MirAggregateKind::Opaque => {}
                }
            }
            Type::FixedArray { element, len } => {
                for index in 0..*len {
                    path.push(u32::try_from(index).map_err(|_| {
                        BackendError::InvalidMir("array element index exceeds u32".into())
                    })?);
                    self.collect_incoming_tags(element, path, tags)?;
                    path.pop();
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Checks every tag in `value`, which native code passed into `entry`.
    /// `location` names where the value arrives, for the failure message.
    pub(super) fn check_tags_from_native(
        &self,
        builder: &Builder<'ctx>,
        entry: FunctionValue<'ctx>,
        value: BasicValueEnum<'ctx>,
        ty: &Type,
        location: &str,
    ) -> Result<(), BackendError> {
        for tag in self.incoming_tags(ty)? {
            let outside = tag.outside_variants(builder, value)?;
            let failed = self.context.append_basic_block(entry, "native_tag_invalid");
            let valid = self.context.append_basic_block(entry, "native_tag_valid");
            builder
                .build_conditional_branch(outside, failed, valid)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            builder.position_at_end(failed);
            self.report_text(builder, &format!("{location} {}\n", tag.message()))?;
            self.report_terminate(builder)?;
            builder
                .build_unreachable()
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            builder.position_at_end(valid);
        }
        Ok(())
    }
}

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    /// Checks every tag in the result of the native call to `symbol`.
    pub(super) fn check_tags_returned_by_native(
        &mut self,
        value: BasicValueEnum<'ctx>,
        ty: &Type,
        symbol: &str,
    ) -> Result<(), BackendError> {
        for tag in self.module.incoming_tags(ty)? {
            let outside = tag.outside_variants(self.builder, value)?;
            self.build_checked_trap(
                outside,
                &format!("native `{symbol}` returned {}", tag.message()),
            )?;
        }
        Ok(())
    }
}
