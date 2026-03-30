use std::collections::HashMap;

use ysa_diagnostics::Span;
use ysa_mir::{
    BasicBlockId, CompareOp, Constant, LocalId, MirFunction, MirModule, Operand, Rvalue, Statement,
    Terminator,
};
use ysa_sema::Type;

use crate::{
    arithmetic::eval_binary,
    place::{assign_place, coerce_runtime_value, eval_place, statement_span},
    types::{RuntimeError, RuntimePointer, RuntimeValue},
};

fn aggregate_key(aggregate: &ysa_sema::AggregateType) -> (ysa_sema::ModuleKey, ysa_sema::DeclId) {
    (
        aggregate.module_key.clone().unwrap_or_else(|| {
            panic!(
                "TODO: runtime aggregate `{}` missing module identity",
                aggregate.name
            )
        }),
        aggregate.decl_id,
    )
}

fn aggregate_shape<'a>(
    module: &'a MirModule,
    aggregate: &ysa_sema::AggregateType,
) -> Option<&'a ysa_mir::MirStruct> {
    module.structs.get(&aggregate_key(aggregate))
}

pub fn run_main(module: &MirModule) -> Result<RuntimeValue, RuntimeError> {
    let function = module
        .functions
        .iter()
        .find(|function| function.name == "main")
        .ok_or_else(|| {
            RuntimeError::message(
                "no `main` procedure found",
                module.source_path.clone(),
                None,
            )
        })?;

    execute_function(module, function, Vec::new())
}

fn execute_function(
    module: &MirModule,
    function: &MirFunction,
    args: Vec<RuntimeValue>,
) -> Result<RuntimeValue, RuntimeError> {
    if function.locals.len() < args.len() {
        return Err(RuntimeError::message(
            format!(
                "runtime call passed {} args to function with {} locals",
                args.len(),
                function.locals.len()
            ),
            module.source_path.clone(),
            None,
        ));
    }
    let mut locals: HashMap<LocalId, RuntimeValue> = HashMap::new();
    for (index, value) in args.into_iter().enumerate() {
        let local = &function.locals[index];
        let value = coerce_runtime_value(value, &local.ty, module.source_path.clone(), None)?;
        locals.insert(LocalId(index as u32), value);
    }
    let mut current = BasicBlockId(0);

    loop {
        let block = function.blocks.get(current.0 as usize).ok_or_else(|| {
            RuntimeError::message(
                format!("runtime basic block `{}` not found", current.0),
                module.source_path.clone(),
                None,
            )
        })?;
        for statement in &block.statements {
            match statement {
                Statement::Assign { target, value, .. } => {
                    let local = &function.locals[target.local.0 as usize];

                    let value = eval_rvalue(module, value, &locals, Some(&local.ty))?;
                    assign_place(
                        module,
                        target,
                        value,
                        &mut locals,
                        &local.ty,
                        module.source_path.clone(),
                        Some(statement_span(statement)),
                    )?;
                }
                Statement::Eval { value, .. } => {
                    let _ = eval_rvalue(module, value, &locals, None)?;
                }
            }
        }

        match &block.terminator {
            Terminator::Return {
                value: Some(value),
                source,
            } => {
                let value = eval_operand(value, &locals)?;
                let value = coerce_runtime_value(
                    value,
                    &function.return_type,
                    module.source_path.clone(),
                    source.map(|source| source.span),
                )?;
                return Ok(value);
            }
            Terminator::Return { value: None, .. } => return Ok(RuntimeValue::Unit),
            Terminator::Goto { target } => current = *target,
            Terminator::Switch {
                source,
                discr,
                arms,
                otherwise,
            } => {
                let discr = eval_operand(discr, &locals)?;
                if let Some((_, target)) = arms
                    .iter()
                    .find(|(pattern, _)| runtime_value_matches_constant(&discr, pattern))
                {
                    current = *target;
                } else if let Some(target) = otherwise {
                    current = *target;
                } else {
                    return Err(RuntimeError::message(
                        "non-exhaustive match reached at runtime",
                        module.source_path.clone(),
                        Some(source.span),
                    ));
                }
            }
        }
    }
}

