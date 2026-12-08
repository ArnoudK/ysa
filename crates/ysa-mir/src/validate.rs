use std::fmt;

use ysa_diagnostics::Span;
use ysa_sema::{MemoryOrder, Type};

use crate::{
    AtomicRmwOp, BasicBlockId, CallTarget, Constant, MirAggregateKind, MirAsmDirection,
    MirFunction, MirModule, Operand, Place, PlaceIndex, Rvalue, Statement, Terminator,
};

mod atomic;
mod calls;
mod gc_threads;
mod initialization;
mod memory;
mod rvalue;

pub(super) use atomic::*;
pub(super) use calls::*;
pub(super) use memory::*;
pub(super) use rvalue::*;

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR representation of `MirValidationError`.
pub struct MirValidationError {
    /// Source file containing the malformed MIR, when known.
    pub source_path: Option<String>,
    /// Source range responsible for the malformed MIR, when known.
    pub span: Option<Span>,
    /// The `function` component.
    pub function: Option<String>,
    /// The `block` component.
    pub block: Option<BasicBlockId>,
    /// The `message` component.
    pub message: String,
}

impl fmt::Display for MirValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.function, self.block) {
            (Some(function), Some(block)) => write!(
                formatter,
                "invalid MIR in function `{function}`, block {}: {}",
                block.0, self.message
            ),
            (Some(function), None) => {
                write!(
                    formatter,
                    "invalid MIR in function `{function}`: {}",
                    self.message
                )
            }
            (None, _) => write!(formatter, "invalid MIR: {}", self.message),
        }
    }
}

impl std::error::Error for MirValidationError {}

/// Validates all MIR functions and their control-flow graphs.
///
/// # Errors
///
/// Returns the first structural MIR invariant violation with source context when available.
pub fn validate_mir(module: &MirModule) -> Result<(), MirValidationError> {
    for function in &module.functions {
        validate_function_header(module, function)?;
    }
    for function in &module.functions {
        validate_function(module, function)?;
        initialization::validate_initialization(module, function)?;
    }
    Ok(())
}

fn validate_function_header(
    module: &MirModule,
    function: &MirFunction,
) -> Result<(), MirValidationError> {
    if function.gc_enabled
        && let Some(export) = &function.export
    {
        let mut error = function_error(
            module,
            function,
            "native exports cannot require a hidden collector context",
        );
        error.span = Some(export.span);
        return Err(error);
    }
    if function.param_count > function.locals.len() {
        return Err(function_error(
            module,
            function,
            format!(
                "parameter count {} exceeds local count {}",
                function.param_count,
                function.locals.len()
            ),
        ));
    }
    if function.blocks.is_empty() {
        return Err(function_error(
            module,
            function,
            "function has no entry block",
        ));
    }

    Ok(())
}

fn validate_function(module: &MirModule, function: &MirFunction) -> Result<(), MirValidationError> {
    for (index, block) in function.blocks.iter().enumerate() {
        if block.id.0 as usize != index {
            return Err(block_error(
                module,
                function,
                block.id,
                block_source(block),
                format!("block id does not match its index {index}"),
            ));
        }
        for statement in &block.statements {
            validate_statement(module, function, block.id, statement)?;
        }
        validate_terminator(module, function, block.id, &block.terminator)?;
    }
    Ok(())
}

