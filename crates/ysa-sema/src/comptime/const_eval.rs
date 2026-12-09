//! Evaluate source constants whose initializers call a `comptime proc` for a
//! value. A constant's initializer is compile-time code, so such a call runs
//! during elaboration and the constant takes the value it produced.

use ysa_diagnostics::{ComptimeConstFailure, Diagnostic, Severity};
use ysa_syntax as syntax;

use super::instantiate::comptime_value_to_expr_syntax;
use super::model::{ComptimeCollectionCtx, ComptimeValue, ComptimeVm};
use super::type_syntax::type_syntax_from_semantic_type;
use super::{
    display_comptime_value, lower_comptime_callee, lower_comptime_expr, resolve_comptime_proc,
    scope_frame, vm_effects_to_requests,
};
use crate::typecheck::syntax_expr_span;
use crate::{ContainerId, DeclId, EvaluatedConst, RegistrationRequest, Span, Type};

/// Evaluates `item`'s initializer in `container_id` and registers the constant
/// with the value as its initializer, or with no syntax when evaluation failed
/// and a located diagnostic says why.
pub(super) fn collect_comptime_const(
    item: &syntax::ConstSyntax,
    decl_id: DeclId,
    container_id: ContainerId,
    ctx: &mut ComptimeCollectionCtx<'_, '_>,
) {
    let syntax = evaluate_initializer(item, container_id, ctx).map(|value| syntax::ConstSyntax {
        value,
        ..item.clone()
    });
    ctx.requests
        .push(RegistrationRequest::EvaluatedConst(EvaluatedConst {
            decl_id,
            syntax,
        }));
}

fn evaluate_initializer(
    item: &syntax::ConstSyntax,
    container_id: ContainerId,
    ctx: &mut ComptimeCollectionCtx<'_, '_>,
) -> Option<syntax::ExprSyntax> {
    let span = syntax_expr_span(&item.value);
    let failure =
        |reason| Diagnostic::comptime_const_not_evaluated(item.name.as_str(), reason, span);
    let Some(expr) = lower_comptime_expr(&item.value) else {
        ctx.diagnostics
            .push(failure(ComptimeConstFailure::UnsupportedExpression));
        return None;
    };
    let reported = ctx.diagnostics.len();
    let mut effects = Vec::new();
    let result = {
        let mut vm = ComptimeVm::new(
            ctx.module_envs,
            &ctx.current_declared.module_key,
            ctx.seen_instantiations,
            ctx.next_decl_id,
            ctx.next_container_id,
            ctx.diagnostics,
        );
        let mut frame = scope_frame(&ctx.current_declared.module_key, container_id, span);
        vm.eval_expr(&expr, &mut frame, &mut effects)
    };
    ctx.requests.extend(vm_effects_to_requests(effects));
    let Ok(value) = result else {
        // The evaluation's own located diagnostics already explain a failure.
        if !ctx.diagnostics[reported..]
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
        {
            ctx.diagnostics.push(failure(ComptimeConstFailure::Failed));
        }
        return None;
    };
    let syntax = match &value {
        ComptimeValue::StructValue(fields) => {
            let Some(ty) = struct_type_syntax(item, container_id, ctx) else {
                ctx.diagnostics
                    .push(failure(ComptimeConstFailure::UntypedStruct));
                return None;
            };
            struct_value_syntax(ty, fields, span)
        }
        value => comptime_value_to_expr_syntax(value, span),
    };
    if syntax.is_none() {
        ctx.diagnostics.push(failure(ComptimeConstFailure::Value(
            display_comptime_value(&value),
        )));
    }
    syntax
}

/// The struct type of a constant whose value is a struct: its declared type,
/// or the return type of the `comptime proc` its initializer calls.
fn struct_type_syntax(
    item: &syntax::ConstSyntax,
    container_id: ContainerId,
    ctx: &ComptimeCollectionCtx<'_, '_>,
) -> Option<syntax::TypeSyntax> {
    if let Some(ty) = &item.ty {
        return Some(ty.clone());
    }
    let syntax::ExprSyntax::Call(callee, _, span) = &item.value else {
        return None;
    };
    let target = resolve_comptime_proc(
        ctx.module_envs,
        &ctx.current_declared.module_key,
        container_id,
        &lower_comptime_callee(callee)?,
    )?;
    let return_type = &target.proc_head.return_type;
    matches!(return_type, Type::Aggregate(_))
        .then(|| type_syntax_from_semantic_type(return_type, *span))
        .flatten()
}

fn struct_value_syntax(
    ty: syntax::TypeSyntax,
    fields: &[(String, ComptimeValue)],
    span: Span,
) -> Option<syntax::ExprSyntax> {
    let fields = fields
        .iter()
        .map(|(name, value)| {
            Some(syntax::StructValueFieldSyntax {
                name: name.clone(),
                name_span: span,
                value: comptime_value_to_expr_syntax(value, span)?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(syntax::ExprSyntax::StructValue(ty, fields, span))
}
