//! Call expression analysis and argument contextualization.
use super::expr::unknown_expr;
use super::{
    Analyzer, Expr, ExprAnalysisCtx, ExprKind, ParamMode, ProcHead, ScopeStack, Type, Value,
    allocator_kind_for_member, evaluate_builtin_call, find_called_proc_head, proc_value_type,
    resolve_direct_call,
};
use std::sync::Arc;
use ysa_diagnostics::Diagnostic;
use ysa_syntax as syntax;

impl Analyzer {
    pub(super) fn analyze_call_expr(
        &mut self,
        expr_id: super::ExprId,
        callee_syntax: &syntax::ExprSyntax,
        arg_syntaxes: &[syntax::ExprSyntax],
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        if let Some(expr) =
            self.analyze_option_some_call(expr_id, callee_syntax, arg_syntaxes, ctx, env)
        {
            return expr;
        }
        if let syntax::ExprSyntax::Field(base, member) = callee_syntax {
            if let Some(expr) =
                self.analyze_method_call(expr_id, base, member, arg_syntaxes, ctx, env)
            {
                return expr;
            }
            if let Some(expr) =
                self.analyze_container_member_call(expr_id, base, member, arg_syntaxes, ctx, env)
            {
                return expr;
            }
        }
        let callee = self.analyze_expr(callee_syntax, ctx, env);
        let called_proc = find_called_proc_head(
            &callee,
            ctx.heads,
            ctx.module_registry,
            ctx.local_module,
            ctx.local_module_id,
        )
        .map(|(proc, _)| proc);
        let mut args = self.analyze_call_arguments(&callee, arg_syntaxes, called_proc, ctx, env);
        self.contextualize_call_arguments(expr_id, &callee, &mut args, called_proc);
        self.finish_call_expr(expr_id, callee, args, ctx)
    }

