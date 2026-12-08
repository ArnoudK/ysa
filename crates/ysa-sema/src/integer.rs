//! Integer values use signed storage for signed types and raw bits for `u64`.
//! These operations are shared by constant folding and both interpreters.

use crate::{BinaryOp, CompareOp, Type};

/// The reason an integer operation cannot produce a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntegerError {
    /// The value is outside the destination type's range.
    Overflow,
    /// Division or remainder has a zero divisor.
    DivideByZero,
    /// A shift exceeds the operand width or has a negative count.
    InvalidShift {
        /// The supplied shift count, interpreted with its declared signedness.
        count: i128,
        /// The left operand's bit width.
        width: u32,
    },
    /// The requested type or operator is not an integer operation.
    InvalidOperation,
}

/// Returns the width and signedness of an integer type on supported targets.
#[must_use]
pub fn layout(ty: &Type) -> Option<(u32, bool)> {
    Some(match ty {
        Type::I8 => (8, true),
        Type::U8 => (8, false),
        Type::I16 => (16, true),
        Type::U16 => (16, false),
        Type::I32 => (32, true),
        Type::U32 => (32, false),
        Type::I64 | Type::ISize | Type::ConstInt => (64, true),
        Type::U64 | Type::USize => (64, false),
        _ => return None,
    })
}

/// Returns the source name of a sized integer type.
#[must_use]
pub fn name(ty: &Type) -> Option<&'static str> {
    Some(match ty {
        Type::I8 => "i8",
        Type::U8 => "u8",
        Type::I16 => "i16",
        Type::U16 => "u16",
        Type::I32 => "i32",
        Type::U32 => "u32",
        Type::I64 => "i64",
        Type::U64 => "u64",
        Type::ISize => "isize",
        Type::USize => "usize",
        _ => return None,
    })
}

/// Reads a stored value according to its signedness, without losing `u64` bits.
///
/// # Errors
/// Returns an error for non-integer types or storage outside the declared range.
pub fn magnitude(ty: &Type, value: i64) -> Result<i128, IntegerError> {
    let (width, signed) = layout(ty).ok_or(IntegerError::InvalidOperation)?;
    let value = if width == 64 && !signed {
        i128::from(value.cast_unsigned())
    } else {
        i128::from(value)
    };
    let (min, max) = bounds(width, signed);
    if (min..=max).contains(&value) {
        Ok(value)
    } else {
        Err(IntegerError::Overflow)
    }
}

/// Returns the smallest and largest value of an integer layout.
#[must_use]
pub fn bounds(width: u32, signed: bool) -> (i128, i128) {
    if signed {
        (-(1_i128 << (width - 1)), (1_i128 << (width - 1)) - 1)
    } else {
        (0, (1_i128 << width) - 1)
    }
}

/// Converts a mathematical integer to the shared lossless integer storage.
///
/// # Errors
/// Returns an error for values below `i64::MIN` or above `u64::MAX`.
pub fn from_magnitude(value: i128) -> Result<i64, IntegerError> {
    if value > i128::from(i64::MAX) {
        u64::try_from(value)
            .map(u64::cast_signed)
            .map_err(|_| IntegerError::Overflow)
    } else {
        i64::try_from(value).map_err(|_| IntegerError::Overflow)
    }
}

/// Converts an integer value with a checked range conversion.
///
/// # Errors
/// Returns an error for invalid source storage, non-integer types, or destination overflow.
pub fn cast(target: &Type, source: &Type, value: i64) -> Result<i64, IntegerError> {
    let value = magnitude(source, value)?;
    let (width, signed) = layout(target).ok_or(IntegerError::InvalidOperation)?;
    let (min, max) = bounds(width, signed);
    if !(min..=max).contains(&value) {
        return Err(IntegerError::Overflow);
    }
    from_magnitude(value)
}

/// Keeps the destination's low bits when converting to a strictly narrower type.
///
/// # Errors
/// Returns an error for invalid source storage, non-integer types, or a destination that is not narrower.
pub fn truncate(target: &Type, source: &Type, value: i64) -> Result<i64, IntegerError> {
    let (bits, signed) = layout(target).ok_or(IntegerError::InvalidOperation)?;
    let (source_bits, _) = layout(source).ok_or(IntegerError::InvalidOperation)?;
    if bits >= source_bits {
        return Err(IntegerError::InvalidOperation);
    }
    magnitude(source, value)?;
    let mask = (1_u64 << bits) - 1;
    let truncated = value.cast_unsigned() & mask;
    Ok(if signed && truncated & (1_u64 << (bits - 1)) != 0 {
        (truncated | !mask).cast_signed()
    } else {
        truncated.cast_signed()
    })
}

