//! Semantic validation for GC-owned native thread creation.

use std::sync::Arc;

use ysa_diagnostics::{Diagnostic, Span};

use crate::{
    Expr, ExprKind, ModuleKey, ProcTypeParam, ResolvedName, Type, Value, builtin_module_path,
};

pub(super) fn evaluate_gc_spawn(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 4 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@gcSpawn",
            "4 arguments",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }

    let mut valid = expect_gc(&args[0], "@gcSpawn", diagnostics);
    if matches!(&args[2].kind, ExprKind::AddressOf(inner) if matches!(inner.kind, ExprKind::Name(_)))
    {
        diagnostics.push(Diagnostic::invalid_reference_lifetime(
            "cannot transfer an address into the current frame to a thread",
            args[2].span,
            Some(args[2].span),
        ));
        valid = false;
    }
    valid &= expect_thread_start(&args[1], diagnostics);
    valid &= expect_mut_pointer(
        &args[2],
        &Type::U8,
        "a `^mut u8` userdata pointer",
        diagnostics,
    );
    valid &= expect_mut_pointer(
        &args[3],
        &Type::U64,
        "a `^mut u64` thread handle",
        diagnostics,
    );

    if valid {
        (Type::I32, None, None)
    } else {
        (Type::Unknown, None, None)
    }
}

pub(super) fn evaluate_gc_join(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 2 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@gcJoin",
            "2 arguments",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let valid = expect_gc(&args[0], "@gcJoin", diagnostics)
        && expect_type(
            "@gcJoin",
            &args[1],
            &Type::U64,
            "a `u64` thread handle",
            diagnostics,
        );
    if valid {
        (Type::I32, None, None)
    } else {
        (Type::Unknown, None, None)
    }
}

fn expect_thread_start(expr: &Expr, diagnostics: &mut Vec<Diagnostic>) -> bool {
    let valid_signature = matches!(
        &expr.ty,
        Type::Proc {
            params,
            return_type,
        } if params.len() == 1
            && mut_pointer_to(&params[0], &Type::U8)
            && mut_pointer_type(return_type, &Type::U8)
    );
    let named_procedure = matches!(expr.const_value, Some(Value::ProcRef { .. }));
    if valid_signature && named_procedure {
        return true;
    }
    diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
        "@gcSpawn",
        "a named `proc(arg: ^mut u8) ^mut u8` procedure",
        Some(expr.span),
    ));
    false
}

fn mut_pointer_to(param: &ProcTypeParam, pointee: &Type) -> bool {
    mut_pointer_type(&param.ty, pointee)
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

fn expect_mut_pointer(
    expr: &Expr,
    pointee: &Type,
    expectation: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> bool {
    if mut_pointer_type(&expr.ty, pointee) {
        return true;
    }
    diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
        "@gcSpawn",
        expectation,
        Some(expr.span),
    ));
    false
}

fn expect_type(
    builtin: &'static str,
    expr: &Expr,
    expected: &Type,
    expectation: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> bool {
    if &expr.ty == expected {
        return true;
    }
    diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
        builtin,
        expectation,
        Some(expr.span),
    ));
    false
}

fn expect_gc(expr: &Expr, builtin: &'static str, diagnostics: &mut Vec<Diagnostic>) -> bool {
    if matches!(
        &expr.ty,
        Type::Aggregate(aggregate)
            if aggregate.name.as_ref() == "Gc"
                && aggregate.module_key.as_ref()
                    == Some(&ModuleKey::SourcePath(builtin_module_path().into()))
    ) {
        return true;
    }
    diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
        builtin,
        "a built-in `Gc` value",
        Some(expr.span),
    ));
    false
}
