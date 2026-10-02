//! Memory, allocation, copy, and address-of validation.

use super::{
    BasicBlockId, MirFunction, MirModule, MirValidationError, Operand, Place, Rvalue, Span, Type,
    block_error, is_integer_type, mir_types_compatible, validate_operand,
    validate_operand_has_type, validate_operands, validate_place,
};
pub(crate) fn validate_memory_rvalue(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    match value {
        Rvalue::SliceIndex {
            element_ty,
            slice,
            index,
            ..
        } => {
            validate_operands(module, function, block, &[slice, index], span)?;
            validate_slice_element(module, function, block, slice, element_ty, span)?;
            validate_integer_operand(module, function, block, index, "slice index", span)
        }
        Rvalue::SliceFromPtr { ty, ptr, len, .. } => {
            validate_slice_from_ptr(module, function, block, ty, ptr, len, span)
        }
        Rvalue::SliceRange {
            ty,
            slice,
            start,
            end,
            ..
        } => {
            validate_operands(module, function, block, &[slice, start], span)?;
            let source_ty = module
                .operand_type(function, slice)
                .map_err(|error| block_error(module, function, block, span, error.message))?;
            if !matches!(source_ty, Type::Slice { .. }) || !mir_types_compatible(ty, &source_ty) {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    format!(
                        "slice range result `{}` is incompatible with source `{}`",
                        ty.display(),
                        source_ty.display()
                    ),
                ));
            }
            validate_integer_operand(module, function, block, start, "slice range start", span)?;
            if let Some(end) = end {
                validate_operand(module, function, block, end, span)?;
                validate_integer_operand(module, function, block, end, "slice range end", span)?;
            }
            Ok(())
        }
        Rvalue::MemCopy {
            dst, src, count, ..
        } => {
            validate_operands(module, function, block, &[dst, src], span)?;
            validate_mem_copy_operands(module, function, block, dst, src, span)?;
            count.as_ref().map_or(Ok(()), |count| {
                validate_integer_operand(module, function, block, count, "memory copy count", span)
            })
        }
        Rvalue::MemSet { dst, value, .. } => {
            validate_operands(module, function, block, &[dst, value], span)?;
            let dst_ty = module
                .operand_type(function, dst)
                .map_err(|error| block_error(module, function, block, span, error.message))?;
            let Type::Slice { element, .. } = dst_ty else {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    "memory set destination must be a slice",
                ));
            };
            validate_operand_has_type(module, function, block, value, &element, span)
        }
        Rvalue::Alloc { .. } | Rvalue::Realloc { .. } | Rvalue::Free { .. } => {
            validate_allocation_rvalue(module, function, block, value, span)
        }
        _ => Err(block_error(
            module,
            function,
            block,
            span,
            "non-memory rvalue reached memory validation",
        )),
    }
}

pub(crate) fn validate_allocation_rvalue(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    match value {
        Rvalue::Alloc {
            allocator_value,
            ty,
            element_ty,
            count,
            ..
        } => {
            validate_operands(module, function, block, &[allocator_value, count], span)?;
            validate_operand_has_type(
                module,
                function,
                block,
                allocator_value,
                &Type::Allocator,
                span,
            )?;
            validate_integer_operand(module, function, block, count, "allocation count", span)?;
            validate_allocation_result_type(module, function, block, ty, element_ty, span)
        }
        Rvalue::Realloc {
            allocator_value,
            ty,
            value,
            count,
            ..
        } => {
            validate_operands(
                module,
                function,
                block,
                &[allocator_value, value, count],
                span,
            )?;
            validate_operand_has_type(
                module,
                function,
                block,
                allocator_value,
                &Type::Allocator,
                span,
            )?;
            validate_operand_has_type(module, function, block, value, ty, span)?;
            validate_integer_operand(module, function, block, count, "reallocation count", span)
        }
        Rvalue::Free {
            allocator_value,
            value,
            ..
        } => {
            validate_operands(module, function, block, &[allocator_value, value], span)?;
            validate_operand_has_type(
                module,
                function,
                block,
                allocator_value,
                &Type::Allocator,
                span,
            )
        }
        _ => Err(block_error(
            module,
            function,
            block,
            span,
            "non-allocation rvalue reached allocation validation",
        )),
    }
}

pub(crate) fn validate_integer_operand(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    operand: &Operand,
    role: &str,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let ty = module
        .operand_type(function, operand)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    if is_integer_type(&ty) {
        return Ok(());
    }
    Err(block_error(
        module,
        function,
        block,
        span,
        format!("{role} must be an integer, found `{}`", ty.display()),
    ))
}