/// Evaluates an integer comparison with the declared width and signedness.
///
/// # Errors
/// Returns an error for invalid integer storage or a non-integer comparison.
pub fn compare(ty: &Type, op: CompareOp, lhs: i64, rhs: i64) -> Result<bool, IntegerError> {
    let lhs = magnitude(ty, lhs)?;
    let rhs = magnitude(ty, rhs)?;
    Ok(match op {
        CompareOp::Eq => lhs == rhs,
        CompareOp::Lt => lhs < rhs,
        CompareOp::Le => lhs <= rhs,
        CompareOp::Gt => lhs > rhs,
        CompareOp::Ge => lhs >= rhs,
        _ => return Err(IntegerError::InvalidOperation),
    })
}

macro_rules! operation {
    ($name:ident, $ty:ty) => {
        fn $name(op: BinaryOp, left: i128, right: i128) -> Result<i128, IntegerError> {
            let lhs = <$ty>::try_from(left).map_err(|_| IntegerError::Overflow)?;
            let rhs = <$ty>::try_from(right).map_err(|_| IntegerError::Overflow)?;
            let value = match op {
                BinaryOp::Add => lhs.checked_add(rhs).ok_or(IntegerError::Overflow)?,
                BinaryOp::Sub => lhs.checked_sub(rhs).ok_or(IntegerError::Overflow)?,
                BinaryOp::Mul => lhs.checked_mul(rhs).ok_or(IntegerError::Overflow)?,
                BinaryOp::Div | BinaryOp::Rem => {
                    if rhs == 0 {
                        return Err(IntegerError::DivideByZero);
                    }
                    if op == BinaryOp::Div {
                        lhs.checked_div(rhs)
                    } else {
                        lhs.checked_rem(rhs)
                    }
                    .ok_or(IntegerError::Overflow)?
                }
                BinaryOp::AddWrap => lhs.wrapping_add(rhs),
                BinaryOp::SubWrap => lhs.wrapping_sub(rhs),
                BinaryOp::MulWrap => lhs.wrapping_mul(rhs),
                BinaryOp::AddSat => lhs.saturating_add(rhs),
                BinaryOp::SubSat => lhs.saturating_sub(rhs),
                BinaryOp::MulSat => lhs.saturating_mul(rhs),
                BinaryOp::BitAnd => lhs & rhs,
                BinaryOp::BitOr => lhs | rhs,
                BinaryOp::BitXor => lhs ^ rhs,
                BinaryOp::BitShl | BinaryOp::BitShr => {
                    if !(0..i128::from(<$ty>::BITS)).contains(&right) {
                        return Err(IntegerError::InvalidShift {
                            count: right,
                            width: <$ty>::BITS,
                        });
                    }
                    let shift = u32::try_from(right).map_err(|_| IntegerError::Overflow)?;
                    if op == BinaryOp::BitShl {
                        lhs << shift
                    } else {
                        lhs >> shift
                    }
                }
                BinaryOp::BitRotL | BinaryOp::BitRotR => {
                    let shift = u32::try_from(right.rem_euclid(i128::from(<$ty>::BITS)))
                        .map_err(|_| IntegerError::Overflow)?;
                    if op == BinaryOp::BitRotL {
                        lhs.rotate_left(shift)
                    } else {
                        lhs.rotate_right(shift)
                    }
                }
                _ => return Err(IntegerError::InvalidOperation),
            };
            Ok(i128::from(value))
        }
    };
}

operation!(i8_operation, i8);
operation!(u8_operation, u8);
operation!(i16_operation, i16);
operation!(u16_operation, u16);
operation!(i32_operation, i32);
operation!(u32_operation, u32);
operation!(i64_operation, i64);
operation!(u64_operation, u64);

/// Evaluates a checked, wrapping, saturating, or bitwise integer operation.
///
/// # Errors
/// Returns an error for invalid operands, checked overflow, zero divisors, or invalid shifts.
pub fn binary(ty: &Type, op: BinaryOp, lhs: i64, rhs: i64) -> Result<i64, IntegerError> {
    let lhs = magnitude(ty, lhs)?;
    let rhs = magnitude(ty, rhs)?;
    let value = match ty {
        Type::I8 => i8_operation(op, lhs, rhs),
        Type::U8 => u8_operation(op, lhs, rhs),
        Type::I16 => i16_operation(op, lhs, rhs),
        Type::U16 => u16_operation(op, lhs, rhs),
        Type::I32 => i32_operation(op, lhs, rhs),
        Type::U32 => u32_operation(op, lhs, rhs),
        Type::I64 | Type::ISize | Type::ConstInt => i64_operation(op, lhs, rhs),
        Type::U64 | Type::USize => u64_operation(op, lhs, rhs),
        _ => return Err(IntegerError::InvalidOperation),
    }?;
    from_magnitude(value)
}