fn validate_statement(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    statement: &Statement,
) -> Result<(), MirValidationError> {
    match statement {
        Statement::Assign { target, value, .. } => {
            let span = Some(statement_source(statement).span);
            validate_place(module, function, block, target, span)?;
            validate_rvalue(module, function, block, value, span)?;
            let target_ty = module
                .place_type(function, target)
                .map_err(|error| block_error(module, function, block, span, error.message))?;
            let value_ty = value.result_type();
            if !mir_types_compatible(&target_ty, &value_ty) {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    format!(
                        "assignment target has type `{}`, but its rvalue produces `{}`",
                        target_ty.display(),
                        value_ty.display()
                    ),
                ));
            }
            Ok(())
        }
        Statement::Eval { value, .. } => validate_rvalue(
            module,
            function,
            block,
            value,
            Some(statement_source(statement).span),
        ),
        Statement::Asm { operands, .. } => {
            let span = Some(statement_source(statement).span);
            for operand in operands {
                if !matches!(operand.direction, MirAsmDirection::Out) {
                    validate_operand(module, function, block, &operand.value, span)?;
                }
                if matches!(operand.direction, MirAsmDirection::In) {
                    continue;
                }
                let Some(place) = &operand.place else {
                    return Err(MirValidationError {
                        source_path: function.source_path().map(str::to_owned),
                        span,
                        function: Some(function.name.clone()),
                        block: Some(block),
                        message: format!(
                            "inline-assembly `{}` operand without a target place",
                            if matches!(operand.direction, MirAsmDirection::Out) {
                                "out"
                            } else {
                                "inout"
                            }
                        ),
                    });
                };
                validate_place(module, function, block, place, span)?;
            }
            Ok(())
        }
    }
}

fn validate_terminator(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    terminator: &Terminator,
) -> Result<(), MirValidationError> {
    match terminator {
        Terminator::Unreachable { .. } | Terminator::NoArmMatched { .. } => {}
        Terminator::Return { value, .. } => {
            let span = terminator_source(terminator).map(|source| source.span);
            let expects_value = function.return_type != Type::Unit;
            if expects_value != value.is_some() {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    if expects_value {
                        "non-void return has no value"
                    } else {
                        "void return unexpectedly has a value"
                    },
                ));
            }
            if let Some(value) = value {
                validate_operand(module, function, block, value, span)?;
                let value_ty = module
                    .operand_type(function, value)
                    .map_err(|error| block_error(module, function, block, span, error.message))?;
                if !mir_types_compatible(&function.return_type, &value_ty) {
                    return Err(block_error(
                        module,
                        function,
                        block,
                        span,
                        format!(
                            "return expects `{}`, but its operand has type `{}`",
                            function.return_type.display(),
                            value_ty.display()
                        ),
                    ));
                }
            }
        }
        Terminator::Goto { source, target } => {
            validate_target(module, function, block, *target, Some(source.span))?;
        }
        Terminator::Switch {
            source,
            discr,
            arms,
            otherwise,
            ..
        } => {
            validate_operand(module, function, block, discr, Some(source.span))?;
            let discr_ty = module.operand_type(function, discr).map_err(|error| {
                block_error(module, function, block, Some(source.span), error.message)
            })?;
            if !is_integer_type(&discr_ty)
                && !matches!(discr_ty, Type::Bool | Type::String | Type::Flags { .. })
            {
                return Err(block_error(
                    module,
                    function,
                    block,
                    Some(source.span),
                    "switch discriminant must be an integer, boolean, flags, or string value",
                ));
            }
            validate_switch_arms(module, function, block, source.span, &discr_ty, arms)?;
            let Some(target) = otherwise else {
                return Err(block_error(
                    module,
                    function,
                    block,
                    Some(source.span),
                    "switch has no otherwise target",
                ));
            };
            validate_target(module, function, block, *target, Some(source.span))?;
        }
    }
    Ok(())
}

fn validate_switch_arms(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    span: Span,
    discr_ty: &Type,
    arms: &[(Constant, BasicBlockId)],
) -> Result<(), MirValidationError> {
    let mut seen = std::collections::HashSet::with_capacity(arms.len());
    for (constant, target) in arms {
        let valid = match constant {
            Constant::Int(_) => is_integer_type(discr_ty) || matches!(discr_ty, Type::Flags { .. }),
            Constant::Bool(_) => *discr_ty == Type::Bool,
            Constant::String(_) => *discr_ty == Type::String,
            _ => false,
        };
        if !valid {
            return Err(block_error(
                module,
                function,
                block,
                Some(span),
                "switch arm constant does not match discriminant type",
            ));
        }
        if !seen.insert(format!("{constant:?}")) {
            return Err(block_error(
                module,
                function,
                block,
                Some(span),
                "switch contains a duplicate arm constant",
            ));
        }
        validate_target(module, function, block, *target, Some(span))?;
    }
    Ok(())
}