fn eval_rvalue(
    module: &MirModule,
    value: &Rvalue,
    locals: &HashMap<LocalId, RuntimeValue>,
    expected_ty: Option<&Type>,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::Use {
            operand,
            ty,
            source,
        } => {
            let value = eval_operand(operand, locals)?;
            let effective_ty = runtime_effective_type(ty, expected_ty);
            coerce_runtime_value(
                value,
                effective_ty,
                module.source_path.clone(),
                Some(source.span),
            )
        }
        Rvalue::Binary {
            source,
            ty,
            lhs,
            op,
            rhs,
        } => {
            let lhs = eval_operand(lhs, locals)?;
            let rhs = eval_operand(rhs, locals)?;
            let effective_ty = runtime_effective_type(ty, expected_ty);
            eval_binary(module, source.span, effective_ty, *op, lhs, rhs)
        }
        Rvalue::Compare {
            source,
            ty,
            lhs,
            op,
            rhs,
        } => {
            let lhs = eval_operand(lhs, locals)?;
            let rhs = eval_operand(rhs, locals)?;
            eval_compare(module, source.span, ty, *op, lhs, rhs)
        }
        Rvalue::AggregateStruct { source, ty, fields } => {
            let Type::Aggregate(aggregate) = runtime_effective_type(ty, expected_ty) else {
                return Err(RuntimeError::message(
                    "runtime aggregate rvalue requires a struct type",
                    module.source_path.clone(),
                    Some(source.span),
                ));
            };
            let shape = aggregate_shape(module, &aggregate).ok_or_else(|| {
                RuntimeError::message(
                    format!("runtime struct shape missing for `{}`", aggregate.name),
                    module.source_path.clone(),
                    Some(source.span),
                )
            })?;
            if shape.field_types.len() != fields.len() {
                return Err(RuntimeError::message(
                    format!(
                        "runtime aggregate field count mismatch for `{}`: expected {}, got {}",
                        aggregate.name,
                        shape.field_types.len(),
                        fields.len()
                    ),
                    module.source_path.clone(),
                    Some(source.span),
                ));
            }
            let mut values = Vec::with_capacity(fields.len());
            for (operand, field_ty) in fields.iter().zip(&shape.field_types) {
                let value = eval_operand(operand, locals)?;
                values.push(coerce_runtime_value(
                    value,
                    field_ty,
                    module.source_path.clone(),
                    Some(source.span),
                )?);
            }
            Ok(RuntimeValue::Struct(values))
        }
        Rvalue::Variant {
            source,
            ty,
            variant_index,
            payload,
        } => eval_variant_rvalue(
            module,
            source.span,
            runtime_effective_type(ty, expected_ty),
            *variant_index,
            payload.as_ref(),
            locals,
        ),
        Rvalue::AddressOf { place, .. } => Ok(RuntimeValue::Pointer(RuntimePointer {
            local: place.local,
            projections: place.projections.clone(),
        })),
        Rvalue::Call {
            source,
            ty,
            callee,
            args,
        } => {
            let function = module
                .functions
                .iter()
                .find(|function| function.canonical_name == *callee)
                .ok_or_else(|| {
                    RuntimeError::message(
                        format!("runtime function `{callee}` not found"),
                        module.source_path.clone(),
                        Some(source.span),
                    )
                })?;
            let mut values = Vec::with_capacity(args.len());
            for (index, operand) in args.iter().enumerate() {
                let value = eval_operand(operand, locals)?;
                let param_ty = function
                    .locals
                    .get(index)
                    .map(|local| &local.ty)
                    .ok_or_else(|| {
                        RuntimeError::message(
                            format!(
                                "runtime parameter {} missing for `{}`",
                                index, function.name
                            ),
                            module.source_path.clone(),
                            Some(source.span),
                        )
                    })?;
                values.push(coerce_runtime_value(
                    value,
                    param_ty,
                    module.source_path.clone(),
                    Some(source.span),
                )?);
            }
            let value = execute_function(module, function, values)?;
            let effective_ty = runtime_effective_type(ty, expected_ty);
            coerce_runtime_value(
                value,
                effective_ty,
                module.source_path.clone(),
                Some(source.span),
            )
        }
        Rvalue::SliceIndex {
            source,
            element_ty,
            slice,
            index,
        } => {
            let slice = eval_operand(slice, locals)?;
            let index = eval_operand(index, locals)?;
            eval_slice_index(module, source.span, element_ty, slice, index, expected_ty)
        }
    }
}

