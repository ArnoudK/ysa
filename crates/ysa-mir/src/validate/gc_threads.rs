//! Structural validation for GC-owned thread creation MIR.

use ysa_diagnostics::Span;
use ysa_sema::{ModuleKey, Type, builtin_module_path};

use crate::{BasicBlockId, MirFunction, MirModule, Rvalue};

use super::{MirValidationError, block_error, validate_operand, validate_operand_has_type};

pub(super) fn validate_gc_spawn(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let Rvalue::GcSpawn {
        gc,
        function: target,
        arg,
        out,
        ..
    } = value
    else {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "non-spawn rvalue reached GC thread validation",
        ));
    };
    validate_operand(module, function, block, gc, span)?;
    validate_gc_operand(module, function, block, gc, span)?;
    validate_mut_pointer(module, function, block, arg, &Type::U8, span)?;
    validate_mut_pointer(module, function, block, out, &Type::U64, span)?;

    let target = module.function(*target).ok_or_else(|| {
        block_error(
            module,
            function,
            block,
            span,
            format!("GC thread entry function `{target:?}` does not exist"),
        )
    })?;
    if !target.gc_enabled {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "GC thread entry `{}` must use its owning garbage collector",
                target.name
            ),
        ));
    }
    let valid_signature = target.param_count == 1
        && target
            .locals
            .first()
            .is_some_and(|local| mut_pointer_type(&local.ty, &Type::U8))
        && mut_pointer_type(&target.return_type, &Type::U8);
    if !valid_signature {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "GC thread entry `{}` must have type `proc(arg: ^mut u8) ^mut u8`",
                target.name
            ),
        ));
    }
    Ok(())
}

pub(super) fn validate_gc_join(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let Rvalue::GcJoin { gc, handle, .. } = value else {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "non-join rvalue reached GC thread validation",
        ));
    };
    validate_operand(module, function, block, gc, span)?;
    validate_gc_operand(module, function, block, gc, span)?;
    validate_operand(module, function, block, handle, span)?;
    validate_operand_has_type(module, function, block, handle, &Type::U64, span)
}

fn validate_mut_pointer(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    operand: &crate::Operand,
    pointee: &Type,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    validate_operand(module, function, block, operand, span)?;
    let actual = module
        .operand_type(function, operand)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    if mut_pointer_type(&actual, pointee) {
        Ok(())
    } else {
        Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "GC thread operand must be `^mut {}`, found `{}`",
                pointee.display(),
                actual.display()
            ),
        ))
    }
}

fn validate_gc_operand(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    operand: &crate::Operand,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let actual = module
        .operand_type(function, operand)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    if matches!(
        actual,
        Type::Aggregate(ref aggregate)
            if aggregate.name.as_ref() == "Gc"
                && aggregate.module_key.as_ref()
                    == Some(&ModuleKey::SourcePath(builtin_module_path().into()))
    ) {
        Ok(())
    } else {
        Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "GC thread operand must be built-in `Gc`, found `{}`",
                actual.display()
            ),
        ))
    }
}

fn mut_pointer_type(ty: &Type, expected_pointee: &Type) -> bool {
    matches!(
        ty,
        Type::Pointer {
            pointee,
            mutable: true,
            ..
        } if pointee.as_ref() == expected_pointee
    )
}

#[cfg(test)]
mod tests {
    use ysa_sema::analyze;
    use ysa_syntax::parse;

    use crate::{Constant, Operand, Rvalue, Statement, lower_to_mir, validate_mir};

    const SOURCE: &str = r"
        worker :: proc(arg: ^mut u8) ^mut u8 {
            @withGC()
            return arg
        }
        main :: proc() i32 {
            gc :: @createGC()
            handle : mut u64 = 0
            return @gcSpawn(gc, worker, @null(^mut u8), ^handle)
        }
    ";

    #[test]
    fn lowers_and_validates_gc_spawn_identity() {
        let analyzed = analyze(&parse(SOURCE).module);
        assert!(
            analyzed.diagnostics.is_empty(),
            "{:?}",
            analyzed.diagnostics
        );
        let mir = lower_to_mir(&analyzed.module).unwrap_or_else(|error| panic!("{error}"));
        assert!(mir.functions.iter().any(|function| {
            function.blocks.iter().any(|block| {
                block.statements.iter().any(|statement| {
                    matches!(
                        statement,
                        Statement::Assign {
                            value: Rvalue::GcSpawn { .. },
                            ..
                        }
                    )
                })
            })
        }));
        validate_mir(&mir).unwrap_or_else(|error| panic!("{error}"));
    }

    #[test]
    fn rejects_a_spawn_target_without_gc_ownership() {
        let analyzed = analyze(&parse(SOURCE).module);
        let mut mir = lower_to_mir(&analyzed.module).unwrap_or_else(|error| panic!("{error}"));
        let worker = mir
            .functions
            .iter_mut()
            .find(|function| function.name == "worker")
            .unwrap_or_else(|| panic!("missing worker function"));
        worker.gc_enabled = false;
        for block in &mut worker.blocks {
            block.statements.retain(|statement| {
                !matches!(
                    statement,
                    Statement::Eval {
                        value: Rvalue::GcEnable { .. },
                        ..
                    }
                )
            });
        }
        let Err(error) = validate_mir(&mir) else {
            panic!("non-GC entry must be rejected");
        };
        assert!(
            error
                .message
                .contains("must use its owning garbage collector")
        );
        assert!(error.span.is_some());
    }

    #[test]
    fn rejects_a_gc_join_with_a_non_u64_handle() {
        let analyzed = analyze(
            &parse(
                r"
                    main :: proc() i32 {
                        gc :: @createGC()
                        handle : u64 = 1
                        return @gcJoin(gc, handle)
                    }
                ",
            )
            .module,
        );
        let mut mir = lower_to_mir(&analyzed.module).unwrap_or_else(|error| panic!("{error}"));
        let join = mir
            .functions
            .iter_mut()
            .flat_map(|function| &mut function.blocks)
            .flat_map(|block| &mut block.statements)
            .find_map(|statement| match statement {
                Statement::Assign {
                    value: Rvalue::GcJoin { handle, .. },
                    ..
                } => Some(handle),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing GC join rvalue"));
        *join = Operand::Const(Constant::Bool(true));
        let Err(error) = validate_mir(&mir) else {
            panic!("non-u64 GC join handle must be rejected");
        };
        assert!(
            error
                .message
                .contains("operand expects `u64`, but has type `bool`")
        );
        assert!(error.span.is_some());
    }
}
