use std::collections::HashMap;

use ysa_diagnostics::{SourceFile, Span};
use ysa_mir::{
    BasicBlockId, Constant, LocalId, MirFunction, MirModule, Operand, Place, Projection, Rvalue,
    Statement, Terminator,
};
use ysa_sema::{BinaryOp, Type};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeConfig {
    pub target: String,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            target: "x86_64".to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeErrorKind {
    Overflow { op: &'static str },
    DivideByZero { op: &'static str },
    Message(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeError {
    pub kind: RuntimeErrorKind,
    pub source_path: Option<String>,
    pub span: Option<Span>,
}

impl RuntimeError {
    pub fn overflow(op: &'static str, source_path: Option<String>, span: Option<Span>) -> Self {
        Self {
            kind: RuntimeErrorKind::Overflow { op },
            source_path,
            span,
        }
    }

    pub fn divide_by_zero(
        op: &'static str,
        source_path: Option<String>,
        span: Option<Span>,
    ) -> Self {
        Self {
            kind: RuntimeErrorKind::DivideByZero { op },
            source_path,
            span,
        }
    }

    pub fn message(
        message: impl Into<String>,
        source_path: Option<String>,
        span: Option<Span>,
    ) -> Self {
        Self {
            kind: RuntimeErrorKind::Message(message.into()),
            source_path,
            span,
        }
    }

    pub fn render(&self, source: Option<&SourceFile>) -> String {
        let message = match &self.kind {
            RuntimeErrorKind::Overflow { op } => {
                format!("panic: checked arithmetic overflow in `{}`", op)
            }
            RuntimeErrorKind::DivideByZero { op } => {
                format!("panic: divide by zero in `{}`", op)
            }
            RuntimeErrorKind::Message(message) => format!("panic: {}", message),
        };

        match (source, self.span) {
            (Some(source), Some(span)) => format!("{}: {}", source.display_span(span), message),
            _ => message,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeValue {
    Int(i64),
    Bool(bool),
    String(String),
    Struct(Vec<RuntimeValue>),
    Unit,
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
        Rvalue::AggregateStruct { source, ty, fields } => {
            let Type::Struct(name) = runtime_effective_type(ty, expected_ty) else {
                return Err(RuntimeError::message(
                    "runtime aggregate rvalue requires a struct type",
                    module.source_path.clone(),
                    Some(source.span),
                ));
            };
            let shape = module.structs.get(name).ok_or_else(|| {
                RuntimeError::message(
                    format!("runtime struct shape missing for `{name}`"),
                    module.source_path.clone(),
                    Some(source.span),
                )
            })?;
            if shape.field_types.len() != fields.len() {
                return Err(RuntimeError::message(
                    format!(
                        "runtime aggregate field count mismatch for `{name}`: expected {}, got {}",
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

fn eval_place(
    place: &Place,
    locals: &HashMap<LocalId, RuntimeValue>,
) -> Result<RuntimeValue, RuntimeError> {
    let mut value = locals
        .get(&place.local)
        .cloned()
        .ok_or_else(|| RuntimeError::message("uninitialized local", None, None))?;

    for projection in &place.projections {
        match projection {
            Projection::Field(index) => match value {
                RuntimeValue::Struct(fields) => {
                    value = fields.get(*index as usize).cloned().ok_or_else(|| {
                        RuntimeError::message("runtime field index out of bounds", None, None)
                    })?;
                }
                _ => {
                    return Err(RuntimeError::message(
                        "runtime field projection on non-struct value",
                        None,
                        None,
                    ));
                }
            },
        }
    }

    Ok(value)
}

fn assign_place(
    module: &MirModule,
    place: &Place,
    value: RuntimeValue,
    locals: &mut HashMap<LocalId, RuntimeValue>,
    root_ty: &Type,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<(), RuntimeError> {
    let target_ty = place_target_type(module, place, root_ty, source_path.clone(), span)?;
    let value = coerce_runtime_value(value, &target_ty, source_path.clone(), span)?;
    if place.projections.is_empty() {
        locals.insert(place.local, value);
        return Ok(());
    }

    let root = locals
        .get_mut(&place.local)
        .ok_or_else(|| RuntimeError::message("uninitialized local", source_path.clone(), span))?;
    assign_projected_value(root, &place.projections, value, source_path, span)
}

fn assign_projected_value(
    current: &mut RuntimeValue,
    projections: &[Projection],
    value: RuntimeValue,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<(), RuntimeError> {
    let Some((first, rest)) = projections.split_first() else {
        *current = value;
        return Ok(());
    };

    match first {
        Projection::Field(index) => match current {
            RuntimeValue::Struct(fields) => {
                let field = fields.get_mut(*index as usize).ok_or_else(|| {
                    RuntimeError::message(
                        "runtime field index out of bounds",
                        source_path.clone(),
                        span,
                    )
                })?;
                assign_projected_value(field, rest, value, source_path, span)
            }
            _ => Err(RuntimeError::message(
                "runtime field assignment on non-struct value",
                source_path,
                span,
            )),
        },
    }
}

fn place_target_type(
    module: &MirModule,
    place: &Place,
    root_ty: &Type,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<Type, RuntimeError> {
    let mut current_ty = root_ty.clone();
    for projection in &place.projections {
        match projection {
            Projection::Field(index) => {
                let Type::Struct(name) = &current_ty else {
                    return Err(RuntimeError::message(
                        "runtime field projection requires a struct-typed place",
                        source_path.clone(),
                        span,
                    ));
                };
                let shape = module.structs.get(name).ok_or_else(|| {
                    RuntimeError::message(
                        format!("runtime struct shape missing for `{name}`"),
                        source_path.clone(),
                        span,
                    )
                })?;
                current_ty = shape
                    .field_types
                    .get(*index as usize)
                    .cloned()
                    .ok_or_else(|| {
                        RuntimeError::message(
                            format!("runtime field index out of bounds for `{name}`"),
                            source_path.clone(),
                            span,
                        )
                    })?;
            }
        }
    }
    Ok(current_ty)
}

fn eval_binary(
    module: &MirModule,
    span: Span,
    ty: &Type,
    op: BinaryOp,
    lhs: RuntimeValue,
    rhs: RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    let (lhs, rhs) = match (lhs, rhs) {
        (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => (lhs, rhs),
        _ => {
            return Err(RuntimeError::message(
                "runtime binary operands must be integers for now",
                module.source_path.clone(),
                Some(span),
            ));
        }
    };

    match ty {
        Type::I8 => eval_int_bin_i8(module, span, op, lhs, rhs)
            .map(|value| RuntimeValue::Int(i64::from(value))),
        Type::I16 => eval_int_bin_i16(module, span, op, lhs, rhs)
            .map(|value| RuntimeValue::Int(i64::from(value))),
        Type::I32 => eval_int_bin_i32(module, span, op, lhs, rhs)
            .map(|value| RuntimeValue::Int(i64::from(value))),
        Type::I64 | Type::ConstInt | Type::Isize => {
            eval_int_bin_i64(module, span, op, lhs, rhs).map(RuntimeValue::Int)
        }
        Type::U8 => eval_int_bin_u8(module, span, op, lhs, rhs)
            .map(|value| RuntimeValue::Int(i64::from(value))),
        Type::U16 => eval_int_bin_u16(module, span, op, lhs, rhs)
            .map(|value| RuntimeValue::Int(i64::from(value))),
        Type::U32 => eval_int_bin_u32(module, span, op, lhs, rhs)
            .map(|value| RuntimeValue::Int(i64::from(value))),
        Type::U64 | Type::Usize => eval_int_bin_u64(module, span, op, lhs, rhs)
            .and_then(|value| i64::try_from(value).map_err(|_| overflow_error(module, span, op)))
            .map(RuntimeValue::Int),
        _ => Err(RuntimeError::message(
            format!(
                "runtime execution for `{}` is not implemented yet",
                display_type(ty)
            ),
            module.source_path.clone(),
            Some(span),
        )),
    }
}

fn coerce_runtime_value(
    value: RuntimeValue,
    ty: &Type,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<RuntimeValue, RuntimeError> {
    match (value, ty) {
        (RuntimeValue::Int(value), Type::I8) => i8::try_from(value)
            .map(|value| RuntimeValue::Int(i64::from(value)))
            .map_err(|_| {
                RuntimeError::message("integer value does not fit in `i8`", source_path, span)
            }),
        (RuntimeValue::Int(value), Type::I16) => i16::try_from(value)
            .map(|value| RuntimeValue::Int(i64::from(value)))
            .map_err(|_| {
                RuntimeError::message("integer value does not fit in `i16`", source_path, span)
            }),
        (RuntimeValue::Int(value), Type::I32) => i32::try_from(value)
            .map(|value| RuntimeValue::Int(i64::from(value)))
            .map_err(|_| {
                RuntimeError::message("integer value does not fit in `i32`", source_path, span)
            }),
        (RuntimeValue::Int(value), Type::I64 | Type::ConstInt | Type::Isize) => {
            Ok(RuntimeValue::Int(value))
        }
        (RuntimeValue::Int(value), Type::U8) => u8::try_from(value)
            .map(|value| RuntimeValue::Int(i64::from(value)))
            .map_err(|_| {
                RuntimeError::message("integer value does not fit in `u8`", source_path, span)
            }),
        (RuntimeValue::Int(value), Type::U16) => u16::try_from(value)
            .map(|value| RuntimeValue::Int(i64::from(value)))
            .map_err(|_| {
                RuntimeError::message("integer value does not fit in `u16`", source_path, span)
            }),
        (RuntimeValue::Int(value), Type::U32) => u32::try_from(value)
            .map(|value| RuntimeValue::Int(i64::from(value)))
            .map_err(|_| {
                RuntimeError::message("integer value does not fit in `u32`", source_path, span)
            }),
        (RuntimeValue::Int(value), Type::U64 | Type::Usize) => u64::try_from(value)
            .map_err(|_| {
                RuntimeError::message(
                    "integer value does not fit in unsigned type",
                    source_path.clone(),
                    span,
                )
            })
            .and_then(|value| {
                i64::try_from(value).map(RuntimeValue::Int).map_err(|_| {
                    RuntimeError::message(
                        "runtime unsigned values above i64 are not implemented yet",
                        source_path,
                        span,
                    )
                })
            }),
        (value @ RuntimeValue::Bool(_), Type::Bool)
        | (value @ RuntimeValue::String(_), Type::String)
        | (value @ RuntimeValue::Struct(_), Type::Struct(_))
        | (value @ RuntimeValue::Unit, Type::Unit) => Ok(value),
        (_, Type::Unknown) => Ok(RuntimeValue::Unit),
        (_, other) => Err(RuntimeError::message(
            format!("cannot coerce runtime value into `{}`", display_type(other)),
            source_path,
            span,
        )),
    }
}

fn statement_span(statement: &Statement) -> Span {
    match statement {
        Statement::Assign { source, .. } | Statement::Eval { source, .. } => source.span,
    }
}

fn overflow_error(module: &MirModule, span: Span, op: BinaryOp) -> RuntimeError {
    RuntimeError::overflow(op_name(op), module.source_path.clone(), Some(span))
}

fn divide_by_zero_error(module: &MirModule, span: Span, op: BinaryOp) -> RuntimeError {
    RuntimeError::divide_by_zero(op_name(op), module.source_path.clone(), Some(span))
}

fn op_name(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Rem => "%",
        BinaryOp::AddWrap => "+%",
        BinaryOp::SubWrap => "-%",
        BinaryOp::MulWrap => "*%",
        BinaryOp::BitAnd => "bAnd",
        BinaryOp::BitOr => "bOr",
        BinaryOp::BitXor => "bXor",
        BinaryOp::BitShl => "bShl",
        BinaryOp::BitShr => "bShr",
    }
}

fn display_type(ty: &Type) -> &'static str {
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
        Type::Pointer(_) => "pointer",
        Type::Struct(_) => "struct",
        Type::Module(_) => "module",
        Type::ConstInt => "untyped int",
        Type::Unit => "unit",
        Type::Unknown => "_",
    }
}

macro_rules! impl_int_bin {
    ($name:ident, $ty:ty) => {
        fn $name(
            module: &MirModule,
            span: Span,
            op: BinaryOp,
            lhs: i64,
            rhs: i64,
        ) -> Result<$ty, RuntimeError> {
            let lhs = <$ty>::try_from(lhs).map_err(|_| overflow_error(module, span, op))?;
            let rhs = <$ty>::try_from(rhs).map_err(|_| overflow_error(module, span, op))?;
            match op {
                BinaryOp::Add => lhs
                    .checked_add(rhs)
                    .ok_or_else(|| overflow_error(module, span, op)),
                BinaryOp::Sub => lhs
                    .checked_sub(rhs)
                    .ok_or_else(|| overflow_error(module, span, op)),
                BinaryOp::Mul => lhs
                    .checked_mul(rhs)
                    .ok_or_else(|| overflow_error(module, span, op)),
                BinaryOp::Div => {
                    if rhs == 0 {
                        Err(divide_by_zero_error(module, span, op))
                    } else {
                        lhs.checked_div(rhs)
                            .ok_or_else(|| overflow_error(module, span, op))
                    }
                }
                BinaryOp::Rem => {
                    if rhs == 0 {
                        Err(divide_by_zero_error(module, span, op))
                    } else {
                        lhs.checked_rem(rhs)
                            .ok_or_else(|| overflow_error(module, span, op))
                    }
                }
                BinaryOp::AddWrap => Ok(lhs.wrapping_add(rhs)),
                BinaryOp::SubWrap => Ok(lhs.wrapping_sub(rhs)),
                BinaryOp::MulWrap => Ok(lhs.wrapping_mul(rhs)),
                BinaryOp::BitAnd => Ok(lhs & rhs),
                BinaryOp::BitOr => Ok(lhs | rhs),
                BinaryOp::BitXor => Ok(lhs ^ rhs),
                BinaryOp::BitShl => {
                    let shift = u32::try_from(rhs).map_err(|_| overflow_error(module, span, op))?;
                    Ok(lhs.wrapping_shl(shift))
                }
                BinaryOp::BitShr => {
                    let shift = u32::try_from(rhs).map_err(|_| overflow_error(module, span, op))?;
                    Ok(lhs.wrapping_shr(shift))
                }
            }
        }
    };
}

impl_int_bin!(eval_int_bin_i8, i8);
impl_int_bin!(eval_int_bin_i16, i16);
impl_int_bin!(eval_int_bin_i32, i32);
impl_int_bin!(eval_int_bin_i64, i64);
impl_int_bin!(eval_int_bin_u8, u8);
impl_int_bin!(eval_int_bin_u16, u16);
impl_int_bin!(eval_int_bin_u32, u32);
impl_int_bin!(eval_int_bin_u64, u64);

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use ysa_diagnostics::{SourceFile, Span};
    use ysa_mir::{
        BasicBlock, BasicBlockId, Constant, Local, LocalId, MirFunction, MirModule, MirStruct,
        Operand, Place, Projection, Rvalue, SourceInfo, Statement, Terminator, lower_to_mir,
    };
    use ysa_sema::{Type, analyze};
    use ysa_syntax::parse;

    use super::{RuntimeError, RuntimeValue, run_main};

    #[test]
    fn runtime_error_renders_path_line_and_column() {
        let source = SourceFile::new("demo.ysa", "main :: proc() i32 {\n    return 1 / 0\n}\n");
        let error = RuntimeError::divide_by_zero(
            "/",
            Some("demo.ysa".to_string()),
            Some(Span::new(32, 33)),
        );
        assert_eq!(
            error.render(Some(&source)),
            "demo.ysa:2:12: panic: divide by zero in `/`"
        );
    }

    #[test]
    fn run_main_executes_checked_integer_arithmetic() {
        let source = "main :: proc() i32 {\n    value : i32 : 1 + 2\n    return value\n}\n";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);

        assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(3)));
    }

    #[test]
    fn run_main_reports_checked_overflow_with_location() {
        let source = "main :: proc() i8 {\n    value : i8 : 127 + 1\n    return value\n}\n";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mut mir = lower_to_mir(&analysis.module);
        mir.source_path = Some("overflow.ysa".to_string());

        let error = run_main(&mir).unwrap_err();
        let source_file = SourceFile::new("overflow.ysa", source);
        assert_eq!(
            error.render(Some(&source_file)),
            "overflow.ysa:2:22: panic: checked arithmetic overflow in `+`"
        );
    }

    #[test]
    fn run_main_reports_divide_by_zero_with_location() {
        let source = "main :: proc() i32 {\n    value : i32 : 1 / 0\n    return value\n}\n";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mut mir = lower_to_mir(&analysis.module);
        mir.source_path = Some("divide.ysa".to_string());

        let error = run_main(&mir).unwrap_err();
        let source_file = SourceFile::new("divide.ysa", source);
        assert_eq!(
            error.render(Some(&source_file)),
            "divide.ysa:2:21: panic: divide by zero in `/`"
        );
    }

    #[test]
    fn run_main_executes_struct_aggregate_and_field_projection() {
        let mut structs = HashMap::new();
        structs.insert(
            "Vec2".to_string(),
            MirStruct {
                field_names: vec!["x".to_string(), "y".to_string()],
                field_types: vec![Type::I32, Type::I32],
            },
        );
        let module = MirModule {
            source_path: Some("vec2.ysa".to_string()),
            structs,
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "vec2.ysa::main".to_string(),
                param_count: 0,
                locals: vec![
                    Local {
                        name: "point".to_string(),
                        ty: Type::Struct("Vec2".to_string()),
                        mutable: true,
                    },
                    Local {
                        name: "result".to_string(),
                        ty: Type::I32,
                        mutable: false,
                    },
                ],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![
                        Statement::Assign {
                            source: SourceInfo {
                                span: Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(0),
                                projections: Vec::new(),
                            },
                            value: Rvalue::AggregateStruct {
                                source: SourceInfo {
                                    span: Span::new(0, 0),
                                },
                                ty: Type::Struct("Vec2".to_string()),
                                fields: vec![
                                    Operand::Const(Constant::Int(1)),
                                    Operand::Const(Constant::Int(2)),
                                ],
                            },
                        },
                        Statement::Assign {
                            source: SourceInfo {
                                span: Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(0),
                                projections: vec![Projection::Field(1)],
                            },
                            value: Rvalue::Use {
                                source: SourceInfo {
                                    span: Span::new(0, 0),
                                },
                                ty: Type::I32,
                                operand: Operand::Const(Constant::Int(7)),
                            },
                        },
                        Statement::Assign {
                            source: SourceInfo {
                                span: Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(1),
                                projections: Vec::new(),
                            },
                            value: Rvalue::Use {
                                source: SourceInfo {
                                    span: Span::new(0, 0),
                                },
                                ty: Type::I32,
                                operand: Operand::Copy(Place {
                                    local: LocalId(0),
                                    projections: vec![Projection::Field(1)],
                                }),
                            },
                        },
                    ],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Copy(Place {
                            local: LocalId(1),
                            projections: Vec::new(),
                        })),
                    },
                }],
                return_type: Type::I32,
            }],
        };

        assert_eq!(run_main(&module), Ok(RuntimeValue::Int(7)));
    }

    #[test]
    fn run_main_executes_source_struct_value_literals() {
        let source = r#"
            Vec2 :: struct {
                x : i32,
                y : i32,
            }

            main :: proc() i32 {
                point : mut Vec2 : Vec2.{
                    y: 2,
                    x: 1,
                }
                point.y = 9
                return point.y
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);

        assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(9)));
    }

    #[test]
    fn run_main_executes_match_control_flow() {
        let source = r#"
            main :: proc() i32 {
                flag :: true
                match flag {
                    true => {
                        return 1
                    }
                    _ => {
                        return 0
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);

        assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(1)));
    }

    #[test]
    fn run_main_executes_direct_proc_calls() {
        let source = r#"
            add_one :: proc(value: i32) i32 {
                return value + 1
            }

            main :: proc() i32 {
                return add_one(4)
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);

        assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(5)));
    }
}