fn runtime_effective_type<'a>(ty: &'a Type, expected_ty: Option<&'a Type>) -> &'a Type {
    if matches!(ty, Type::ConstInt)
        && let Some(expected_ty) = expected_ty
        && is_runtime_integer_type(expected_ty)
    {
        expected_ty
    } else {
        ty
    }
}

fn is_runtime_integer_type(ty: &Type) -> bool {
    matches!(
        ty,
        Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::Isize
            | Type::Usize
            | Type::ConstInt
    )
}

fn eval_operand(
    operand: &Operand,
    locals: &HashMap<LocalId, RuntimeValue>,
) -> Result<RuntimeValue, RuntimeError> {
    match operand {
        Operand::Const(Constant::Int(value)) => Ok(RuntimeValue::Int(*value)),
        Operand::Const(Constant::Bool(value)) => Ok(RuntimeValue::Bool(*value)),
        Operand::Const(Constant::String(value)) => Ok(RuntimeValue::String(value.clone())),
        Operand::Copy(place) => eval_place(place, locals),
    }
}

fn runtime_value_matches_constant(value: &RuntimeValue, constant: &Constant) -> bool {
    match (value, constant) {
        (RuntimeValue::Int(lhs), Constant::Int(rhs)) => *lhs == *rhs,
        (RuntimeValue::Bool(lhs), Constant::Bool(rhs)) => *lhs == *rhs,
        (RuntimeValue::String(lhs), Constant::String(rhs)) => lhs == rhs,
        _ => false,
    }
}