fn validate_operands(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    operands: &[&Operand],
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    for operand in operands {
        validate_operand(module, function, block, operand, span)?;
    }
    Ok(())
}

fn validate_operand(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    operand: &Operand,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    match operand {
        Operand::Copy(place) => validate_place(module, function, block, place, span),
        Operand::Const(Constant::ProcRef {
            function: target,
            ty,
        }) => validate_proc_reference(module, function, block, *target, ty, span),
        Operand::Const(_) => Ok(()),
    }
}

fn validate_place(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    place: &Place,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    validate_local(module, function, block, place.local.0, span)?;
    for projection in &place.projections {
        if let crate::Projection::Index(PlaceIndex::Local(local)) = projection {
            validate_local(module, function, block, local.0, span)?;
            let index_ty = &function.locals[local.0 as usize].ty;
            if !is_integer_type(index_ty) {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    format!(
                        "index local {} must have an integer type, found `{}`",
                        local.0,
                        index_ty.display()
                    ),
                ));
            }
        }
    }
    module
        .place_type(function, place)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    Ok(())
}

fn is_integer_type(ty: &Type) -> bool {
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
            | Type::USize
            | Type::ISize
            | Type::ConstInt
    )
}

fn mir_types_compatible(expected: &Type, actual: &Type) -> bool {
    if expected == actual
        || (*actual == Type::ConstInt
            && (is_integer_type(expected) || matches!(expected, Type::Flags { .. })))
    {
        return true;
    }
    match (expected, actual) {
        (
            Type::Pointer {
                pointee: expected_pointee,
                mutable: expected_mutable,
            },
            Type::Pointer {
                pointee: actual_pointee,
                mutable: actual_mutable,
            },
        ) => {
            (!expected_mutable || *actual_mutable)
                && mir_types_compatible(expected_pointee, actual_pointee)
        }
        (
            Type::UnknownArray {
                element: expected_element,
                zero_terminated: expected_zero,
                mutable: expected_mutable,
            },
            Type::UnknownArray {
                element: actual_element,
                zero_terminated: actual_zero,
                mutable: actual_mutable,
            },
        )
        | (
            Type::Slice {
                element: expected_element,
                zero_terminated: expected_zero,
                mutable: expected_mutable,
            },
            Type::Slice {
                element: actual_element,
                zero_terminated: actual_zero,
                mutable: actual_mutable,
            },
        ) => {
            expected_zero == actual_zero
                && (!expected_mutable || *actual_mutable)
                && mir_types_compatible(expected_element, actual_element)
        }
        (
            Type::Slice {
                element,
                zero_terminated: false,
                mutable: false,
            },
            Type::String,
        ) => element.as_ref() == &Type::U8,
        (
            Type::Proc {
                params: expected_params,
                return_type: expected_return,
            },
            Type::Proc {
                params: actual_params,
                return_type: actual_return,
            },
        ) => {
            expected_params.len() == actual_params.len()
                && expected_params
                    .iter()
                    .zip(actual_params.iter())
                    .all(|(expected, actual)| {
                        mir_types_compatible(&expected.ty, &actual.ty)
                            && mir_types_compatible(&actual.ty, &expected.ty)
                    })
                && mir_types_compatible(expected_return, actual_return)
                && mir_types_compatible(actual_return, expected_return)
        }
        _ => false,
    }
}

fn validate_operand_has_type(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    operand: &Operand,
    expected: &Type,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let actual = module
        .operand_type(function, operand)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    if mir_types_compatible(expected, &actual) {
        return Ok(());
    }
    Err(block_error(
        module,
        function,
        block,
        span,
        format!(
            "operand expects `{}`, but has type `{}`",
            expected.display(),
            actual.display()
        ),
    ))
}

fn validate_local(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    local: u32,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    if local as usize >= function.locals.len() {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!("local {local} does not exist"),
        ));
    }
    Ok(())
}

fn validate_target(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    target: BasicBlockId,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    if target.0 as usize >= function.blocks.len() {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!("target block {} does not exist", target.0),
        ));
    }
    Ok(())
}

