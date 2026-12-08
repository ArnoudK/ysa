//! Conversions between floats and integers. Float values are carried as `f64`;
//! an `f32` value is the `f64` that holds exactly the rounded `f32`. These
//! operations are shared by constant folding and the MIR interpreter, and the
//! native backend lowers the same rules.

use crate::Type;
use crate::integer::{self, IntegerError};

/// Rounds a value to what a variable of the float type `ty` holds.
///
/// `f32` rounds to nearest, ties to even, and values beyond its range become
/// infinities. Untyped floats keep `f64` precision.
///
/// # Errors
/// Returns an error when `ty` is not a float type.
#[expect(
    clippy::cast_possible_truncation,
    reason = "narrowing to f32 is the defined IEEE rounding of a float conversion"
)]
pub fn round_to(ty: &Type, value: f64) -> Result<f64, IntegerError> {
    match ty {
        Type::F32 => Ok(f64::from(value as f32)),
        Type::F64 | Type::ConstFloat => Ok(value),
        _ => Err(IntegerError::InvalidOperation),
    }
}

/// Converts an integer to the nearest value of the float type `target`.
///
/// # Errors
/// Returns an error for a non-integer source, invalid integer storage, or a
/// target that is not a float type.
#[expect(
    clippy::cast_precision_loss,
    reason = "rounding to the nearest float is the defined result of the conversion"
)]
pub fn from_int(target: &Type, source: &Type, value: i64) -> Result<f64, IntegerError> {
    let value = integer::magnitude(source, value)?;
    match target {
        Type::F32 => Ok(f64::from(value as f32)),
        Type::F64 => Ok(value as f64),
        _ => Err(IntegerError::InvalidOperation),
    }
}

/// Converts a float to the integer type `target`, rounding toward zero.
///
/// # Errors
/// Returns `Overflow` for NaN, infinities, and values whose integer part is
/// outside the target range, and `InvalidOperation` for a non-integer target.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the range check above guarantees the truncated value fits in i128"
)]
pub fn to_int(target: &Type, value: f64) -> Result<i64, IntegerError> {
    let (low, high) = int_range(target).ok_or(IntegerError::InvalidOperation)?;
    let whole = value.trunc();
    // Ordered comparisons reject NaN; the bounds are exact powers of two.
    let in_range = whole >= low && whole < high;
    if !in_range {
        return Err(IntegerError::Overflow);
    }
    integer::from_magnitude(whole as i128)
}

/// Returns the half-open float range `[low, high)` whose integer parts fit
/// the integer type `ty`. Both bounds are powers of two (or zero), so they are
/// exact in `f32` and `f64`.
#[must_use]
pub fn int_range(ty: &Type) -> Option<(f64, f64)> {
    let (width, signed) = integer::layout(ty)?;
    let exponent = i32::try_from(width).ok()? - i32::from(signed);
    let high = 2_f64.powi(exponent);
    Some(if signed { (-high, high) } else { (0.0, high) })
}