fn eval_compare(
    module: &MirModule,
    span: Span,
    ty: &Type,
    op: CompareOp,
    lhs: RuntimeValue,
    rhs: RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    let (lhs, rhs) = match (lhs, rhs) {
        (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => (lhs, rhs),
        _ => {
            return Err(RuntimeError::message(
                "runtime comparisons currently require integer operands",
                module.source_path.clone(),
                Some(span),
            ));
        }
    };

    let result = match ty {
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::Isize | Type::ConstInt => match op {
            CompareOp::Lt => lhs < rhs,
            CompareOp::Le => lhs <= rhs,
        },
        Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::Usize => {
            let lhs = u64::try_from(lhs).map_err(|_| {
                RuntimeError::message(
                    "runtime unsigned comparison received a negative value",
                    module.source_path.clone(),
                    Some(span),
                )
            })?;
            let rhs = u64::try_from(rhs).map_err(|_| {
                RuntimeError::message(
                    "runtime unsigned comparison received a negative value",
                    module.source_path.clone(),
                    Some(span),
                )
            })?;
            match op {
                CompareOp::Lt => lhs < rhs,
                CompareOp::Le => lhs <= rhs,
            }
        }
        _ => {
            return Err(RuntimeError::message(
                format!(
                    "runtime comparison for `{}` is not implemented yet",
                    display_type(ty)
                ),
                module.source_path.clone(),
                Some(span),
            ));
        }
    };

    Ok(RuntimeValue::Bool(result))
}

fn eval_slice_index(
    module: &MirModule,
    span: Span,
    element_ty: &Type,
    slice: RuntimeValue,
    index: RuntimeValue,
    expected_ty: Option<&Type>,
) -> Result<RuntimeValue, RuntimeError> {
    let RuntimeValue::Slice(items) = slice else {
        return Err(RuntimeError::message(
            "runtime slice indexing requires a slice value",
            module.source_path.clone(),
            Some(span),
        ));
    };
    let RuntimeValue::Int(index) = index else {
        return Err(RuntimeError::message(
            "runtime slice indexing requires an integer index",
            module.source_path.clone(),
            Some(span),
        ));
    };
    let index = usize::try_from(index).map_err(|_| {
        RuntimeError::message(
            "runtime slice index must be non-negative",
            module.source_path.clone(),
            Some(span),
        )
    })?;
    let value = items.get(index).cloned().ok_or_else(|| {
        RuntimeError::message(
            "runtime slice index out of bounds",
            module.source_path.clone(),
            Some(span),
        )
    })?;
    coerce_runtime_value(
        value,
        runtime_effective_type(element_ty, expected_ty),
        module.source_path.clone(),
        Some(span),
    )
}

pub(crate) fn display_type(ty: &Type) -> &'static str {
    match ty {
        Type::Type => "type",
        Type::Bool => "bool",
        Type::I8 => "i8",
        Type::I16 => "i16",
        Type::I32 => "i32",
        Type::I64 => "i64",
        Type::U8 => "u8",
        Type::U16 => "u16",
        Type::U32 => "u32",
        Type::U64 => "u64",
        Type::Isize => "isize",
        Type::Usize => "usize",
        Type::F32 => "f32",
        Type::F64 => "f64",
        Type::String => "string",
        Type::Slice(_) => "slice",
        Type::Option(_) => "option",
        Type::ErrorUnion { .. } => "error union",
        Type::Pointer { .. } => "pointer",
        Type::Aggregate(_) => "struct",
        Type::Module(_) => "module",
        Type::ConstInt => "untyped int",
        Type::Unit => "unit",
        Type::Unknown => "_",
    }
}

