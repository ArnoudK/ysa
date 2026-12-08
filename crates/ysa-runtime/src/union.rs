//! Untagged-union bit-level codec shared by place reads and writes.
//!
//! Union members are fixed-width scalars, so every read reinterprets the
//! low bits of the overlapping storage as the accessed member's type and
//! every write replaces the storage zero-padded beyond the member width.
//! This matches the native backend, which lowers union storage to one
//! max-width integer.

use ysa_sema::{Type, UnsignedRepr};

use crate::types::{RuntimeError, RuntimeValue};

/// Returns the storage bit width of one scalar member.
pub(super) fn member_width(ty: &Type) -> u32 {
    match ty {
        Type::Bool
        | Type::I8
        | Type::U8
        | Type::Flags {
            repr: UnsignedRepr::U8,
            ..
        } => 8,
        Type::I16
        | Type::U16
        | Type::Flags {
            repr: UnsignedRepr::U16,
            ..
        } => 16,
        Type::I32 | Type::U32 | Type::F32 => 32,
        _ => 64,
    }
}

/// Encodes one scalar runtime value into its little-endian bit pattern.
pub(super) fn scalar_to_bits(
    value: &RuntimeValue,
    ty: &Type,
    source_path: Option<&String>,
    span: Option<ysa_diagnostics::Span>,
) -> Result<i64, RuntimeError> {
    let mismatch = |expected: &str| {
        Err(RuntimeError::message(
            format!("union member requires `{expected}`"),
            source_path.cloned(),
            span,
        ))
    };
    let _ = source_path;
    match ty {
        Type::Bool => match value {
            RuntimeValue::Bool(flag) => Ok(i64::from(*flag)),
            _ => mismatch("bool"),
        },
        Type::F32 => match value {
            RuntimeValue::F32(bits) => Ok(i64::from(*bits)),
            _ => mismatch("f32"),
        },
        Type::F64 => match value {
            RuntimeValue::F64(bits) => i64::try_from(*bits).map_err(|_| {
                RuntimeError::message(
                    "union f64 bit pattern exceeds the signed range",
                    source_path.cloned(),
                    span,
                )
            }),
            _ => mismatch("f64"),
        },
        Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::ISize
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::USize
        | Type::Flags { .. } => match value {
            RuntimeValue::Int(raw) => Ok(truncate_bits(*raw, member_width(ty))),
            _ => mismatch(ty.display().as_str()),
        },
        _ => mismatch(ty.display().as_str()),
    }
}

/// Decodes the low bits of union storage as one scalar member value.
pub(super) fn bits_to_scalar(bits: i64, ty: &Type) -> RuntimeValue {
    let width = member_width(ty);
    match ty {
        Type::Bool => RuntimeValue::Bool(bits & 1 != 0),
        Type::F32 => {
            let low = u32::try_from(u64::try_from(truncate_bits(bits, width)).unwrap_or(0));
            RuntimeValue::F32(low.unwrap_or(0))
        }
        Type::F64 => RuntimeValue::F64(truncate_bits(bits, width).cast_unsigned()),
        Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::ISize
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::USize
        | Type::Flags { .. } => {
            if matches!(
                ty,
                Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::ISize
            ) {
                RuntimeValue::Int(sign_extend(truncate_bits(bits, width), width))
            } else {
                RuntimeValue::Int(truncate_bits(bits, width))
            }
        }
        _ => RuntimeValue::Int(truncate_bits(bits, width)),
    }
}

/// Keeps only the low `width` bits.
fn truncate_bits(bits: i64, width: u32) -> i64 {
    if width >= 64 {
        return bits;
    }
    bits & ((1i64 << width) - 1)
}

/// Sign-extends the low `width` bits to the full i64 range.
fn sign_extend(bits: i64, width: u32) -> i64 {
    if width == 0 || width >= 64 {
        return bits;
    }
    let shift = 64 - width;
    (bits << shift) >> shift
}
