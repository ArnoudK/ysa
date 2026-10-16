//! Foreign-function-interface builtin evaluation.

use super::{Arc, BuiltinKind, Diagnostic, Expr, ExprKind, ResolvedName, Span, Type, Value};
use crate::{ExternGcMode, RecursionContract};
pub(crate) fn evaluate_ffi_builtin(
    kind: &BuiltinKind,
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    match kind {
        BuiltinKind::Extern => evaluate_extern_builtin(span, args, diagnostics),
        BuiltinKind::CallbackBorrowed | BuiltinKind::CallbackRetained => {
            crate::typecheck::ffi_boundaries::evaluate_callback_binding(
                kind,
                span,
                args,
                diagnostics,
            )
        }
        _ => unreachable!("non-FFI builtin routed to FFI builtin evaluation"),
    }
}

pub(crate) fn evaluate_link_builtin(
    name: &str,
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let Some(arg) = args.first() else {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            name,
            "one string argument",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    };
    if !matches!(arg.kind, ExprKind::String(_)) {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            name,
            "a string literal",
            Some(arg.span),
        ));
        return (Type::Unknown, None, None);
    }
    (Type::Link, None, None)
}

pub(crate) fn evaluate_extern_builtin(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() < 3 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@extern",
            "3 arguments plus explicit GC and callback-lifetime policies when applicable",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let Some(Value::Abi(abi)) = args[0].const_value.as_ref() else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@extern",
            "an `Abi` as its first argument",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    let ExprKind::String(symbol) = &args[1].kind else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@extern",
            "a string literal as its second argument",
            Some(args[1].span),
        ));
        return (Type::Unknown, None, None);
    };
    let Some(Value::Type(ty @ Type::Proc { .. })) = args[2].const_value.as_ref() else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@extern",
            "a proc type as its third argument",
            Some(args[2].span),
        ));
        return (Type::Unknown, None, None);
    };
    let Some((gc_mode, contract, callback_bindings)) =
        evaluate_extern_boundary_modes(&args[3..], diagnostics)
    else {
        return (Type::Unknown, None, None);
    };
    if let Type::Proc { params, .. } = ty
        && params.iter().any(|param| {
            matches!(&param.ty, Type::Proc { .. })
                && !c_callback_signature_uses_only_abi_types(&param.ty)
        })
    {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@extern",
            "C callback signatures containing only C ABI-compatible value types",
            Some(args[2].span),
        ));
        return (Type::Unknown, None, None);
    }
    if !crate::typecheck::ffi_boundaries::validate_callback_bindings(
        ty,
        &callback_bindings,
        args[2].span,
        diagnostics,
    ) {
        return (Type::Unknown, None, None);
    }
    (
        ty.clone(),
        Some(Value::ExternProc {
            abi: *abi,
            gc_mode,
            contract,
            callback_bindings: callback_bindings.into(),
            symbol: symbol.clone(),
            ty: ty.clone(),
        }),
        None,
    )
}

pub(crate) fn evaluate_extern_boundary_modes(
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<(
    ExternGcMode,
    RecursionContract,
    Vec<crate::ExternCallbackBinding>,
)> {
    let mut gc_mode = ExternGcMode::Safe;
    let mut contract = RecursionContract::Unknown;
    let mut callback_bindings = Vec::new();
    for arg in args {
        match arg.const_value {
            Some(Value::ExternGcMode(ExternGcMode::UnsafeBorrow))
                if gc_mode == ExternGcMode::Safe =>
            {
                gc_mode = ExternGcMode::UnsafeBorrow;
            }
            Some(Value::RecursionContract(RecursionContract::NonRecursive))
                if !contract.trusted() =>
            {
                contract = RecursionContract::NonRecursive;
            }
            Some(Value::ExternCallbackBinding(ref binding)) => {
                callback_bindings.push(binding.clone());
            }
            _ => {
                diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
                    "@extern",
                    "`.gc_unsafe` at most once, `.non_recursive` at most once, and callback policies from `@callbackBorrowed` or `@callbackRetained`",
                    Some(arg.span),
                ));
                return None;
            }
        }
    }
    Some((gc_mode, contract, callback_bindings))
}

pub(crate) fn c_callback_signature_uses_only_abi_types(ty: &Type) -> bool {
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
        | Type::Flags { .. }
        | Type::F32
        | Type::F64
        | Type::Pointer { .. }
        | Type::UnknownArray { .. }
        | Type::Aggregate(_) => true,
        Type::FixedArray { element, .. } => c_callback_signature_uses_only_abi_types(element),
        Type::Proc {
            params,
            return_type,
        } => {
            params
                .iter()
                .all(|param| c_callback_signature_uses_only_abi_types(&param.ty))
                && c_callback_signature_uses_only_abi_types(return_type)
        }
        _ => false,
    }
}