fn eval_variant_rvalue(
    module: &MirModule,
    span: Span,
    ty: &Type,
    variant_index: u32,
    payload: Option<&Operand>,
    locals: &HashMap<LocalId, RuntimeValue>,
) -> Result<RuntimeValue, RuntimeError> {
    match ty {
        Type::Aggregate(aggregate) => {
            let shape = aggregate_shape(module, aggregate).ok_or_else(|| {
                RuntimeError::message(
                    format!("runtime aggregate shape missing for `{}`", aggregate.name),
                    module.source_path.clone(),
                    Some(span),
                )
            })?;
            let payload_slot = 1 + (variant_index as usize);
            let payload_ty = shape.field_types.get(payload_slot).ok_or_else(|| {
                RuntimeError::message(
                    format!(
                        "runtime tag payload slot out of bounds for `{}`",
                        aggregate.name
                    ),
                    module.source_path.clone(),
                    Some(span),
                )
            })?;
            let mut values = Vec::with_capacity(shape.field_types.len());
            values.push(RuntimeValue::Int(i64::from(variant_index)));
            for field_ty in shape.field_types.iter().skip(1) {
                values.push(default_runtime_value_for_type(module, field_ty)?);
            }
            if let Some(payload) = payload {
                values[payload_slot] = coerce_runtime_value(
                    eval_operand(payload, locals)?,
                    payload_ty,
                    module.source_path.clone(),
                    Some(span),
                )?;
            }
            Ok(RuntimeValue::Struct(values))
        }
        Type::Option(inner) => match (variant_index, payload) {
            (0, None) => Ok(RuntimeValue::Option(None)),
            (1, Some(payload)) => Ok(RuntimeValue::Option(Some(Box::new(coerce_runtime_value(
                eval_operand(payload, locals)?,
                inner,
                module.source_path.clone(),
                Some(span),
            )?)))),
            (0, Some(_)) => Err(RuntimeError::message(
                "runtime none variant cannot carry a payload",
                module.source_path.clone(),
                Some(span),
            )),
            (1, None) => Err(RuntimeError::message(
                "runtime some variant requires a payload",
                module.source_path.clone(),
                Some(span),
            )),
            _ => Err(RuntimeError::message(
                "runtime option variant index out of bounds",
                module.source_path.clone(),
                Some(span),
            )),
        },
        Type::ErrorUnion { error, payload: ok } => {
            let mut values = Vec::with_capacity(3);
            values.push(RuntimeValue::Bool(variant_index != 0));
            values.push(default_runtime_value_for_type(module, error)?);
            values.push(default_runtime_value_for_type(module, ok)?);
            match (variant_index, payload) {
                (0, Some(payload)) => {
                    values[1] = coerce_runtime_value(
                        eval_operand(payload, locals)?,
                        error,
                        module.source_path.clone(),
                        Some(span),
                    )?;
                    Ok(RuntimeValue::Struct(values))
                }
                (1, Some(payload)) => {
                    values[2] = coerce_runtime_value(
                        eval_operand(payload, locals)?,
                        ok,
                        module.source_path.clone(),
                        Some(span),
                    )?;
                    Ok(RuntimeValue::Struct(values))
                }
                (0 | 1, None) => Err(RuntimeError::message(
                    "runtime error union variant requires a payload",
                    module.source_path.clone(),
                    Some(span),
                )),
                _ => Err(RuntimeError::message(
                    "runtime error union variant index out of bounds",
                    module.source_path.clone(),
                    Some(span),
                )),
            }
        }
        _ => Err(RuntimeError::message(
            format!(
                "runtime variant rvalue requires a variant type, got `{}`",
                display_type(ty)
            ),
            module.source_path.clone(),
            Some(span),
        )),
    }
}

fn default_runtime_value_for_type(
    module: &MirModule,
    ty: &Type,
) -> Result<RuntimeValue, RuntimeError> {
    match ty {
        Type::Bool => Ok(RuntimeValue::Bool(false)),
        Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::Isize
        | Type::Usize
        | Type::ConstInt => Ok(RuntimeValue::Int(0)),
        Type::String => Ok(RuntimeValue::String(String::new())),
        Type::Slice(_) => Ok(RuntimeValue::Slice(Vec::new())),
        Type::Pointer { .. } => Ok(RuntimeValue::Pointer(RuntimePointer {
            local: LocalId(u32::MAX),
            projections: Vec::new(),
        })),
        Type::Aggregate(aggregate) => {
            let shape = aggregate_shape(module, &aggregate).ok_or_else(|| {
                RuntimeError::message(
                    format!("runtime aggregate shape missing for `{}`", aggregate.name),
                    module.source_path.clone(),
                    None,
                )
            })?;
            let mut fields = Vec::with_capacity(shape.field_types.len());
            for field_ty in &shape.field_types {
                fields.push(default_runtime_value_for_type(module, field_ty)?);
            }
            Ok(RuntimeValue::Struct(fields))
        }
        Type::Option(_) => Ok(RuntimeValue::Option(None)),
        Type::ErrorUnion { error, payload } => Ok(RuntimeValue::Struct(vec![
            RuntimeValue::Bool(false),
            default_runtime_value_for_type(module, error)?,
            default_runtime_value_for_type(module, payload)?,
        ])),
        Type::Unit => Ok(RuntimeValue::Unit),
        Type::Type | Type::Module(_) | Type::Unknown | Type::F32 | Type::F64 => {
            Err(RuntimeError::message(
                format!(
                    "runtime default value for `{}` is not implemented",
                    display_type(ty)
                ),
                module.source_path.clone(),
                None,
            ))
        }
    }
}
