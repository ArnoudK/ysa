//! Explicit callback lifetime contracts at native FFI boundaries.

use std::sync::Arc;

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax::BuiltinKind;

use crate::{
    Expr, ExprKind, ExternCallbackBinding, ExternCallbackMode, ExternGcMode, ProcTypeParam,
    ResolvedKind, ResolvedName, Type, Value,
};

pub(super) fn evaluate_callback_binding(
    kind: &BuiltinKind,
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let (name, mode, valid_arity) = match kind {
        BuiltinKind::CallbackBorrowed => (
            "@callbackBorrowed",
            ExternCallbackMode::Borrowed,
            matches!(args.len(), 1 | 2),
        ),
        BuiltinKind::CallbackRetained => (
            "@callbackRetained",
            ExternCallbackMode::Retained,
            matches!(args.len(), 1 | 2),
        ),
        _ => {
            diagnostics.push(Diagnostic::compile_error(
                "non-callback builtin reached callback policy evaluation",
                Some(callee_span),
            ));
            return (Type::Unknown, None, None);
        }
    };
    if !valid_arity {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            name,
            "a callback parameter name and optional userdata parameter name",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let Some(callback_param) = literal_name(args.first(), name, diagnostics) else {
        return (Type::Unknown, None, None);
    };
    let userdata_param = match args.get(1) {
        Some(arg) => {
            let Some(name) = literal_name(Some(arg), name, diagnostics) else {
                return (Type::Unknown, None, None);
            };
            Some(name)
        }
        None => None,
    };
    (
        Type::Abi,
        Some(Value::ExternCallbackBinding(ExternCallbackBinding {
            mode,
            callback_param,
            userdata_param,
        })),
        None,
    )
}

pub(super) fn diagnose_callback_call(
    args: &[Expr],
    params: &[ProcTypeParam],
    bindings: &[ExternCallbackBinding],
    _gc_mode: ExternGcMode,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for binding in bindings {
        let Some(callback_index) = param_index(params, &binding.callback_param) else {
            continue;
        };
        if let Some(callback) = args.get(callback_index)
            && !matches!(callback.const_value, Some(Value::ProcRef { .. }))
        {
            diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
                "C callback argument",
                "a named noncapturing procedure with a statically known lifetime",
                Some(callback.span),
            ));
        }
        if binding.mode != ExternCallbackMode::Retained {
            continue;
        }
        let Some(userdata_name) = &binding.userdata_param else {
            continue;
        };
        let Some(userdata) = param_index(params, userdata_name).and_then(|index| args.get(index))
        else {
            continue;
        };
        if userdata.ty.uses_gc_managed_refs() || is_direct_stack_address(userdata) {
            diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
                "retained C callback userdata",
                "non-GC storage that is not a direct address into the current stack frame",
                Some(userdata.span),
            ));
        }
    }
}

fn param_index(params: &[ProcTypeParam], name: &str) -> Option<usize> {
    params.iter().position(|param| param.name == name)
}

fn is_direct_stack_address(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::AddressOf(place) if place_roots_in_local(place))
}

fn place_roots_in_local(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Name(_) => expr
            .resolved_to
            .as_ref()
            .is_some_and(|resolved| resolved.kind == ResolvedKind::Local),
        ExprKind::Field(base, _) | ExprKind::SliceIndex(base, _) => place_roots_in_local(base),
        _ => false,
    }
}

pub(super) fn validate_callback_bindings(
    ty: &Type,
    bindings: &[ExternCallbackBinding],
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> bool {
    let Type::Proc { params, .. } = ty else {
        return false;
    };
    let callback_count = params
        .iter()
        .filter(|param| matches!(param.ty, Type::Proc { .. }))
        .count();
    if callback_count != bindings.len() {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@extern",
            "exactly one `@callbackBorrowed` or `@callbackRetained` binding for every callback parameter",
            Some(span),
        ));
        return false;
    }
    let mut seen = Vec::with_capacity(bindings.len());
    for binding in bindings {
        let Some(callback) = named_param(params, &binding.callback_param) else {
            return invalid_binding(binding, "an existing callback parameter", span, diagnostics);
        };
        if !matches!(callback.ty, Type::Proc { .. }) || seen.contains(&binding.callback_param) {
            return invalid_binding(
                binding,
                "a unique procedure-typed parameter",
                span,
                diagnostics,
            );
        }
        seen.push(binding.callback_param.clone());
        if let Some(userdata_name) = &binding.userdata_param {
            let Some(userdata) = named_param(params, userdata_name) else {
                return invalid_binding(
                    binding,
                    "an existing userdata pointer parameter",
                    span,
                    diagnostics,
                );
            };
            if !matches!(
                userdata.ty,
                Type::Pointer { .. } | Type::UnknownArray { .. }
            ) {
                return invalid_binding(
                    binding,
                    "a pointer-typed userdata parameter",
                    span,
                    diagnostics,
                );
            }
        }
    }
    true
}

fn named_param<'a>(params: &'a [ProcTypeParam], name: &str) -> Option<&'a ProcTypeParam> {
    params.iter().find(|param| param.name == name)
}

fn invalid_binding(
    binding: &ExternCallbackBinding,
    expectation: &str,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> bool {
    diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
        "@extern callback binding",
        format!("{expectation}; binding named `{}`", binding.callback_param),
        Some(span),
    ));
    false
}

fn literal_name(
    arg: Option<&Expr>,
    builtin: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<String> {
    let arg = arg?;
    let ExprKind::String(value) = &arg.kind else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            builtin,
            "string literal parameter names",
            Some(arg.span),
        ));
        return None;
    };
    Some(value.clone())
}