fn validate_function_target(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    target: u32,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    if target as usize >= module.functions.len() {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!("target function {target} does not exist"),
        ));
    }
    Ok(())
}

fn function_error(
    _module: &MirModule,
    function: &MirFunction,
    message: impl Into<String>,
) -> MirValidationError {
    MirValidationError {
        source_path: function.source_path().map(str::to_owned),
        span: None,
        function: Some(function.canonical_path.mangle()),
        block: None,
        message: message.into(),
    }
}

fn block_error(
    _module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    span: Option<Span>,
    message: impl Into<String>,
) -> MirValidationError {
    MirValidationError {
        source_path: function.source_path().map(str::to_owned),
        span,
        function: Some(function.canonical_path.mangle()),
        block: Some(block),
        message: message.into(),
    }
}

fn statement_source(statement: &Statement) -> crate::SourceInfo {
    match statement {
        Statement::Asm { source, .. }
        | Statement::Assign { source, .. }
        | Statement::Eval { source, .. } => *source,
    }
}

fn terminator_source(terminator: &Terminator) -> Option<crate::SourceInfo> {
    match terminator {
        Terminator::Unreachable { source }
        | Terminator::NoArmMatched { source }
        | Terminator::Switch { source, .. }
        | Terminator::Goto { source, .. } => Some(*source),
        Terminator::Return { source, .. } => *source,
    }
}

