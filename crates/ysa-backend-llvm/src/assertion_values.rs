//! Bounded diagnostic formatting without application formatters or allocation.

use super::{BackendError, FunctionLowerer};
use inkwell::{
    IntPredicate,
    values::{BasicValueEnum, IntValue, PointerValue},
};
use ysa_diagnostics::assertion::{ASSERT_STRING_BYTES, ASSERT_VALUE_DEPTH, ASSERT_VALUE_ELEMENTS};
use ysa_mir::MirAggregateKind;
use ysa_sema::Type;

use super::assertion::llvm_error;

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    #[expect(
        clippy::too_many_lines,
        reason = "diagnostic value formatting dispatch is exhaustive over runtime types"
    )]
    pub(super) fn assert_value(
        &mut self,
        ty: &Type,
        value: BasicValueEnum<'ctx>,
        depth: usize,
    ) -> Result<(), BackendError> {
        if depth == ASSERT_VALUE_DEPTH {
            return self.assert_text("<depth limit>");
        }
        match ty {
            Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::ISize | Type::ConstInt => {
                self.assert_integer(value.into_int_value(), true, 10, 1)
            }
            Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::USize | Type::Flags { .. } => {
                self.assert_integer(value.into_int_value(), false, 10, 1)
            }
            Type::Bool => self.assert_branches(
                value.into_int_value(),
                |this| this.assert_text("true"),
                |this| this.assert_text("false"),
            ),
            Type::F32 | Type::F64 => self.assert_float(ty, value),
            Type::Pointer { .. } | Type::UnknownArray { .. } => {
                self.assert_text("0x")?;
                let address = self
                    .builder
                    .build_ptr_to_int(
                        value.into_pointer_value(),
                        self.module.context.i64_type(),
                        "assert_address",
                    )
                    .map_err(llvm_error)?;
                self.assert_integer(address, false, 16, 1)
            }
            Type::String | Type::Slice { .. } => {
                let value = value.into_struct_value();
                let length = self
                    .builder
                    .build_extract_value(value, 0, "assert_length")
                    .map_err(llvm_error)?
                    .into_int_value();
                if *ty == Type::String {
                    let pointer = self
                        .builder
                        .build_extract_value(value, 1, "assert_bytes")
                        .map_err(llvm_error)?
                        .into_pointer_value();
                    self.assert_string(pointer, length)
                } else {
                    self.assert_text("{ length: ")?;
                    self.assert_integer(length, false, 10, 1)?;
                    self.assert_text(" }")
                }
            }
            Type::Option(inner) => {
                let value = value.into_struct_value();
                let present = self
                    .builder
                    .build_extract_value(value, 0, "assert_some")
                    .map_err(llvm_error)?
                    .into_int_value();
                self.assert_branches(
                    present,
                    |this| {
                        this.assert_text("Some(")?;
                        let payload = this
                            .builder
                            .build_extract_value(value, 1, "assert_payload")
                            .map_err(llvm_error)?;
                        this.assert_value(inner, payload, depth + 1)?;
                        this.assert_text(")")
                    },
                    |this| this.assert_text("None"),
                )
            }
            Type::ErrorUnion { error, payload } => {
                let value = value.into_struct_value();
                let ok = self
                    .builder
                    .build_extract_value(value, 0, "assert_ok")
                    .map_err(llvm_error)?
                    .into_int_value();
                self.assert_branches(
                    ok,
                    |this| {
                        this.assert_text("ok(")?;
                        let field = this
                            .builder
                            .build_extract_value(value, 2, "assert_ok_value")
                            .map_err(llvm_error)?;
                        this.assert_value(payload, field, depth + 1)?;
                        this.assert_text(")")
                    },
                    |this| {
                        this.assert_text("error(")?;
                        let field = this
                            .builder
                            .build_extract_value(value, 1, "assert_error_value")
                            .map_err(llvm_error)?;
                        this.assert_value(error, field, depth + 1)?;
                        this.assert_text(")")
                    },
                )
            }
            Type::FixedArray { element, len } => {
                self.assert_text("[")?;
                for index in 0..(*len).min(ASSERT_VALUE_ELEMENTS as u64) {
                    if index != 0 {
                        self.assert_text(", ")?;
                    }
                    let field = self
                        .builder
                        .build_extract_value(
                            value.into_array_value(),
                            u32::try_from(index).map_err(|_| {
                                BackendError::InvalidMir("assertion field index exceeds u32".into())
                            })?,
                            "assert_element",
                        )
                        .map_err(llvm_error)?;
                    self.assert_value(element, field, depth + 1)?;
                }
                if *len > ASSERT_VALUE_ELEMENTS as u64 {
                    self.assert_text(", <truncated>")?;
                }
                self.assert_text("]")
            }
            Type::Aggregate(aggregate) => {
                let shape = self
                    .module
                    .mir
                    .structs
                    .get_aggregate(aggregate)
                    .ok_or_else(|| {
                        BackendError::InvalidMir("assertion aggregate shape is missing".into())
                    })?
                    .clone();
                if shape.kind == MirAggregateKind::Union {
                    return self.assert_text("<union storage>");
                }
                if shape.kind == MirAggregateKind::Tag {
                    let tag = self
                        .builder
                        .build_extract_value(value.into_struct_value(), 0, "assert_tag")
                        .map_err(llvm_error)?
                        .into_int_value();
                    self.assert_text("{ tag: ")?;
                    self.assert_integer(tag, false, 10, 1)?;
                    let done = self
                        .module
                        .context
                        .append_basic_block(self.llvm_function, "assert_tag_done");
                    let mut arms = Vec::new();
                    for index in 1..shape.field_types.len() {
                        arms.push((
                            tag.get_type().const_int((index - 1) as u64, false),
                            self.module
                                .context
                                .append_basic_block(self.llvm_function, "assert_tag_payload"),
                        ));
                    }
                    self.builder
                        .build_switch(tag, done, &arms)
                        .map_err(llvm_error)?;
                    for (index, (_, block)) in arms.iter().enumerate() {
                        self.builder.position_at_end(*block);
                        let field_index = index + 1;
                        self.assert_text(&format!(", {}: ", shape.field_names[field_index]))?;
                        let field = self
                            .builder
                            .build_extract_value(
                                value.into_struct_value(),
                                u32::try_from(field_index).map_err(|_| {
                                    BackendError::InvalidMir(
                                        "assertion field index exceeds u32".into(),
                                    )
                                })?,
                                "assert_payload",
                            )
                            .map_err(llvm_error)?;
                        self.assert_value(&shape.field_types[field_index], field, depth + 1)?;
                        self.builder
                            .build_unconditional_branch(done)
                            .map_err(llvm_error)?;
                    }
                    self.builder.position_at_end(done);
                    return self.assert_text(" }");
                }
                self.assert_text("{ ")?;
                for (index, (name, ty)) in shape
                    .field_names
                    .iter()
                    .zip(&shape.field_types)
                    .take(ASSERT_VALUE_ELEMENTS)
                    .enumerate()
                {
                    if index != 0 {
                        self.assert_text(", ")?;
                    }
                    self.assert_text(&format!("{name}: "))?;
                    let field = self
                        .builder
                        .build_extract_value(
                            value.into_struct_value(),
                            u32::try_from(index).map_err(|_| {
                                BackendError::InvalidMir("assertion field index exceeds u32".into())
                            })?,
                            "assert_field",
                        )
                        .map_err(llvm_error)?;
                    self.assert_value(ty, field, depth + 1)?;
                }
                if shape.field_types.len() > ASSERT_VALUE_ELEMENTS {
                    self.assert_text(", <truncated>")?;
                }
                self.assert_text(" }")
            }
            Type::Proc { .. } | Type::DynamicProtocol(_) => {
                self.assert_text("{ address: 0x")?;
                let pointer = self
                    .builder
                    .build_extract_value(value.into_struct_value(), 0, "assert_code")
                    .map_err(llvm_error)?
                    .into_pointer_value();
                let address = self
                    .builder
                    .build_ptr_to_int(
                        pointer,
                        self.module.context.i64_type(),
                        "assert_code_address",
                    )
                    .map_err(llvm_error)?;
                self.assert_integer(address, false, 16, 1)?;
                self.assert_text(" }")
            }
            Type::Allocator | Type::Gc => self.assert_text(&format!("<{}>", ty.display())),
            Type::Unit => self.assert_text("void"),
            _ => Err(BackendError::InvalidMir(format!(
                "unsupported assertion value type `{}`",
                ty.display()
            ))),
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one LLVM branch tree emits exact IEEE floating-point values"
    )]
    fn assert_float(&mut self, ty: &Type, value: BasicValueEnum<'ctx>) -> Result<(), BackendError> {
        let (bit_count, fraction_bits, exponent_bias, digits) = if *ty == Type::F32 {
            (32, 23, 127, 6)
        } else {
            (64, 52, 1023, 13)
        };
        let int_ty = if bit_count == 32 {
            self.module.context.i32_type()
        } else {
            self.module.context.i64_type()
        };
        let bits = self
            .builder
            .build_bit_cast(value, int_ty, "float_bits")
            .map_err(llvm_error)?
            .into_int_value();
        let sign = self
            .builder
            .build_int_compare(
                IntPredicate::SLT,
                bits,
                int_ty.const_zero(),
                "float_negative",
            )
            .map_err(llvm_error)?;
        self.assert_branches(sign, |this| this.assert_text("-"), |_| Ok(()))?;
        let exponent = self
            .builder
            .build_right_shift(
                bits,
                int_ty.const_int(fraction_bits, false),
                false,
                "exponent_bits",
            )
            .map_err(llvm_error)?;
        let exponent_mask = if bit_count == 32 { 255 } else { 2047 };
        let exponent = self
            .builder
            .build_and(exponent, int_ty.const_int(exponent_mask, false), "exponent")
            .map_err(llvm_error)?;
        let fraction = self
            .builder
            .build_and(
                bits,
                int_ty.const_int((1_u64 << fraction_bits) - 1, false),
                "fraction",
            )
            .map_err(llvm_error)?;
        let special = self
            .builder
            .build_int_compare(
                IntPredicate::EQ,
                exponent,
                int_ty.const_int(exponent_mask, false),
                "special_float",
            )
            .map_err(llvm_error)?;
        self.assert_branches(
            special,
            |this| {
                let infinity = this
                    .builder
                    .build_int_compare(IntPredicate::EQ, fraction, int_ty.const_zero(), "infinity")
                    .map_err(llvm_error)?;
                this.assert_branches(
                    infinity,
                    |this| this.assert_text("inf"),
                    |this| this.assert_text("nan"),
                )
            },
            |this| {
                let subnormal = this
                    .builder
                    .build_int_compare(IntPredicate::EQ, exponent, int_ty.const_zero(), "subnormal")
                    .map_err(llvm_error)?;
                this.assert_branches(
                    subnormal,
                    |this| this.assert_text("0x0."),
                    |this| this.assert_text("0x1."),
                )?;
                let fraction = if bit_count == 32 {
                    this.builder
                        .build_left_shift(fraction, int_ty.const_int(1, false), "aligned_fraction")
                        .map_err(llvm_error)?
                } else {
                    fraction
                };
                this.assert_integer(fraction, false, 16, digits)?;
                this.assert_text("p")?;
                let exponent = this
                    .builder
                    .build_select(
                        subnormal,
                        int_ty.const_int(1, false),
                        exponent,
                        "effective_exponent",
                    )
                    .map_err(llvm_error)?
                    .into_int_value();
                let exponent = this
                    .builder
                    .build_int_sub(
                        exponent,
                        int_ty.const_int(exponent_bias, false),
                        "signed_exponent",
                    )
                    .map_err(llvm_error)?;
                this.assert_integer(exponent, true, 10, 1)
            },
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one LLVM loop emits bounded escaped bytes"
    )]
    fn assert_string(
        &mut self,
        pointer: PointerValue<'ctx>,
        length: IntValue<'ctx>,
    ) -> Result<(), BackendError> {
        self.assert_text("\"")?;
        let limit = length
            .get_type()
            .const_int(ASSERT_STRING_BYTES as u64, false);
        let truncated = self
            .builder
            .build_int_compare(IntPredicate::UGT, length, limit, "string_truncated")
            .map_err(llvm_error)?;
        let count = self
            .builder
            .build_select(truncated, limit, length, "string_count")
            .map_err(llvm_error)?
            .into_int_value();
        let start = self.builder.get_insert_block().ok_or_else(|| {
            BackendError::InvalidMir("assertion string has no insertion block".into())
        })?;
        let check = self
            .module
            .context
            .append_basic_block(self.llvm_function, "assert_string_check");
        let body = self
            .module
            .context
            .append_basic_block(self.llvm_function, "assert_string_byte");
        let done = self
            .module
            .context
            .append_basic_block(self.llvm_function, "assert_string_done");
        self.builder
            .build_unconditional_branch(check)
            .map_err(llvm_error)?;
        self.builder.position_at_end(check);
        let index = self
            .builder
            .build_phi(length.get_type(), "byte_index")
            .map_err(llvm_error)?;
        index.add_incoming(&[(&length.get_type().const_zero(), start)]);
        let current = index.as_basic_value().into_int_value();
        let has_byte = self
            .builder
            .build_int_compare(IntPredicate::ULT, current, count, "has_byte")
            .map_err(llvm_error)?;
        self.builder
            .build_conditional_branch(has_byte, body, done)
            .map_err(llvm_error)?;
        self.builder.position_at_end(body);
        let byte_ty = self.module.context.i8_type();
        // SAFETY: the loop checks current < min(string.len, ASSERT_STRING_BYTES).
        // String storage remains immutable and live throughout assertion evaluation.
        let address = unsafe {
            self.builder
                .build_in_bounds_gep(byte_ty, pointer, &[current], "assert_byte_address")
        }
        .map_err(llvm_error)?;
        let byte = self
            .builder
            .build_load(byte_ty, address, "assert_byte")
            .map_err(llvm_error)?
            .into_int_value();
        let low = self
            .builder
            .build_int_compare(
                IntPredicate::UGE,
                byte,
                byte_ty.const_int(32, false),
                "printable_low",
            )
            .map_err(llvm_error)?;
        let high = self
            .builder
            .build_int_compare(
                IntPredicate::ULE,
                byte,
                byte_ty.const_int(126, false),
                "printable_high",
            )
            .map_err(llvm_error)?;
        let quote = self
            .builder
            .build_int_compare(
                IntPredicate::NE,
                byte,
                byte_ty.const_int(34, false),
                "not_quote",
            )
            .map_err(llvm_error)?;
        let slash = self
            .builder
            .build_int_compare(
                IntPredicate::NE,
                byte,
                byte_ty.const_int(92, false),
                "not_slash",
            )
            .map_err(llvm_error)?;
        let printable = self
            .builder
            .build_and(low, high, "printable")
            .map_err(llvm_error)?;
        let unescaped = self
            .builder
            .build_and(quote, slash, "unescaped")
            .map_err(llvm_error)?;
        let printable = self
            .builder
            .build_and(printable, unescaped, "literal_byte")
            .map_err(llvm_error)?;
        self.assert_branches(
            printable,
            |this| this.assert_write(address, this.module.context.i64_type().const_int(1, false)),
            |this| {
                this.assert_text("\\x")?;
                this.assert_integer(byte, false, 16, 2)
            },
        )?;
        let next = self
            .builder
            .build_int_add(current, length.get_type().const_int(1, false), "next_byte")
            .map_err(llvm_error)?;
        let latch = self
            .builder
            .get_insert_block()
            .ok_or_else(|| BackendError::InvalidMir("assertion string loop has no latch".into()))?;
        self.builder
            .build_unconditional_branch(check)
            .map_err(llvm_error)?;
        index.add_incoming(&[(&next, latch)]);
        self.builder.position_at_end(done);
        self.assert_branches(
            truncated,
            |this| this.assert_text("<truncated>"),
            |_| Ok(()),
        )?;
        self.assert_text("\"")
    }
}
