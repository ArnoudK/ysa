use smallvec::SmallVec;
use ysa_target::Target;

use crate::{AggregateType, ProcTypeParam, Type};

/// Field layout supplied by a declaration lookup for native C classification.
#[derive(Clone, Copy, Debug)]
pub enum NativeCAggregateFields<'a> {
    /// Sequential fields of a structure.
    Struct(&'a [Type]),
    /// Overlapping union storage, currently unsupported in native C signatures.
    Union,
    /// A tag that declares its representation: it crosses the C ABI as this
    /// unsigned integer.
    Tag(&'a Type),
    /// A tag without a representation, which has no C form.
    UnrepresentedTag,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Public native cabi register kind representation.
pub enum NativeCAbiRegisterKind {
    /// Represents the integer form.
    Integer {
        /// Number of significant bytes carried by the integer register.
        size: u64,
    },
    /// Represents the float32 form.
    Float32,
    /// Represents the float64 form.
    Float64,
    /// Represents the vector2 f32 form.
    Vector2F32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Public native caggregate pass mode representation.
pub enum NativeCAggregatePassMode {
    /// Represents the direct form.
    Direct(NativeCAbiRegisterKind),
    /// Represents the split form.
    Split(Vec<NativeCAbiRegisterKind>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Target-specific return convention for one native C aggregate.
pub enum NativeCAggregateReturnMode {
    /// Return through one or more explicit ABI register values.
    Registers(NativeCAggregatePassMode),
    /// Return the semantic aggregate directly, used for `AArch64` homogeneous float aggregates.
    Aggregate,
    /// Return through caller-provided storage passed as the target's hidden result pointer.
    Indirect {
        /// Aggregate size in bytes.
        size: u64,
        /// Aggregate ABI alignment in bytes.
        align: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RegisterClass {
    Integer,
    Sse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScalarPieceKind {
    Integer,
    Float32,
    Float64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScalarPiece {
    offset: u64,
    size: u64,
    kind: ScalarPieceKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    size: u64,
    align: u64,
}

/// Classifies how a native C aggregate is passed on the selected target.
///
/// # Errors
///
/// Returns an error when the aggregate layout is unavailable or unsupported by the target ABI.
pub fn classify_native_c_aggregate_pass_mode<'a, F>(
    aggregate: &AggregateType,
    target: Target,
    lookup_fields: F,
) -> Result<NativeCAggregatePassMode, String>
where
    F: Fn(&AggregateType) -> Option<NativeCAggregateFields<'a>> + Copy,
{
    let mut pieces = Vec::new();
    let layout = aggregate_layout(
        &Type::Aggregate(aggregate.clone()),
        0,
        target,
        lookup_fields,
        &mut pieces,
    )
    .map_err(|message| format!("extern C aggregate ABI for `{}` {message}", aggregate.name))?;
    classify_aggregate_pass_mode(aggregate.name.as_ref(), layout, &pieces, target)
}

/// Classifies how a native C aggregate is returned on the selected target.
///
/// # Errors
///
/// Returns an error when the aggregate layout is unavailable or unsupported by the target ABI.
pub fn classify_native_c_aggregate_return_mode<'a, F>(
    aggregate: &AggregateType,
    target: Target,
    lookup_fields: F,
) -> Result<NativeCAggregateReturnMode, String>
where
    F: Fn(&AggregateType) -> Option<NativeCAggregateFields<'a>> + Copy,
{
    let mut pieces = Vec::new();
    let layout = aggregate_layout(
        &Type::Aggregate(aggregate.clone()),
        0,
        target,
        lookup_fields,
        &mut pieces,
    )
    .map_err(|message| format!("extern C aggregate ABI for `{}` {message}", aggregate.name))?;
    if layout.size == 0 {
        return Err(format!(
            "for `{}` is not supported yet because empty extern C aggregates are not supported",
            aggregate.name
        ));
    }
    match target {
        Target::LINUX_X86_64 if layout.size > 16 => Ok(NativeCAggregateReturnMode::Indirect {
            size: layout.size,
            align: layout.align,
        }),
        Target::LINUX_X86_64 => {
            classify_aggregate_pass_mode(aggregate.name.as_ref(), layout, &pieces, target)
                .map(NativeCAggregateReturnMode::Registers)
        }
        Target::WINDOWS_X86_64 if !matches!(layout.size, 1 | 2 | 4 | 8) => {
            Ok(NativeCAggregateReturnMode::Indirect {
                size: layout.size,
                align: layout.align,
            })
        }
        Target::WINDOWS_X86_64 => Ok(NativeCAggregateReturnMode::Registers(
            NativeCAggregatePassMode::Direct(NativeCAbiRegisterKind::Integer { size: layout.size }),
        )),
        Target::LINUX_AARCH64 => Ok(classify_aarch64_aggregate_return(layout, &pieces)),
        _ => Err(format!(
            "for `{}` is not supported yet on target `{}`",
            aggregate.name,
            target.name()
        )),
    }
}

/// Classifies native C aggregate fields without a declaration lookup.
///
/// # Errors
///
/// Returns an error when a field layout or the resulting aggregate ABI is unsupported.
pub fn classify_native_c_aggregate_fields_pass_mode(
    aggregate_name: &str,
    field_types: &[Type],
    target: Target,
) -> Result<NativeCAggregatePassMode, String> {
    let mut pieces = Vec::new();
    let layout = fields_layout(field_types, 0, target, |_aggregate| None, &mut pieces)
        .map_err(|message| format!("extern C aggregate ABI for `{aggregate_name}` {message}"))?;
    classify_aggregate_pass_mode(aggregate_name, layout, &pieces, target)
}

/// Classifies a native C aggregate return from field types without a declaration lookup.
///
/// # Errors
///
/// Returns an error when a field layout or the resulting aggregate ABI is unsupported.
pub fn classify_native_c_aggregate_fields_return_mode(
    aggregate_name: &str,
    field_types: &[Type],
    target: Target,
) -> Result<NativeCAggregateReturnMode, String> {
    let mut pieces = Vec::new();
    let layout = fields_layout(field_types, 0, target, |_aggregate| None, &mut pieces)
        .map_err(|message| format!("extern C aggregate ABI for `{aggregate_name}` {message}"))?;
    if layout.size == 0 {
        return Err(format!(
            "for `{aggregate_name}` is not supported yet because empty extern C aggregates are not supported"
        ));
    }
    match target {
        Target::LINUX_X86_64 if layout.size > 16 => Ok(NativeCAggregateReturnMode::Indirect {
            size: layout.size,
            align: layout.align,
        }),
        Target::LINUX_X86_64 => {
            classify_aggregate_pass_mode(aggregate_name, layout, &pieces, target)
                .map(NativeCAggregateReturnMode::Registers)
        }
        Target::WINDOWS_X86_64 if !matches!(layout.size, 1 | 2 | 4 | 8) => {
            Ok(NativeCAggregateReturnMode::Indirect {
                size: layout.size,
                align: layout.align,
            })
        }
        Target::WINDOWS_X86_64 => Ok(NativeCAggregateReturnMode::Registers(
            NativeCAggregatePassMode::Direct(NativeCAbiRegisterKind::Integer { size: layout.size }),
        )),
        Target::LINUX_AARCH64 => Ok(classify_aarch64_aggregate_return(layout, &pieces)),
        _ => Err(format!(
            "for `{aggregate_name}` is not supported yet on target `{}`",
            target.name()
        )),
    }
}

/// Where a procedure value may stand in a C signature.
#[derive(Clone, Copy)]
enum ProcValues {
    /// An extern's parameter. The argument is a named YSA procedure, and C
    /// calls it through the C-ABI entry point the compiler generates for it.
    Callbacks,
    /// Anywhere else. A procedure value there would come from C as a function
    /// pointer, which YSA cannot call in the C convention.
    Rejected,
}

/// Validates every type in the signature of an extern C procedure, which YSA
/// calls. Its parameters may be callbacks.
///
/// # Errors
///
/// Returns an error when the value is not a procedure or a signature type is unsupported.
pub fn validate_native_c_extern_proc_signature<'a, F>(
    ty: &Type,
    target: Target,
    lookup_fields: F,
) -> Result<(), String>
where
    F: Fn(&AggregateType) -> Option<NativeCAggregateFields<'a>> + Copy,
{
    validate_proc_signature(ty, target, lookup_fields, ProcValues::Callbacks)
}

/// Validates every type in the signature of a YSA procedure that C enters
/// through a C-ABI entry point: an export or a callback. Procedure values
/// cannot appear in it.
///
/// # Errors
///
/// Returns an error when the value is not a procedure or a signature type is unsupported.
pub fn validate_native_c_entry_signature<'a, F>(
    ty: &Type,
    target: Target,
    lookup_fields: F,
) -> Result<(), String>
where
    F: Fn(&AggregateType) -> Option<NativeCAggregateFields<'a>> + Copy,
{
    validate_proc_signature(ty, target, lookup_fields, ProcValues::Rejected)
}

fn validate_proc_signature<'a, F>(
    ty: &Type,
    target: Target,
    lookup_fields: F,
    params_may_be: ProcValues,
) -> Result<(), String>
where
    F: Fn(&AggregateType) -> Option<NativeCAggregateFields<'a>> + Copy,
{
    let Type::Proc {
        params,
        return_type,
        ..
    } = ty
    else {
        return Err("extern proc value must carry proc type".to_string());
    };

    for ProcTypeParam { ty, .. } in params.iter() {
        validate_native_c_value(ty, target, lookup_fields, params_may_be)?;
    }
    validate_native_c_extern_return_type_support(return_type, target, lookup_fields)
}

fn validate_native_c_extern_return_type_support<'a, F>(
    ty: &Type,
    target: Target,
    lookup_fields: F,
) -> Result<(), String>
where
    F: Fn(&AggregateType) -> Option<NativeCAggregateFields<'a>> + Copy,
{
    if let Some(result) = native_c_tag_support(ty, lookup_fields) {
        return result;
    }
    match ty {
        Type::Aggregate(aggregate) => {
            classify_native_c_aggregate_return_mode(aggregate, target, lookup_fields).map(|_| ())
        }
        Type::FixedArray { .. } => {
            Err("extern C procedures cannot return fixed arrays by value".to_string())
        }
        _ => validate_native_c_value(ty, target, lookup_fields, ProcValues::Rejected),
    }
}

/// Validates native C ABI support for one value in a signature.
fn validate_native_c_value<'a, F>(
    ty: &Type,
    target: Target,
    lookup_fields: F,
    proc_values: ProcValues,
) -> Result<(), String>
where
    F: Fn(&AggregateType) -> Option<NativeCAggregateFields<'a>> + Copy,
{
    if let Some(result) = native_c_tag_support(ty, lookup_fields) {
        return result;
    }
    match ty {
        Type::Unit
        | Type::Bool
        | Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::USize
        | Type::ISize
        | Type::Flags { .. }
        | Type::F32
        | Type::F64
        | Type::Pointer { .. }
        | Type::UnknownArray { .. } => Ok(()),
        Type::Proc { .. } => match proc_values {
            ProcValues::Callbacks => validate_native_c_entry_signature(ty, target, lookup_fields),
            ProcValues::Rejected => Err(rejected_proc_value(ty)),
        },
        Type::FixedArray { element, .. } => {
            validate_native_c_value(element, target, lookup_fields, ProcValues::Rejected)
        }
        Type::Aggregate(aggregate) => {
            classify_native_c_aggregate_pass_mode(aggregate, target, lookup_fields).map(|_| ())
        }
        other => Err(format!(
            "extern C type `{}` is not supported yet",
            other.display()
        )),
    }
}

fn rejected_proc_value(ty: &Type) -> String {
    format!(
        "procedure type `{}` crosses the C ABI only as a callback parameter of an extern; YSA cannot call a C function pointer",
        ty.display()
    )
}

/// A tag passes the C ABI as its representation, a scalar on every target.
/// `None` when `ty` is not a tag.
fn native_c_tag_support<'a, F>(ty: &Type, lookup_fields: F) -> Option<Result<(), String>>
where
    F: Fn(&AggregateType) -> Option<NativeCAggregateFields<'a>> + Copy,
{
    let Type::Aggregate(aggregate) = ty else {
        return None;
    };
    match lookup_fields(aggregate)? {
        NativeCAggregateFields::Tag(_) => Some(Ok(())),
        NativeCAggregateFields::UnrepresentedTag => Some(Err(format!(
            "extern C ABI {}",
            unrepresented_tag(aggregate)
        ))),
        NativeCAggregateFields::Struct(_) | NativeCAggregateFields::Union => None,
    }
}

fn unrepresented_tag(aggregate: &AggregateType) -> String {
    format!(
        "for tag `{}` is not supported: only a tag that declares its representation, as in `tag(u32) {{ ... }}`, crosses the C ABI",
        aggregate.name
    )
}

fn classify_aggregate_pass_mode(
    aggregate_name: &str,
    layout: Layout,
    pieces: &[ScalarPiece],
    target: Target,
) -> Result<NativeCAggregatePassMode, String> {
    if target == Target::WINDOWS_X86_64 {
        if matches!(layout.size, 1 | 2 | 4 | 8) {
            return Ok(NativeCAggregatePassMode::Direct(
                NativeCAbiRegisterKind::Integer { size: layout.size },
            ));
        }
        return Err(format!(
            "for `{aggregate_name}` requires an indirect Windows argument; pass a pointer explicitly"
        ));
    }
    classify_sysv_x86_64_aggregate(aggregate_name, layout, pieces, target)
}

fn classify_sysv_x86_64_aggregate(
    aggregate_name: &str,
    layout: Layout,
    pieces: &[ScalarPiece],
    target: Target,
) -> Result<NativeCAggregatePassMode, String> {
    if target != Target::LINUX_X86_64 {
        return Err(format!(
            "for `{aggregate_name}` is not supported yet on target `{}`; aggregate extern C ABI beyond plain scalars is currently implemented only for Linux x86_64",
            target.name()
        ));
    }

    if layout.size == 0 {
        return Err(format!(
            "for `{aggregate_name}` is not supported yet because empty extern C aggregates are not supported"
        ));
    }

    if layout.size > 16 {
        return Err(format!(
            "for `{aggregate_name}` is not supported yet; only aggregates up to 16 bytes are currently supported"
        ));
    }

    let eightbyte_count = layout.size.div_ceil(8);
    let eightbyte_capacity = usize::try_from(eightbyte_count)
        .map_err(|_| format!("for `{aggregate_name}` requires too many ABI register chunks"))?;
    let mut regs = Vec::with_capacity(eightbyte_capacity);
    for index in 0..eightbyte_count {
        let start = index * 8;
        let size = (layout.size - start).min(8);
        let chunk_pieces = pieces
            .iter()
            .copied()
            .filter(|piece| piece.offset >= start && piece.offset + piece.size <= start + 8)
            .collect::<SmallVec<[_; 4]>>();
        let Some(reg) = classify_eightbyte(size, start, &chunk_pieces) else {
            return Err(format!(
                "for `{aggregate_name}` is not supported yet; unsupported x86_64 register classification in byte range {}..{}",
                start,
                start + size
            ));
        };
        regs.push(reg);
    }

    Ok(if regs.len() == 1 {
        NativeCAggregatePassMode::Direct(regs[0])
    } else {
        NativeCAggregatePassMode::Split(regs)
    })
}

fn classify_aarch64_aggregate_return(
    layout: Layout,
    pieces: &[ScalarPiece],
) -> NativeCAggregateReturnMode {
    if is_aarch64_homogeneous_float_aggregate(pieces) {
        return NativeCAggregateReturnMode::Aggregate;
    }
    if layout.size > 16 {
        return NativeCAggregateReturnMode::Indirect {
            size: layout.size,
            align: layout.align,
        };
    }
    let regs = (0..layout.size.div_ceil(8))
        .map(|index| NativeCAbiRegisterKind::Integer {
            size: if index == 0 && layout.size <= 8 {
                layout.size
            } else {
                8
            },
        })
        .collect::<Vec<_>>();
    let mode = if regs.len() == 1 {
        NativeCAggregatePassMode::Direct(regs[0])
    } else {
        NativeCAggregatePassMode::Split(regs)
    };
    NativeCAggregateReturnMode::Registers(mode)
}

fn is_aarch64_homogeneous_float_aggregate(pieces: &[ScalarPiece]) -> bool {
    let Some(first) = pieces.first() else {
        return false;
    };
    matches!(
        first.kind,
        ScalarPieceKind::Float32 | ScalarPieceKind::Float64
    ) && (1..=4).contains(&pieces.len())
        && pieces.iter().all(|piece| piece.kind == first.kind)
}

fn classify_eightbyte(
    size: u64,
    base_offset: u64,
    pieces: &[ScalarPiece],
) -> Option<NativeCAbiRegisterKind> {
    let class = pieces.iter().fold(None, |class, piece| {
        let piece_class = match piece.kind {
            ScalarPieceKind::Integer => RegisterClass::Integer,
            ScalarPieceKind::Float32 | ScalarPieceKind::Float64 => RegisterClass::Sse,
        };
        Some(match (class, piece_class) {
            (None, next) => next,
            (Some(RegisterClass::Integer), _) | (_, RegisterClass::Integer) => {
                RegisterClass::Integer
            }
            (Some(RegisterClass::Sse), RegisterClass::Sse) => RegisterClass::Sse,
        })
    })?;

    match class {
        RegisterClass::Integer => Some(NativeCAbiRegisterKind::Integer { size }),
        RegisterClass::Sse => classify_sse_eightbyte(base_offset, pieces),
    }
}

fn classify_sse_eightbyte(
    base_offset: u64,
    pieces: &[ScalarPiece],
) -> Option<NativeCAbiRegisterKind> {
    let mut rel = pieces
        .iter()
        .map(|piece| (piece.offset - base_offset, piece.kind))
        .collect::<SmallVec<[_; 4]>>();
    rel.sort_unstable_by_key(|(offset, _)| *offset);
    match rel.as_slice() {
        [(0, ScalarPieceKind::Float32)] => Some(NativeCAbiRegisterKind::Float32),
        [(0, ScalarPieceKind::Float64)] => Some(NativeCAbiRegisterKind::Float64),
        [(0, ScalarPieceKind::Float32), (4, ScalarPieceKind::Float32)] => {
            Some(NativeCAbiRegisterKind::Vector2F32)
        }
        _ => None,
    }
}

fn aggregate_layout<'a, F>(
    ty: &Type,
    base_offset: u64,
    target: Target,
    lookup_fields: F,
    pieces: &mut Vec<ScalarPiece>,
) -> Result<Layout, String>
where
    F: Fn(&AggregateType) -> Option<NativeCAggregateFields<'a>> + Copy,
{
    if let Some((size, kind)) = fixed_scalar(ty) {
        return Ok(scalar_layout(base_offset, size, size, kind, pieces));
    }
    match ty {
        Type::Proc { .. } => Err(rejected_proc_value(ty)),
        Type::Pointer { .. } | Type::UnknownArray { .. } => {
            let size = target.pointer_size().ok_or_else(|| {
                format!(
                    "pointer layout is unavailable for target `{}`",
                    target.name()
                )
            })?;
            Ok(scalar_layout(
                base_offset,
                size,
                size,
                ScalarPieceKind::Integer,
                pieces,
            ))
        }
        Type::FixedArray { element, len } => {
            let mut offset = base_offset;
            let mut align = 1;
            let mut element_size = 0;
            for _ in 0..*len {
                let layout = aggregate_layout(element, offset, target, lookup_fields, pieces)?;
                align = align.max(layout.align);
                element_size = layout.size;
                offset = offset.checked_add(layout.size).ok_or_else(|| {
                    "extern C fixed-array layout offset overflowed u64".to_string()
                })?;
            }
            Ok(Layout {
                size: element_size
                    .checked_mul(*len)
                    .ok_or_else(|| "extern C fixed-array layout size overflowed u64".to_string())?,
                align,
            })
        }
        Type::Aggregate(aggregate) => {
            let fields = lookup_fields(aggregate).ok_or_else(|| {
                format!("for `{}` is missing aggregate field types", aggregate.name)
            })?;
            match fields {
                NativeCAggregateFields::Struct(fields) => {
                    fields_layout(fields, base_offset, target, lookup_fields, pieces)
                }
                NativeCAggregateFields::Tag(discriminant) => {
                    aggregate_layout(discriminant, base_offset, target, lookup_fields, pieces)
                }
                NativeCAggregateFields::Union => Err(format!(
                    "for union `{}` is not supported; pass a pointer explicitly",
                    aggregate.name
                )),
                NativeCAggregateFields::UnrepresentedTag => Err(unrepresented_tag(aggregate)),
            }
        }
        other => Err(format!(
            "for type `{}` is not supported yet",
            other.display()
        )),
    }
}

fn fields_layout<'a, F>(
    field_types: &[Type],
    base_offset: u64,
    target: Target,
    lookup_fields: F,
    pieces: &mut Vec<ScalarPiece>,
) -> Result<Layout, String>
where
    F: Fn(&AggregateType) -> Option<NativeCAggregateFields<'a>> + Copy,
{
    let mut offset = 0u64;
    let mut max_align = 1u64;

    for field_ty in field_types {
        let mut field_pieces = Vec::new();
        let field_layout = aggregate_layout(field_ty, 0, target, lookup_fields, &mut field_pieces)?;
        offset = align_to(offset, field_layout.align);
        for mut piece in field_pieces {
            piece.offset += base_offset + offset;
            pieces.push(piece);
        }
        offset += field_layout.size;
        max_align = max_align.max(field_layout.align);
    }

    Ok(Layout {
        size: align_to(offset, max_align),
        align: max_align,
    })
}

/// Size (equal to alignment) and register class of target-independent scalars.
fn fixed_scalar(ty: &Type) -> Option<(u64, ScalarPieceKind)> {
    Some(match ty {
        Type::Bool | Type::I8 | Type::U8 => (1, ScalarPieceKind::Integer),
        Type::I16 | Type::U16 => (2, ScalarPieceKind::Integer),
        Type::I32 | Type::U32 => (4, ScalarPieceKind::Integer),
        Type::I64 | Type::U64 | Type::USize | Type::ISize => (8, ScalarPieceKind::Integer),
        Type::F32 => (4, ScalarPieceKind::Float32),
        Type::F64 => (8, ScalarPieceKind::Float64),
        _ => return None,
    })
}

fn scalar_layout(
    base_offset: u64,
    size: u64,
    align: u64,
    kind: ScalarPieceKind,
    pieces: &mut Vec<ScalarPiece>,
) -> Layout {
    pieces.push(ScalarPiece {
        offset: base_offset,
        size,
        kind,
    });
    Layout { size, align }
}

fn align_to(offset: u64, align: u64) -> u64 {
    if align <= 1 {
        offset
    } else {
        let rem = offset % align;
        if rem == 0 {
            offset
        } else {
            offset + (align - rem)
        }
    }
}
