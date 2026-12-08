//! Allocation-free assertion reports, emitted directly into the native object.

use super::{BackendError, FunctionLowerer, ModuleLowerer};
use inkwell::{
    AddressSpace, IntPredicate,
    builder::Builder,
    module::Linkage,
    values::{BasicValueEnum, FunctionValue, IntValue, PointerValue},
};
use ysa_mir::{AssertionInfo, AssertionReport, Operand};
use ysa_sema::Type;
use ysa_target::{TargetArch, TargetOs};

#[expect(
    clippy::needless_pass_by_value,
    reason = "adapter has the owned error signature required by map_err"
)]
pub(super) fn llvm_error(error: inkwell::builder::BuilderError) -> BackendError {
    BackendError::Llvm(error.to_string())
}

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    pub(super) fn lower_assertion(
        &mut self,
        condition: &Operand,
        info: &AssertionInfo,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let report_source = info.report.as_ref().ok_or_else(|| {
            BackendError::InvalidMir("assertion source metadata is unresolved".into())
        })?;
        let condition = self
            .lower_operand_with_type(condition, Some(&Type::Bool))?
            .into_int_value();
        let failure = self
            .module
            .context
            .append_basic_block(self.llvm_function, "assert_failed");
        let success = self
            .module
            .context
            .append_basic_block(self.llvm_function, "assert_passed");
        self.builder
            .build_conditional_branch(condition, success, failure)
            .map_err(llvm_error)?;
        self.builder.position_at_end(failure);
        self.assert_text(&format!(
            "{}:{}:{}: assertion failed in {}\n  {}\n",
            report_source.source_path,
            report_source.location.line,
            report_source.location.column,
            report_source.procedure,
            report_source.condition_text
        ))?;
        if let Some(message) = &info.message {
            self.assert_text(&format!("  message: {message}\n"))?;
        }
        for (capture, source) in info.captures.iter().zip(&report_source.capture_sources) {
            self.assert_text(&format!("  {}: {} = ", source.label, capture.ty.display()))?;
            let snapshot = self
                .lower_operand_with_type(
                    &capture.snapshot,
                    Some(&Type::Option(std::sync::Arc::new(capture.ty.clone()))),
                )?
                .into_struct_value();
            let present = self
                .builder
                .build_extract_value(snapshot, 0, "captured")
                .map_err(llvm_error)?
                .into_int_value();
            self.assert_branches(
                present,
                |this| {
                    let value = this
                        .builder
                        .build_extract_value(snapshot, 1, "captured_value")
                        .map_err(llvm_error)?;
                    this.assert_value(&capture.ty, value, 0)
                },
                |this| this.assert_text("<not evaluated>"),
            )?;
            self.assert_text(&format!(
                " (at {}:{})\n",
                source.location.line, source.location.column
            ))?;
        }
        self.assert_trace(report_source)?;
        self.assert_terminate()?;
        self.builder.build_unreachable().map_err(llvm_error)?;
        self.builder.position_at_end(success);
        Ok(self
            .module
            .context
            .struct_type(&[], false)
            .const_zero()
            .into())
    }

    fn assert_trace(&mut self, report_source: &AssertionReport) -> Result<(), BackendError> {
        self.assert_text(&format!(
            "  stack:\n    {} at {}:{}:{}\n    caller return address: ",
            report_source.procedure,
            report_source.source_path,
            report_source.location.line,
            report_source.location.column
        ))?;
        let pointer_ty = self.module.context.ptr_type(AddressSpace::default());
        let return_address = inkwell::intrinsics::Intrinsic::find("llvm.returnaddress")
            .and_then(|intrinsic| {
                intrinsic.get_declaration(self.module.module, &[pointer_ty.into()])
            })
            .ok_or_else(|| {
                BackendError::Llvm("LLVM return-address intrinsic is unavailable".into())
            })?;
        let address = self
            .builder
            .build_call(
                return_address,
                &[self.module.context.i32_type().const_zero().into()],
                "assert_return_address",
            )
            .map_err(llvm_error)?
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| {
                BackendError::InvalidMir("return-address intrinsic did not return a pointer".into())
            })?;
        self.assert_value(
            &Type::Pointer {
                pointee: std::sync::Arc::new(Type::U8),
                mutable: false,
            },
            address,
            0,
        )?;
        self.assert_text("\n    <partial trace: native caller symbols are unavailable>\n")?;
        Ok(())
    }

    pub(super) fn assert_branches(
        &mut self,
        condition: IntValue<'ctx>,
        yes: impl FnOnce(&mut Self) -> Result<(), BackendError>,
        no: impl FnOnce(&mut Self) -> Result<(), BackendError>,
    ) -> Result<(), BackendError> {
        let yes_block = self
            .module
            .context
            .append_basic_block(self.llvm_function, "assert_yes");
        let no_block = self
            .module
            .context
            .append_basic_block(self.llvm_function, "assert_no");
        let done = self
            .module
            .context
            .append_basic_block(self.llvm_function, "assert_join");
        self.builder
            .build_conditional_branch(condition, yes_block, no_block)
            .map_err(llvm_error)?;
        self.builder.position_at_end(yes_block);
        yes(self)?;
        self.builder
            .build_unconditional_branch(done)
            .map_err(llvm_error)?;
        self.builder.position_at_end(no_block);
        no(self)?;
        self.builder
            .build_unconditional_branch(done)
            .map_err(llvm_error)?;
        self.builder.position_at_end(done);
        Ok(())
    }

    pub(super) fn assert_text(&self, text: &str) -> Result<(), BackendError> {
        self.module.report_text(self.builder, text)
    }

    pub(super) fn assert_write(
        &self,
        bytes: PointerValue<'ctx>,
        len: IntValue<'ctx>,
    ) -> Result<(), BackendError> {
        self.module.report_write(self.builder, bytes, len)
    }

    pub(super) fn assert_integer(
        &self,
        value: IntValue<'ctx>,
        signed: bool,
        radix: u64,
        digits: u64,
    ) -> Result<(), BackendError> {
        let integer = self
            .builder
            .build_int_cast_sign_flag(
                value,
                self.module.context.i64_type(),
                signed,
                "assert_integer",
            )
            .map_err(llvm_error)?;
        let function = self.module.assert_integer_writer()?;
        self.builder
            .build_call(
                function,
                &[
                    integer.into(),
                    self.module
                        .context
                        .bool_type()
                        .const_int(u64::from(signed), false)
                        .into(),
                    self.module
                        .context
                        .i64_type()
                        .const_int(radix, false)
                        .into(),
                    self.module
                        .context
                        .i64_type()
                        .const_int(digits, false)
                        .into(),
                ],
                "",
            )
            .map_err(llvm_error)?;
        Ok(())
    }

    pub(super) fn assert_terminate(&self) -> Result<(), BackendError> {
        self.module.report_terminate(self.builder)
    }
}

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    /// Writes `text` to the assertion report stream.
    pub(super) fn report_text(
        &self,
        builder: &Builder<'ctx>,
        text: &str,
    ) -> Result<(), BackendError> {
        let global = builder
            .build_global_string_ptr(text, "assert_text")
            .map_err(llvm_error)?;
        self.report_write(
            builder,
            global.as_pointer_value(),
            self.context.i64_type().const_int(text.len() as u64, false),
        )
    }

    /// Writes `len` bytes at `bytes` to the assertion report stream.
    pub(super) fn report_write(
        &self,
        builder: &Builder<'ctx>,
        bytes: PointerValue<'ctx>,
        len: IntValue<'ctx>,
    ) -> Result<(), BackendError> {
        let writer = self.assert_writer()?;
        builder
            .build_call(writer, &[bytes.into(), len.into()], "")
            .map_err(llvm_error)?;
        Ok(())
    }

    /// Ends the program with the assertion status after a report.
    pub(super) fn report_terminate(&self, builder: &Builder<'ctx>) -> Result<(), BackendError> {
        match self.target.os() {
            TargetOs::Linux => {
                let exit = self.assert_exit()?;
                builder
                    .build_call(
                        exit,
                        &[self.context.i64_type().const_int(134, false).into()],
                        "",
                    )
                    .map_err(llvm_error)?;
                Ok(())
            }
            TargetOs::Windows => {
                let function = self.assert_windows_function(
                    "ExitProcess",
                    self.context
                        .void_type()
                        .fn_type(&[self.context.i32_type().into()], false),
                )?;
                builder
                    .build_call(
                        function,
                        &[self.context.i32_type().const_int(134, false).into()],
                        "",
                    )
                    .map_err(llvm_error)?;
                Ok(())
            }
            TargetOs::None => Err(BackendError::Unsupported(
                "assertion reporting requires a native operating system".into(),
            )),
        }
    }

    fn assert_exit(&self) -> Result<FunctionValue<'ctx>, BackendError> {
        if let Some(function) = self.assertion_exit.get() {
            return Ok(function);
        }
        let function = self.module.add_function(
            "__ysa_assert_exit_group",
            self.context
                .void_type()
                .fn_type(&[self.context.i64_type().into()], false),
            Some(Linkage::Internal),
        );
        self.set_noinline_attribute(function);
        let builder = self.context.create_builder();
        builder.position_at_end(self.context.append_basic_block(function, "entry"));
        let status = function.get_nth_param(0).ok_or_else(|| {
            BackendError::InvalidMir("assertion exit status parameter is missing".into())
        })?;
        self.call_exit_group(&builder, status.into_int_value())?;
        builder.build_unreachable().map_err(llvm_error)?;
        self.assertion_exit.set(Some(function));
        Ok(function)
    }

    fn assert_windows_function(
        &self,
        name: &str,
        ty: inkwell::types::FunctionType<'ctx>,
    ) -> Result<FunctionValue<'ctx>, BackendError> {
        if let Some(function) = self.module.get_function(name) {
            if function.get_type() != ty {
                return Err(BackendError::InvalidMir(format!(
                    "assertion runtime conflicts with the declaration of `{name}`"
                )));
            }
            return Ok(function);
        }
        Ok(self.module.add_function(name, ty, None))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one LLVM control-flow sequence emits the platform output shim"
    )]
    fn assert_writer(&self) -> Result<FunctionValue<'ctx>, BackendError> {
        if let Some(function) = self.assertion_writer.get() {
            return Ok(function);
        }
        let pointer = self.context.ptr_type(AddressSpace::default());
        let i64_ty = self.context.i64_type();
        let function = self.module.add_function(
            "__ysa_assert_write",
            self.context
                .void_type()
                .fn_type(&[pointer.into(), i64_ty.into()], false),
            Some(Linkage::Internal),
        );
        self.set_noinline_attribute(function);
        let builder = self.context.create_builder();
        builder.position_at_end(self.context.append_basic_block(function, "entry"));
        let bytes = function.get_nth_param(0).ok_or_else(|| {
            BackendError::InvalidMir("assertion writer buffer parameter is missing".into())
        })?;
        let length = function.get_nth_param(1).ok_or_else(|| {
            BackendError::InvalidMir("assertion writer length parameter is missing".into())
        })?;
        match self.target.os() {
            TargetOs::Linux => {
                let (number, template, constraints) = match self.target.arch() {
                    TargetArch::X86_64 => (
                        1,
                        "syscall",
                        "={rax},0,{rdi},{rsi},{rdx},~{rcx},~{r11},~{memory}",
                    ),
                    TargetArch::Aarch64 => (64, "svc #0", "={x0},{x8},0,{x1},{x2},~{memory}"),
                    TargetArch::None => {
                        return Err(BackendError::Unsupported(
                            "assertion writer requires a native architecture".into(),
                        ));
                    }
                };
                let signature = i64_ty.fn_type(
                    &[i64_ty.into(), i64_ty.into(), pointer.into(), i64_ty.into()],
                    false,
                );
                let asm = self.context.create_inline_asm(
                    signature,
                    template.into(),
                    constraints.into(),
                    true,
                    false,
                    None,
                    false,
                );
                builder
                    .build_indirect_call(
                        signature,
                        asm,
                        &[
                            i64_ty.const_int(number, false).into(),
                            i64_ty.const_int(2, false).into(),
                            bytes.into(),
                            length.into(),
                        ],
                        "write_result",
                    )
                    .map_err(llvm_error)?;
            }
            TargetOs::Windows => {
                let i32_ty = self.context.i32_type();
                let get_handle = self.assert_windows_function(
                    "GetStdHandle",
                    pointer.fn_type(&[i32_ty.into()], false),
                )?;
                let handle = builder
                    .build_call(
                        get_handle,
                        &[i32_ty.const_int((-12_i64).cast_unsigned(), true).into()],
                        "stderr",
                    )
                    .map_err(llvm_error)?
                    .try_as_basic_value()
                    .basic()
                    .ok_or_else(|| {
                        BackendError::InvalidMir("GetStdHandle did not return a handle".into())
                    })?;
                let written = builder
                    .build_alloca(i32_ty, "written")
                    .map_err(llvm_error)?;
                let write_file = self.assert_windows_function(
                    "WriteFile",
                    i32_ty.fn_type(
                        &[
                            pointer.into(),
                            pointer.into(),
                            i32_ty.into(),
                            pointer.into(),
                            pointer.into(),
                        ],
                        false,
                    ),
                )?;
                let length = builder
                    .build_int_truncate(length.into_int_value(), i32_ty, "length")
                    .map_err(llvm_error)?;
                builder
                    .build_call(
                        write_file,
                        &[
                            handle.into(),
                            bytes.into(),
                            length.into(),
                            written.into(),
                            pointer.const_null().into(),
                        ],
                        "write_result",
                    )
                    .map_err(llvm_error)?;
            }
            TargetOs::None => {
                return Err(BackendError::Unsupported(
                    "assertion writer requires a native operating system".into(),
                ));
            }
        }
        builder.build_return(None).map_err(llvm_error)?;
        self.assertion_writer.set(Some(function));
        Ok(function)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one LLVM loop emits bounded integer formatting"
    )]
    fn assert_integer_writer(&self) -> Result<FunctionValue<'ctx>, BackendError> {
        if let Some(function) = self.assertion_integer_writer.get() {
            return Ok(function);
        }
        let i64_ty = self.context.i64_type();
        let function = self.module.add_function(
            "__ysa_assert_integer",
            self.context.void_type().fn_type(
                &[
                    i64_ty.into(),
                    self.context.bool_type().into(),
                    i64_ty.into(),
                    i64_ty.into(),
                ],
                false,
            ),
            Some(Linkage::Internal),
        );
        let parameter = |index| {
            function
                .get_nth_param(index)
                .map(BasicValueEnum::into_int_value)
                .ok_or_else(|| {
                    BackendError::InvalidMir("assertion integer parameter is missing".into())
                })
        };
        let number = parameter(0)?;
        let signed = parameter(1)?;
        let radix = parameter(2)?;
        let minimum = parameter(3)?;
        let builder = self.context.create_builder();
        let entry = self.context.append_basic_block(function, "entry");
        let digit = self.context.append_basic_block(function, "digit");
        let done = self.context.append_basic_block(function, "done");
        builder.position_at_end(entry);
        let buffer_ty = self.context.i8_type().array_type(65);
        let buffer = builder
            .build_alloca(buffer_ty, "digits")
            .map_err(llvm_error)?;
        let negative = builder
            .build_int_compare(IntPredicate::SLT, number, i64_ty.const_zero(), "negative")
            .map_err(llvm_error)?;
        let negative = builder
            .build_and(negative, signed, "signed_negative")
            .map_err(llvm_error)?;
        let negated = builder
            .build_int_neg(number, "magnitude")
            .map_err(llvm_error)?;
        let magnitude = builder
            .build_select(negative, negated, number, "unsigned_magnitude")
            .map_err(llvm_error)?
            .into_int_value();
        builder
            .build_unconditional_branch(digit)
            .map_err(llvm_error)?;
        builder.position_at_end(digit);
        let remaining = builder.build_phi(i64_ty, "remaining").map_err(llvm_error)?;
        remaining.add_incoming(&[(&magnitude, entry)]);
        let count = builder.build_phi(i64_ty, "count").map_err(llvm_error)?;
        count.add_incoming(&[(&i64_ty.const_zero(), entry)]);
        let rest = remaining.as_basic_value().into_int_value();
        let n = count.as_basic_value().into_int_value();
        let next_count = builder
            .build_int_add(n, i64_ty.const_int(1, false), "next_count")
            .map_err(llvm_error)?;
        let value = builder
            .build_int_unsigned_rem(rest, radix, "digit_value")
            .map_err(llvm_error)?;
        let decimal = builder
            .build_int_compare(
                IntPredicate::ULT,
                value,
                i64_ty.const_int(10, false),
                "decimal",
            )
            .map_err(llvm_error)?;
        let offset = builder
            .build_select(
                decimal,
                i64_ty.const_int(48, false),
                i64_ty.const_int(87, false),
                "digit_offset",
            )
            .map_err(llvm_error)?
            .into_int_value();
        let ch = builder
            .build_int_add(value, offset, "character")
            .map_err(llvm_error)?;
        let ch = builder
            .build_int_truncate(ch, self.context.i8_type(), "byte")
            .map_err(llvm_error)?;
        let index = builder
            .build_int_sub(i64_ty.const_int(64, false), next_count, "index")
            .map_err(llvm_error)?;
        // SAFETY: only compiler-generated radix 10/16 and minimum <= 16 reach this helper.
        // A u64 needs at most 20 decimal digits, so index remains inside the 65-byte buffer.
        let address = unsafe {
            builder.build_in_bounds_gep(
                buffer_ty,
                buffer,
                &[i64_ty.const_zero(), index],
                "digit_address",
            )
        }
        .map_err(llvm_error)?;
        builder.build_store(address, ch).map_err(llvm_error)?;
        let quotient = builder
            .build_int_unsigned_div(rest, radix, "quotient")
            .map_err(llvm_error)?;
        let has_more = builder
            .build_int_compare(
                IntPredicate::NE,
                quotient,
                i64_ty.const_zero(),
                "more_digits",
            )
            .map_err(llvm_error)?;
        let needs_padding = builder
            .build_int_compare(IntPredicate::ULT, next_count, minimum, "needs_padding")
            .map_err(llvm_error)?;
        let again = builder
            .build_or(has_more, needs_padding, "again")
            .map_err(llvm_error)?;
        builder
            .build_conditional_branch(again, digit, done)
            .map_err(llvm_error)?;
        remaining.add_incoming(&[(&quotient, digit)]);
        count.add_incoming(&[(&next_count, digit)]);
        builder.position_at_end(done);
        let sign_count = builder
            .build_int_z_extend(negative, i64_ty, "sign_count")
            .map_err(llvm_error)?;
        let start = builder
            .build_int_sub(index, sign_count, "start")
            .map_err(llvm_error)?;
        // SAFETY: the extra sign consumes one of the unused leading bytes proved above.
        let sign_address = unsafe {
            builder.build_in_bounds_gep(
                buffer_ty,
                buffer,
                &[i64_ty.const_zero(), start],
                "sign_address",
            )
        }
        .map_err(llvm_error)?;
        let first = builder
            .build_load(self.context.i8_type(), address, "first_digit")
            .map_err(llvm_error)?;
        let first = builder
            .build_select(
                negative,
                self.context.i8_type().const_int(45, false),
                first.into_int_value(),
                "first_character",
            )
            .map_err(llvm_error)?;
        builder
            .build_store(sign_address, first)
            .map_err(llvm_error)?;
        let length = builder
            .build_int_add(next_count, sign_count, "length")
            .map_err(llvm_error)?;
        builder
            .build_call(
                self.assert_writer()?,
                &[sign_address.into(), length.into()],
                "",
            )
            .map_err(llvm_error)?;
        builder.build_return(None).map_err(llvm_error)?;
        self.assertion_integer_writer.set(Some(function));
        Ok(function)
    }
}
