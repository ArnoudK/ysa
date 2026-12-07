//! Inline-assembly lowering for the LLVM backend.

use inkwell::{
    AddressSpace, IntPredicate,
    types::{BasicMetadataTypeEnum, BasicTypeEnum},
    values::{BasicMetadataValueEnum, BasicValueEnum, IntValue},
};
use ysa_mir::{MirAsmDirection, MirAsmOperand, Place};
use ysa_sema::Type;

use super::{AttributeLoc, BackendError, FunctionLowerer, TargetArch, operand_type};

/// Returns whether `name` is a pointer-width general-purpose register on `arch`.
fn is_valid_register(arch: TargetArch, name: &str) -> bool {
    match arch {
        TargetArch::X86_64 => matches!(
            name,
            "rax"
                | "rbx"
                | "rcx"
                | "rdx"
                | "rsi"
                | "rdi"
                | "rbp"
                | "rsp"
                | "r8"
                | "r9"
                | "r10"
                | "r11"
                | "r12"
                | "r13"
                | "r14"
                | "r15"
        ),
        TargetArch::Aarch64 => {
            matches!(name, "sp" | "xzr")
                || (name.len() >= 2
                    && name.starts_with('x')
                    && name[1..].bytes().all(|byte| byte.is_ascii_digit())
                    && name[1..].parse::<u32>().is_ok_and(|index| index <= 30))
        }
        TargetArch::None => false,
    }
}

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    /// Lowers one typed inline-assembly statement.
    ///
    /// Every operand is normalized into a pointer-width integer register
    /// value; outputs are written back to their places after the call.
    /// LLVM requires all output constraints before inputs, so `$n` template
    /// references are renumbered from declaration order into that layout.
    #[expect(
        clippy::too_many_lines,
        reason = "inline-asm lowering covers renumbering, normalization, and writeback"
    )]
    pub(super) fn lower_asm_statement(
        &mut self,
        template: &str,
        operands: &[MirAsmOperand],
        clobbers: &[String],
        noreturn: bool,
    ) -> Result<(), BackendError> {
        let i64_ty = self.module.context.i64_type();
        let arch = self.module.target.arch();

        for operand in operands {
            if !is_valid_register(arch, &operand.register) {
                return Err(BackendError::InvalidMir(format!(
                    "`{}` is not a pointer-width general-purpose register on {}",
                    operand.register,
                    self.module.target.arch_name()
                )));
            }
        }
        for clobber in clobbers {
            if clobber != "memory" && !is_valid_register(arch, clobber) {
                return Err(BackendError::InvalidMir(format!(
                    "`{clobber}` is not a valid clobber register or `memory` on {}",
                    self.module.target.arch_name()
                )));
            }
        }

        let mut llvm_operands: Vec<(MirAsmDirection, String, Option<&Place>)> =
            Vec::with_capacity(operands.len());
        let mut args: Vec<BasicMetadataValueEnum<'ctx>> = Vec::new();
        let mut tied_args = Vec::new();
        for operand in operands {
            let place = match (&operand.direction, &operand.place) {
                (MirAsmDirection::In, _) => None,
                (_, Some(place)) => Some(place),
                (direction, None) => {
                    return Err(BackendError::InvalidMir(format!(
                        "inline-assembly `{}` operand without a target place",
                        match direction {
                            MirAsmDirection::Out => "out",
                            _ => "inout",
                        }
                    )));
                }
            };
            if operand.direction != MirAsmDirection::Out {
                let place_ty = match place {
                    Some(place) => self.place_type(place)?,
                    None => operand_type(self.function, &operand.value, self.module.mir)?,
                };
                let raw = self.lower_operand_with_type(&operand.value, Some(&place_ty))?;
                let value = self.scalar_to_i64_register(raw, &place_ty)?.into();
                if operand.direction == MirAsmDirection::In {
                    args.push(value);
                } else {
                    tied_args.push(value);
                }
            }
            let register = format!("{{{}}}", operand.register);
            llvm_operands.push((operand.direction, register, place));
        }
        args.extend(tied_args);

        let outputs: Vec<usize> = llvm_operands
            .iter()
            .enumerate()
            .filter(|(_, (direction, _, _))| !matches!(direction, MirAsmDirection::In))
            .map(|(index, _)| index)
            .collect();
        let inputs: Vec<usize> = llvm_operands
            .iter()
            .enumerate()
            .filter(|(_, (direction, _, _))| matches!(direction, MirAsmDirection::In))
            .map(|(index, _)| index)
            .collect();

        let mut constraints = String::new();
        for &index in &outputs {
            if !constraints.is_empty() {
                constraints.push(',');
            }
            constraints.push('=');
            constraints.push_str(&llvm_operands[index].1);
        }
        for &index in &inputs {
            if !constraints.is_empty() {
                constraints.push(',');
            }
            constraints.push_str(&llvm_operands[index].1);
        }
        // `inout` operands pass their previous value as an extra trailing input
        // tied to their output operand; LLVM rejects the GCC `+` modifier here.
        for (slot, &index) in outputs.iter().enumerate() {
            if matches!(llvm_operands[index].0, MirAsmDirection::InOut) {
                if !constraints.is_empty() {
                    constraints.push(',');
                }
                constraints.push_str(&slot.to_string());
            }
        }
        for clobber in clobbers {
            if !constraints.is_empty() {
                constraints.push(',');
            }
            constraints.push_str("~{");
            constraints.push_str(clobber);
            constraints.push('}');
        }

        // Renumber `$N` references from declaration order into LLVM order.
        let mut llvm_index_of = vec![0usize; operands.len()];
        for (slot, &index) in outputs.iter().chain(inputs.iter()).enumerate() {
            llvm_index_of[index] = slot;
        }
        let renumbered = renumber_asm_template(template, &llvm_index_of)?;

        let mut param_types: Vec<BasicTypeEnum<'ctx>> = Vec::new();
        // Only inputs and `inout` operands are passed as call arguments;
        // pure outputs arrive through the return value.
        param_types.resize_with(inputs.len(), || i64_ty.into());
        for &index in &outputs {
            if matches!(llvm_operands[index].0, MirAsmDirection::InOut) {
                param_types.push(i64_ty.into());
            }
        }
        let metadata_params: Vec<BasicMetadataTypeEnum<'ctx>> =
            param_types.iter().map(|ty| (*ty).into()).collect();
        let fn_type = match outputs.len() {
            0 => self
                .module
                .context
                .void_type()
                .fn_type(&metadata_params, false),
            1 => i64_ty.fn_type(&metadata_params, false),
            _ => {
                let results: Vec<inkwell::types::BasicTypeEnum<'ctx>> =
                    (0..outputs.len()).map(|_| i64_ty.into()).collect();
                self.module
                    .context
                    .struct_type(&results, false)
                    .fn_type(&metadata_params, false)
            }
        };
        let asm_fn = self.module.context.create_inline_asm(
            fn_type,
            renumbered,
            constraints,
            true,
            false,
            None,
            false,
        );

        let call = self
            .builder
            .build_indirect_call(fn_type, asm_fn, &args, "asm")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        // Assembly never touches managed references, so statepoint rewriting
        // must leave these calls alone.
        call.add_attribute(
            AttributeLoc::Function,
            self.module
                .context
                .create_string_attribute("gc-leaf-function", ""),
        );

        let mut out_values: Vec<IntValue<'ctx>> = Vec::new();
        if outputs.len() == 1 {
            out_values.push(
                call.try_as_basic_value()
                    .basic()
                    .ok_or_else(|| BackendError::InvalidMir("asm returned no value".into()))?
                    .into_int_value(),
            );
        } else if outputs.len() > 1 {
            let aggregate = call
                .try_as_basic_value()
                .basic()
                .ok_or_else(|| BackendError::InvalidMir("asm returned no value".into()))?
                .into_struct_value();
            for slot in 0..outputs.len() {
                out_values.push(
                    self.builder
                        .build_extract_value(
                            aggregate,
                            crate::llvm_index(slot, "asm result")?,
                            "asm_out",
                        )
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                        .into_int_value(),
                );
            }
        }

        for (slot, &index) in outputs.iter().enumerate() {
            let (_, _, place) = &llvm_operands[index];
            let place = place.as_ref().ok_or_else(|| {
                BackendError::InvalidMir("asm output operand without a target place".into())
            })?;
            let place_ty = self.place_type(place)?;
            let ptr = self.lower_place_ptr(place)?;
            let written = self.i64_register_to_declared(out_values[slot], &place_ty)?;
            self.store_value(ptr, &place_ty, written)?;
        }

        if noreturn {
            self.builder
                .build_unreachable()
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
        }
        Ok(())
    }

    /// Converts any pointer-width scalar into a raw `i64` register value.
    fn scalar_to_i64_register(
        &self,
        value: BasicValueEnum<'ctx>,
        ty: &Type,
    ) -> Result<IntValue<'ctx>, BackendError> {
        let as_int = match value {
            BasicValueEnum::IntValue(int) => int,
            BasicValueEnum::PointerValue(pointer) => self
                .builder
                .build_ptr_to_int(pointer, self.module.context.i64_type(), "asm_ptr_int")
                .map_err(|error| BackendError::Llvm(error.to_string()))?,
            other => {
                return Err(BackendError::InvalidMir(format!(
                    "inline-assembly operands must be scalar plain data, found `{}`",
                    other.get_type()
                )));
            }
        };
        if matches!(ty, Type::Bool) {
            return self
                .builder
                .build_int_z_extend(as_int, self.module.context.i64_type(), "asm_bool_widen")
                .map_err(|error| BackendError::Llvm(error.to_string()));
        }
        Ok(as_int)
    }

    /// Converts a raw `i64` register result back into a declared place type.
    fn i64_register_to_declared(
        &self,
        bits: IntValue<'ctx>,
        ty: &Type,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if matches!(ty, Type::Bool) {
            let zero = self.module.context.i64_type().const_int(0, false);
            let flag = self
                .builder
                .build_int_compare(IntPredicate::NE, bits, zero, "asm_bool_narrow")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            return Ok(flag.into());
        }
        if let Type::Pointer { .. } | Type::UnknownArray { .. } = ty {
            let pointer = self
                .builder
                .build_int_to_ptr(
                    bits,
                    self.module.context.ptr_type(AddressSpace::default()),
                    "asm_int_ptr",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            return Ok(pointer.into());
        }
        let target = self.module.integer_type_for(ty)?;
        let narrowed = if target.get_bit_width() >= 64 {
            bits
        } else {
            self.builder
                .build_int_truncate(bits, target, "asm_reg_narrow")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        Ok(narrowed.into())
    }
}

/// Rewrites `$N` operand references from declaration order into LLVM
/// constraint order (outputs first, then inputs).
fn renumber_asm_template(template: &str, llvm_index_of: &[usize]) -> Result<String, BackendError> {
    let mut result = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(current) = chars.next() {
        if current != '$' {
            result.push(current);
            continue;
        }
        match chars.peek() {
            Some('$') => {
                result.push_str("$$");
                chars.next();
            }
            Some('{') => {
                chars.next();
                let mut number = String::new();
                while let Some(digit) = chars.peek() {
                    if !digit.is_ascii_digit() {
                        break;
                    }
                    number.push(*digit);
                    chars.next();
                }
                let declared: usize = number.parse().map_err(|_| {
                    BackendError::InvalidMir(format!(
                        "inline-assembly operand reference `${{{number}}}` is invalid"
                    ))
                })?;
                let mapped = llvm_index_of.get(declared).ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "inline-assembly references operand `${{{declared}}}`, but only {} operands exist",
                        llvm_index_of.len()
                    ))
                })?;
                result.push_str("${");
                result.push_str(&mapped.to_string());
                let mut closed = false;
                for modifier in chars.by_ref() {
                    result.push(modifier);
                    if modifier == '}' {
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    return Err(BackendError::InvalidMir(
                        "inline-assembly operand reference is missing `}`".into(),
                    ));
                }
            }
            Some(digit) if digit.is_ascii_digit() => {
                let mut number = String::new();
                while let Some(digit) = chars.peek() {
                    if !digit.is_ascii_digit() {
                        break;
                    }
                    number.push(*digit);
                    chars.next();
                }
                let declared: usize = number.parse().map_err(|_| {
                    BackendError::InvalidMir(format!(
                        "inline-assembly operand reference `${number}` is out of range"
                    ))
                })?;
                let mapped = *llvm_index_of.get(declared).ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "inline-assembly references operand `${declared}`, but only {} operands exist",
                        llvm_index_of.len()
                    ))
                })?;
                result.push('$');
                result.push_str(&mapped.to_string());
            }
            _ => result.push('$'),
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::renumber_asm_template;

    #[test]
    fn renumbers_plain_and_modified_references_and_preserves_escaped_dollars() {
        let result = renumber_asm_template("mov ${0:w}, $1; $$12; ${1:x}", &[1, 0]);
        assert_eq!(result.ok().as_deref(), Some("mov ${1:w}, $0; $$12; ${0:x}"));
        for template in ["${2:w}", "${0:w", "${:w}"] {
            assert!(
                renumber_asm_template(template, &[1, 0]).is_err(),
                "{template}"
            );
        }
    }
}
