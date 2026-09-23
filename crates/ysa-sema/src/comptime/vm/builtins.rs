use crate::comptime::{
    ComptimeExprIr, ComptimeFrame, ComptimeValue, ComptimeVm, Diagnostic, LinkDirective,
    LinkDirectiveKind, Span, VmEffect, lower_comptime_expr, syntax, syntax_expr_span,
};

impl ComptimeVm<'_, '_> {
    pub(in crate::comptime) fn collect_link_directives(
        &mut self,
        expr: &syntax::ExprSyntax,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Vec<LinkDirective>> {
        let syntax::ExprSyntax::Call(callee, args, _) = expr else {
            return None;
        };
        let syntax::ExprSyntax::Builtin(name) = callee.as_ref() else {
            return None;
        };
        if name.name == "linkSystemLibrary" {
            self.diagnostics
                .push(Diagnostic::legacy_link_system_library_builtin(Some(
                    name.span,
                )));
            return None;
        }
        if name.name != "link" {
            return None;
        }
        if args.len() != 1 {
            self.diagnostics
                .push(Diagnostic::builtin_argument_expectation_mismatch(
                    "@link",
                    "a single comptime `Link` or `LinkSet` value",
                    Some(syntax_expr_span(expr)),
                ));
            return None;
        }

        let Some(link_expr) = lower_comptime_expr(&args[0]) else {
            self.diagnostics
                .push(Diagnostic::link_expects_comptime_expression(Some(
                    syntax_expr_span(&args[0]),
                )));
            return None;
        };

        match self.eval_expr(&link_expr, frame, effects)? {
            ComptimeValue::Link(link) => Some(vec![link]),
            ComptimeValue::LinkSet(links) => Some(links),
            _ => {
                self.diagnostics
                    .push(Diagnostic::link_result_type_mismatch(Some(
                        syntax_expr_span(&args[0]),
                    )));
                None
            }
        }
    }

    pub(super) fn eval_builtin_call(
        &mut self,
        builtin: &str,
        args: &[ComptimeExprIr],
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        match builtin {
            "compileError" => {
                let message =
                    self.eval_string_argument("@compileError", args, span, frame, effects)?;
                self.diagnostics
                    .push(Diagnostic::compile_error(message, Some(span)));
                None
            }
            "systemLibrary" => self.eval_link_builtin(
                "@systemLibrary",
                LinkDirectiveKind::SystemLibrary,
                args,
                span,
                frame,
                effects,
            ),
            "jsModule" => self.eval_link_builtin(
                "@jsModule",
                LinkDirectiveKind::JsModule,
                args,
                span,
                frame,
                effects,
            ),
            "objectFile" => self.eval_link_builtin(
                "@objectFile",
                LinkDirectiveKind::ObjectFile,
                args,
                span,
                frame,
                effects,
            ),
            "libraryFile" => self.eval_link_builtin(
                "@libraryFile",
                LinkDirectiveKind::LibraryFile,
                args,
                span,
                frame,
                effects,
            ),
            "linkSet" => {
                let mut links = Vec::new();
                for arg in args {
                    match self.eval_expr(arg, frame, effects)? {
                        ComptimeValue::Link(link) => links.push(link),
                        ComptimeValue::LinkSet(nested) => links.extend(nested),
                        _ => {
                            self.diagnostics.push(
                                Diagnostic::builtin_argument_expectation_mismatch(
                                    "@linkSet",
                                    "`Link` or `LinkSet` arguments",
                                    Some(span),
                                ),
                            );
                            return None;
                        }
                    }
                }
                Some(ComptimeValue::LinkSet(links))
            }
            _ => {
                self.diagnostics
                    .push(Diagnostic::unknown_comptime_builtin(builtin, Some(span)));
                None
            }
        }
    }

    fn eval_link_builtin(
        &mut self,
        builtin: &str,
        kind: LinkDirectiveKind,
        args: &[ComptimeExprIr],
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        let name = self.eval_string_argument(builtin, args, span, frame, effects)?;
        Some(ComptimeValue::Link(LinkDirective {
            span,
            kind,
            name,
            module_key: frame.scope_module.clone(),
        }))
    }

    fn eval_string_argument(
        &mut self,
        builtin: &str,
        args: &[ComptimeExprIr],
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<String> {
        let [arg] = args else {
            self.diagnostics
                .push(Diagnostic::builtin_argument_count_mismatch(
                    builtin,
                    "one string argument",
                    Some(span),
                ));
            return None;
        };
        match self.eval_expr(arg, frame, effects)? {
            ComptimeValue::String(value) | ComptimeValue::Enum(value) => Some(value),
            _ => {
                self.diagnostics
                    .push(Diagnostic::builtin_argument_expectation_mismatch(
                        builtin,
                        "a string argument",
                        Some(span),
                    ));
                None
            }
        }
    }
}