fn block_source(block: &crate::BasicBlock) -> Option<Span> {
    block
        .statements
        .first()
        .map(statement_source)
        .or_else(|| terminator_source(&block.terminator))
        .map(|source| source.span)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ysa_diagnostics::Span;
    use ysa_sema::{CanonicalPath, ModuleKey};

    use super::*;
    use crate::{
        BasicBlock, Local, LocalId, MirStructTable, PlaceProjections, Projection, SourceInfo,
    };

    #[test]
    fn rejects_invalid_switch_arms_and_missing_default_with_source_location() {
        for (arms, otherwise, message) in [
            (
                vec![(Constant::String("bad".into()), BasicBlockId(0))],
                Some(BasicBlockId(0)),
                "does not match",
            ),
            (
                vec![
                    (Constant::Int(1), BasicBlockId(0)),
                    (Constant::Int(1), BasicBlockId(0)),
                ],
                Some(BasicBlockId(0)),
                "duplicate",
            ),
            (vec![], None, "otherwise"),
        ] {
            let span = Span::new(5, 9);
            let module = module_with_terminator(Terminator::Switch {
                source: SourceInfo { span },
                discr: Operand::Const(Constant::Int(1)),
                arms,
                otherwise,
            });
            let Err(error) = validate_mir(&module) else {
                panic!("invalid switch accepted");
            };
            assert_eq!(error.span, Some(span));
            assert!(error.message.contains(message), "{error}");
        }
    }

    #[test]
    fn rejects_call_gc_flags_that_disagree_with_the_callee() {
        let span = Span::new(5, 10);
        let mut module = module_with_terminator(Terminator::Return {
            source: Some(SourceInfo { span }),
            value: Some(Operand::Const(Constant::Int(0))),
        });
        let mut callee = module.functions[0].clone();
        callee.gc_enabled = true;
        module.functions.push(callee);
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo { span },
                value: Rvalue::Call {
                    source: SourceInfo { span },
                    ty: Type::I32,
                    callee: CallTarget::Function(crate::FunctionId(1)),
                    abi: crate::CallAbi::Ysa,
                    safepoint: false,
                    args: Box::default(),
                    params: Arc::default(),
                },
            });
        let Err(error) = validate_mir(&module) else {
            panic!("incorrect call flags accepted");
        };
        assert_eq!(error.span, Some(span));
        assert!(error.message.contains("GC requirements"));
    }
    #[test]
    fn unknown_array_compatibility_preserves_access_and_shape() {
        let array = |mutable, zero_terminated, element| Type::UnknownArray {
            element: Arc::new(element),
            mutable,
            zero_terminated,
        };
        let read = array(false, false, Type::U8);
        let write = array(true, false, Type::U8);
        assert!(mir_types_compatible(&read, &write));
        assert!(!mir_types_compatible(&write, &read));
        assert!(!mir_types_compatible(&read, &array(false, true, Type::U8)));
        assert!(!mir_types_compatible(
            &read,
            &array(false, false, Type::I32)
        ));
    }

    fn module_with_terminator(terminator: Terminator) -> MirModule {
        MirModule {
            source_path: Some("test.ysa".to_string()),

            structs: MirStructTable::new(),
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_path: CanonicalPath::new(ModuleKey::SourcePath("test.ysa".into()))
                    .child("main"),
                source: None,
                export: None,
                gc_enabled: false,
                param_count: 0,
                locals: vec![],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![],
                    terminator,
                }],
                return_type: Type::I32,
            }],
            global_asm: Vec::new(),
        }
    }

    #[test]
    fn rejects_gc_operation_without_collector_context_at_source_location() {
        let span = Span::new(7, 16);
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo { span },
                value: Rvalue::GcEnable {
                    source: SourceInfo { span },
                },
            });
        let Err(error) = validate_mir(&module) else {
            panic!("GC operation without collector context must be rejected");
        };
        assert_eq!(error.span, Some(span));
        assert_eq!(error.source_path.as_deref(), Some("test.ysa"));
        assert!(error.message.contains("collector context"));
        module.functions[0].gc_enabled = true;
        assert!(validate_mir(&module).is_ok());
    }

    #[test]
    fn rejects_procedure_reference_signature_mismatch_at_source_location() {
        let span = Span::new(12, 18);
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo { span },
                value: Rvalue::Use {
                    source: SourceInfo { span },
                    ty: Type::Proc {
                        params: Arc::default(),
                        return_type: Arc::new(Type::Unit),
                    },
                    operand: Operand::Const(Constant::ProcRef {
                        function: crate::FunctionId(0),
                        ty: Type::Proc {
                            params: Arc::default(),
                            return_type: Arc::new(Type::Unit),
                        },
                    }),
                },
            });
        let Err(error) = validate_mir(&module) else {
            panic!("mismatched procedure reference must be rejected");
        };
        assert_eq!(error.span, Some(span));
        assert_eq!(error.source_path.as_deref(), Some("test.ysa"));
        assert!(error.message.contains("disagrees with code procedure"));
    }

    #[test]
    fn validates_all_parameter_counts_before_following_calls() {
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        let mut callee = module.functions[0].clone();
        callee.name = "callee".into();
        callee.param_count = 1;
        module.functions.push(callee);
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo {
                    span: Span::new(0, 1),
                },
                value: Rvalue::Call {
                    source: SourceInfo {
                        span: Span::new(0, 1),
                    },
                    ty: Type::I32,
                    callee: CallTarget::Function(crate::FunctionId(1)),
                    abi: crate::CallAbi::Ysa,
                    safepoint: false,
                    args: Box::default(),
                    params: Arc::default(),
                },
            });
        let Err(error) = validate_mir(&module) else {
            panic!("invalid callee parameter count must be rejected");
        };
        assert!(
            error
                .message
                .contains("parameter count 1 exceeds local count 0")
        );
    }

    #[test]
    fn rejects_missing_non_void_return_value() {
        let module = module_with_terminator(Terminator::Return {
            source: None,
            value: None,
        });
        let Err(error) = validate_mir(&module) else {
            panic!("expected missing-return validation error");
        };
        assert!(error.message.contains("non-void return has no value"));
    }

    #[test]
    fn rejects_invalid_control_flow_target() {
        let span = Span::new(3, 8);
        let module = module_with_terminator(Terminator::Goto {
            source: SourceInfo { span },
            target: BasicBlockId(4),
        });
        let Err(error) = validate_mir(&module) else {
            panic!("expected invalid-target validation error");
        };
        assert!(error.message.contains("target block 4 does not exist"));
        assert_eq!(error.span, Some(span));
    }

    #[test]
    fn rejects_closure_with_unknown_code_identity_at_source_location() {
        let span = Span::new(12, 31);
        let mut module = module_with_terminator(Terminator::Return {
            source: Some(SourceInfo { span }),
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].locals.push(Local {
            name: "environment".to_string(),
            definition_span: Some(span),
            ty: Type::Pointer {
                pointee: Arc::new(Type::U8),
                mutable: true,
            },
            mutable: false,
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo { span },
                value: Rvalue::Closure {
                    source: SourceInfo { span },
                    ty: Type::Proc {
                        params: Arc::from([]),
                        return_type: Arc::new(Type::I32),
                    },
                    function: crate::FunctionId(9),
                    environment: Operand::Copy(Place {
                        local: LocalId(0),
                        projections: PlaceProjections::new(),
                    }),
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("closure with unknown code must be rejected");
        };
        assert_eq!(error.span, Some(span));
        assert!(error.message.contains("unknown function 9"));
    }

    #[test]
    fn rejects_protocol_table_with_unknown_method_identity_at_source_location() {
        let span = Span::new(18, 44);
        let mut module = module_with_terminator(Terminator::Return {
            source: Some(SourceInfo { span }),
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].locals.push(Local {
            name: "object".to_string(),
            definition_span: Some(span),
            ty: Type::Pointer {
                pointee: Arc::new(Type::U8),
                mutable: true,
            },
            mutable: false,
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo { span },
                value: Rvalue::ProtocolObject {
                    source: SourceInfo { span },
                    ty: Type::DynamicProtocol(ysa_sema::AggregateType::unresolved("Writer")),
                    object: Operand::Copy(Place {
                        local: LocalId(0),
                        projections: PlaceProjections::new(),
                    }),
                    methods: vec![crate::FunctionId(9)].into_boxed_slice(),
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("protocol table with unknown method must be rejected");
        };
        assert_eq!(error.span, Some(span));
        assert!(error.message.contains("does not exist"));
    }

    #[test]
    fn rejects_invalid_atomic_ordering_with_source_location() {
        let span = Span::new(8, 27);
        let mut module = module_with_terminator(Terminator::Return {
            source: Some(SourceInfo { span }),
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].locals.push(Local {
            name: "atomic_ptr".to_string(),
            definition_span: Some(span),
            ty: Type::Pointer {
                pointee: Arc::new(Type::Atomic(Arc::new(Type::I32))),
                mutable: false,
            },
            mutable: false,
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo { span },
                value: Rvalue::AtomicLoad {
                    source: SourceInfo { span },
                    ty: Type::I32,
                    pointer: Operand::Copy(Place {
                        local: LocalId(0),
                        projections: PlaceProjections::new(),
                    }),
                    order: MemoryOrder::Release,
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("invalid atomic load ordering must be rejected");
        };
        assert_eq!(error.span, Some(span));
        assert!(error.message.contains("atomic load cannot use release"));
    }

    #[test]
    fn preserves_source_location_for_invalid_statement_local() {
        let mut module = module_with_terminator(Terminator::Return {
            source: Some(SourceInfo {
                span: Span::new(20, 26),
            }),
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo {
                    span: Span::new(12, 16),
                },
                value: Rvalue::Use {
                    source: SourceInfo {
                        span: Span::new(12, 16),
                    },
                    ty: Type::I32,
                    operand: Operand::Copy(Place {
                        local: LocalId(7),
                        projections: PlaceProjections::new(),
                    }),
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("expected invalid-local validation error");
        };
        assert_eq!(error.source_path.as_deref(), Some("test.ysa"));
        assert_eq!(error.span, Some(Span::new(12, 16)));
        assert!(error.message.contains("local 7 does not exist"));
    }

    #[test]
    fn rejects_projection_incompatible_with_local_type() {
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].locals.push(Local {
            name: "value".to_string(),
            definition_span: Some(Span::new(2, 7)),
            ty: Type::I32,
            mutable: false,
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo {
                    span: Span::new(12, 18),
                },
                value: Rvalue::Use {
                    source: SourceInfo {
                        span: Span::new(12, 18),
                    },
                    ty: Type::I32,
                    operand: Operand::Copy(Place {
                        local: LocalId(0),
                        projections: PlaceProjections::from_vec(vec![Projection::Deref]),
                    }),
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("expected invalid-projection validation error");
        };
        assert_eq!(error.span, Some(Span::new(12, 18)));
        assert!(
            error
                .message
                .contains("deref projection requires a pointer")
        );
    }

    #[test]
    fn rejects_assignment_rvalue_type_mismatch() {
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].locals.push(Local {
            name: "value".to_string(),
            definition_span: Some(Span::new(2, 7)),
            ty: Type::I32,
            mutable: false,
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Assign {
                source: SourceInfo {
                    span: Span::new(12, 17),
                },
                target: Place {
                    local: LocalId(0),
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Use {
                    source: SourceInfo {
                        span: Span::new(12, 17),
                    },
                    ty: Type::Bool,
                    operand: Operand::Const(Constant::Bool(true)),
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("expected assignment-type validation error");
        };
        assert_eq!(error.span, Some(Span::new(12, 17)));
        assert!(error.message.contains("assignment target has type `i32`"));
    }

    #[test]
    fn rejects_slice_index_with_non_sequence_operand() {
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].locals.push(Local {
            name: "value".to_string(),
            definition_span: Some(Span::new(2, 7)),
            ty: Type::I32,
            mutable: false,
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo {
                    span: Span::new(12, 20),
                },
                value: Rvalue::SliceIndex {
                    source: SourceInfo {
                        span: Span::new(12, 20),
                    },
                    element_ty: Type::I32,
                    slice: Operand::Copy(Place {
                        local: LocalId(0),
                        projections: PlaceProjections::new(),
                    }),
                    index: Operand::Const(Constant::Int(0)),
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("expected sequence-index validation error");
        };
        assert_eq!(error.span, Some(Span::new(12, 20)));
        assert!(error.message.contains("sequence index requires"));
    }

    #[test]
    fn rejects_fixed_array_with_wrong_element_count() {
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo {
                    span: Span::new(12, 20),
                },
                value: Rvalue::AggregateStruct {
                    source: SourceInfo {
                        span: Span::new(12, 20),
                    },
                    ty: Type::FixedArray {
                        element: Arc::new(Type::I32),
                        len: 2,
                    },
                    fields: vec![Operand::Const(Constant::Int(1))],
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("wrong array length must be rejected");
        };
        assert_eq!(error.span, Some(Span::new(12, 20)));
        assert!(error.message.contains("expects 2 elements, found 1"));
    }

    #[test]
    fn rejects_option_some_without_payload() {
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo {
                    span: Span::new(12, 20),
                },
                value: Rvalue::Variant {
                    source: SourceInfo {
                        span: Span::new(12, 20),
                    },
                    ty: Type::Option(Arc::new(Type::I32)),
                    variant_index: 1,
                    payload: None,
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("missing option payload must be rejected");
        };
        assert_eq!(error.span, Some(Span::new(12, 20)));
        assert!(error.message.contains("requires a `i32` payload"));
    }

    #[test]
    fn rejects_mem_copy_into_read_only_slice() {
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        let slice_ty = Type::Slice {
            element: Arc::new(Type::U8),
            zero_terminated: false,
            mutable: false,
        };
        module.functions[0].locals.extend([
            Local {
                name: "dst".to_string(),
                definition_span: None,
                ty: slice_ty.clone(),
                mutable: false,
            },
            Local {
                name: "src".to_string(),
                definition_span: None,
                ty: slice_ty,
                mutable: false,
            },
        ]);
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo {
                    span: Span::new(12, 20),
                },
                value: Rvalue::MemCopy {
                    source: SourceInfo {
                        span: Span::new(12, 20),
                    },
                    dst: Operand::Copy(Place {
                        local: LocalId(0),
                        projections: PlaceProjections::new(),
                    }),
                    src: Operand::Copy(Place {
                        local: LocalId(1),
                        projections: PlaceProjections::new(),
                    }),
                    count: None,
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("read-only copy target must be rejected");
        };
        assert_eq!(error.span, Some(Span::new(12, 20)));
        assert!(
            error
                .message
                .contains("destination must be a mutable slice")
        );
    }
}