    pub(super) fn analyze_option_some_call(
        &mut self,
        expr_id: super::ExprId,
        callee: &syntax::ExprSyntax,
        args: &[syntax::ExprSyntax],
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Option<Expr> {
        let syntax::ExprSyntax::Name(name) = callee else {
            return None;
        };
        if name.name != "Some"
            || env.get("Some").is_some()
            || ctx
                .decl_table
                .resolve_in_scope(ctx.lexical_container_id, "Some")
                .is_some()
        {
            return None;
        }
        if args.len() != 1 {
            self.diagnostics
                .push(Diagnostic::option_some_argument_count_mismatch(
                    args.len(),
                    Some(name.span),
                ));
            return Some(unknown_expr(expr_id, name.span));
        }
        let value = self.analyze_expr(&args[0], ctx, env);
        let const_value = value
            .const_value
            .as_ref()
            .map(|value| Value::OptionSome(Box::new(value.clone())));
        Some(Expr {
            expr_id,
            span: name.span,
            kind: ExprKind::OptionSome(Box::new(value.clone())),
            ty: Type::Option(Arc::new(value.ty.clone())),
            const_value,
            resolved_to: None,
        })
    }

    pub(super) fn analyze_call_arguments(
        &mut self,
        callee: &Expr,
        syntaxes: &[syntax::ExprSyntax],
        proc: Option<&ProcHead>,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Vec<Expr> {
        syntaxes
            .iter()
            .enumerate()
            .map(|(index, syntax)| {
                self.analyze_call_argument(callee, syntax, index, proc, ctx, env)
            })
            .collect()
    }

    pub(super) fn analyze_call_argument(
        &mut self,
        callee: &Expr,
        syntax: &syntax::ExprSyntax,
        index: usize,
        proc: Option<&ProcHead>,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let builtin_type_arg = (index == 2
            && matches!(callee.kind, ExprKind::Builtin(syntax::BuiltinKind::Extern)))
            || (index == 0
                && matches!(
                    callee.kind,
                    ExprKind::Builtin(
                        syntax::BuiltinKind::IntCast
                            | syntax::BuiltinKind::Truncate
                            | syntax::BuiltinKind::PtrCast
                            | syntax::BuiltinKind::Null
                            | syntax::BuiltinKind::AtomicInit
                            | syntax::BuiltinKind::SizeOf
                            | syntax::BuiltinKind::TypeTrace
                            | syntax::BuiltinKind::AlignOf
                    )
                ));
        let proc_type_arg = matches!(
            proc.and_then(|proc| proc.params.get(index)),
            Some(param) if param.mode == ParamMode::Comptime && param.binding.ty == Type::Type
        );
        if (builtin_type_arg || proc_type_arg)
            && let Some(expr) = self.analyze_type_argument_expr(
                syntax,
                ctx.current_container_id,
                ctx.heads,
                ctx.decl_table,
                ctx.local_module,
                ctx.module_registry,
            )
        {
            return expr;
        }
        if index == 0
            && matches!(
                callee.kind,
                ExprKind::Builtin(syntax::BuiltinKind::CreateAlloc)
            )
            && let syntax::ExprSyntax::InferredMember(member) = syntax
            && let Some(allocator) = allocator_kind_for_member(&member.name)
        {
            let expr_id = self.alloc_expr_id();
            return self.finish_expr(Expr {
                expr_id,
                span: member.span,
                kind: ExprKind::InferredMember(member.name.clone()),
                ty: Type::Allocator,
                const_value: Some(Value::Allocator(allocator)),
                resolved_to: None,
            });
        }
        self.analyze_expr(syntax, ctx, env)
    }

    pub(super) fn contextualize_call_arguments(
        &mut self,
        expr_id: super::ExprId,
        callee: &Expr,
        args: &mut [Expr],
        proc: Option<&ProcHead>,
    ) {
        if let Some(proc) = proc {
            for (arg, param) in args.iter_mut().zip(&proc.params) {
                let expr = std::mem::replace(arg, unknown_expr(expr_id, arg.span));
                *arg = self.contextualize_expr_type(expr, &param.binding.ty);
            }
        } else if let Some(Type::Proc { params, .. }) = proc_value_type(callee) {
            if let Some(Value::ExternProc {
                gc_mode,
                callback_bindings,
                ..
            }) = callee.const_value.as_ref()
            {
                self.diagnose_capturing_c_callbacks(args, params);
                super::ffi_boundaries::diagnose_callback_call(
                    args,
                    params,
                    callback_bindings,
                    *gc_mode,
                    &mut self.diagnostics,
                );
            }
            for (arg, param) in args.iter_mut().zip(params.iter()) {
                let expr = std::mem::replace(arg, unknown_expr(expr_id, arg.span));
                *arg = self.contextualize_expr_type(expr, &param.ty);
            }
        }
    }

    pub(super) fn finish_call_expr(
        &mut self,
        expr_id: super::ExprId,
        callee: Expr,
        args: Vec<Expr>,
        ctx: &ExprAnalysisCtx<'_>,
    ) -> Expr {
        if matches!(
            callee.kind,
            ExprKind::Builtin(syntax::BuiltinKind::Protocol)
        ) {
            return self.finish_protocol_object(expr_id, callee, args, ctx);
        }
        let (ty, const_value, resolved_to) =
            evaluate_builtin_call(&callee, &args, ctx, &mut self.diagnostics);
        if ty == Type::Unknown && const_value.is_none() {
            if let Some(resolved) = resolve_direct_call(&callee, &args, ctx, &mut self.diagnostics)
            {
                if let Some(specialization) = resolved.specialization_use {
                    self.specialization_uses.push(specialization);
                }
                return Expr {
                    expr_id,
                    span: callee.span,
                    kind: ExprKind::Call(Box::new(callee), args),
                    ty: resolved.ty,
                    const_value: resolved.const_value,
                    resolved_to: resolved.resolved_to,
                };
            }
            let proc_return_type = proc_value_type(&callee).and_then(|ty| match ty {
                Type::Proc { return_type, .. } => Some(return_type.as_ref().clone()),
                _ => None,
            });
            if let Some(return_type) = proc_return_type {
                return Expr {
                    expr_id,
                    span: callee.span,
                    kind: ExprKind::Call(Box::new(callee), args),
                    ty: return_type,
                    const_value,
                    resolved_to,
                };
            }
        }
        Expr {
            expr_id,
            span: callee.span,
            kind: ExprKind::Call(Box::new(callee), args),
            ty,
            const_value,
            resolved_to,
        }
    }
}