pub(crate) fn validate_mem_copy_operands(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    dst: &Operand,
    src: &Operand,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let dst_ty = module
        .operand_type(function, dst)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    let src_ty = module
        .operand_type(function, src)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    let Type::Slice {
        element: dst_element,
        zero_terminated: dst_zero,
        mutable: true,
        gc_managed: dst_gc,
        allocator: dst_allocator,
    } = &dst_ty
    else {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "memory copy destination must be a mutable slice, found `{}`",
                dst_ty.display()
            ),
        ));
    };
    let Type::Slice {
        element: src_element,
        zero_terminated: src_zero,
        gc_managed: src_gc,
        allocator: src_allocator,
        ..
    } = &src_ty
    else {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "memory copy source must be a slice, found `{}`",
                src_ty.display()
            ),
        ));
    };
    if dst_element != src_element
        || dst_zero != src_zero
        || dst_gc != src_gc
        || dst_allocator != src_allocator
    {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "memory copy slice storage mismatch: destination `{}`, source `{}`",
                dst_ty.display(),
                src_ty.display()
            ),
        ));
    }
    Ok(())
}

pub(crate) fn validate_slice_element(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    operand: &Operand,
    expected_element: &Type,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let sequence_ty = module
        .operand_type(function, operand)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    let actual_element = match &sequence_ty {
        Type::Slice { element, .. }
        | Type::UnknownArray { element, .. }
        | Type::FixedArray { element, .. } => element.as_ref().clone(),
        Type::String => Type::U8,
        _ => {
            return Err(block_error(
                module,
                function,
                block,
                span,
                format!(
                    "sequence index requires a slice, array, or string, found `{}`",
                    sequence_ty.display()
                ),
            ));
        }
    };
    if mir_types_compatible(expected_element, &actual_element)
        && mir_types_compatible(&actual_element, expected_element)
    {
        return Ok(());
    }
    Err(block_error(
        module,
        function,
        block,
        span,
        format!(
            "sequence index element type `{}` disagrees with source element `{}`",
            expected_element.display(),
            actual_element.display()
        ),
    ))
}

pub(crate) fn validate_allocation_result_type(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    result_ty: &Type,
    element_ty: &Type,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let actual_element = match result_ty {
        Type::Pointer { pointee, .. } => pointee.as_ref(),
        Type::Slice { element, .. } => element.as_ref(),
        _ => {
            return Err(block_error(
                module,
                function,
                block,
                span,
                format!(
                    "allocation result must be a pointer or slice, found `{}`",
                    result_ty.display()
                ),
            ));
        }
    };
    if mir_types_compatible(element_ty, actual_element)
        && mir_types_compatible(actual_element, element_ty)
    {
        return Ok(());
    }
    Err(block_error(
        module,
        function,
        block,
        span,
        format!(
            "allocation element type `{}` disagrees with result element `{}`",
            element_ty.display(),
            actual_element.display()
        ),
    ))
}

pub(crate) fn validate_address_of(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    place: &Place,
    result_ty: &Type,
    span: Span,
) -> Result<(), MirValidationError> {
    validate_place(module, function, block, place, Some(span))?;
    let pointee = module
        .place_type(function, place)
        .map_err(|error| block_error(module, function, block, Some(span), error.message))?;
    let Type::Pointer {
        pointee: result_pointee,
        ..
    } = result_ty
    else {
        return Err(block_error(
            module,
            function,
            block,
            Some(span),
            format!(
                "address-of rvalue must produce a pointer, found `{}`",
                result_ty.display()
            ),
        ));
    };
    if mir_types_compatible(result_pointee, &pointee) {
        return Ok(());
    }
    Err(block_error(
        module,
        function,
        block,
        Some(span),
        format!(
            "address-of pointer targets `{}`, but the place has type `{}`",
            result_pointee.display(),
            pointee.display()
        ),
    ))
}

fn validate_slice_from_ptr(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    ty: &Type,
    ptr: &Operand,
    len: &Operand,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    validate_operands(module, function, block, &[ptr, len], span)?;
    let pointer_ty = module
        .operand_type(function, ptr)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    let valid = match (&pointer_ty, ty) {
        (
            Type::UnknownArray {
                element: pointer_element,
                zero_terminated: false,
                mutable: pointer_mutable,
                gc_managed: pointer_gc,
                allocator: pointer_allocator,
            },
            Type::Slice {
                element: slice_element,
                zero_terminated: false,
                mutable: slice_mutable,
                gc_managed: slice_gc,
                allocator: slice_allocator,
            },
        ) => {
            pointer_element == slice_element
                && pointer_mutable == slice_mutable
                && pointer_gc == slice_gc
                && pointer_allocator == slice_allocator
        }
        _ => false,
    };
    if !valid {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "pointer-to-slice result does not match its pointer type",
        ));
    }
    validate_integer_operand(module, function, block, len, "slice length", span)
}
