use super::{VmExit, VmResult};
use crate::comptime::{
    ComptimeExprIr, ComptimeFrame, ComptimeValue, ComptimeVm, Diagnostic, LinkDirective,
    LinkDirectiveKind, Span, Type, VmEffect, lower_comptime_expr, syntax, syntax_expr_span,
};

impl ComptimeVm<'_, '_> {
    pub(in crate::comptime) fn collect_link_directives(
        &mut self,
        expr: &syntax::ExprSyntax,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Vec<LinkDirective>> {
        let syntax::ExprSyntax::Call(callee, args, _) = expr else {
            return None;
        };
        let syntax::ExprSyntax::Builtin(name) = callee.as_ref() else {
            return None;
        };
        if name.kind != syntax::BuiltinKind::Link {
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

        match self.eval_expr(&link_expr, frame, effects).ok()? {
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
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        match builtin {
            "intCast" | "truncate" => self.eval_integer_cast(builtin, args, span, frame, effects),
            "splat" => self.eval_splat(args, span, frame, effects),
            "tagRepr" => self.eval_tag_repr(args, span, frame, effects),
            "sizeOf" | "alignOf" => self.eval_layout_builtin(builtin, args, span, frame, effects),
            "compileError" => {
                let message =
                    self.eval_string_argument("@compileError", args, span, frame, effects)?;
                self.diagnostics
                    .push(Diagnostic::compile_error(message, Some(span)));
                Err(VmExit::Abort)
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
                            return Err(VmExit::Abort);
                        }
                    }
                }
                Ok(ComptimeValue::LinkSet(links))
            }
            _ => {
                self.diagnostics
                    .push(Diagnostic::unknown_comptime_builtin(builtin, Some(span)));
                Err(VmExit::Abort)
            }
        }
    }

    fn eval_tag_repr(
        &mut self,
        args: &[ComptimeExprIr],
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let [arg] = args else {
            self.diagnostics
                .push(Diagnostic::builtin_argument_count_mismatch(
                    "@tagRepr",
                    "exactly one type argument",
                    Some(span),
                ));
            return Err(VmExit::Abort);
        };
        let ComptimeValue::Type(ty) = self.eval_expr(arg, frame, effects)? else {
            self.diagnostics
                .push(Diagnostic::builtin_argument_expectation_mismatch(
                    "@tagRepr",
                    "a type as its only argument",
                    Some(span),
                ));
            return Err(VmExit::Abort);
        };
        let kind = match &ty {
            Type::Aggregate(aggregate) => Some(self.aggregate_definition(aggregate, frame)?.kind),
            _ => None,
        };
        match crate::model::decl::tag_repr_type(&ty, kind) {
            Ok(repr) => Ok(ComptimeValue::Type(repr)),
            Err(message) => {
                self.diagnostics.push(
                    Diagnostic::invalid_builtin_use("tagRepr", message, Some(span))
                        .with_source_path(frame.scope_module.display()),
                );
                Err(VmExit::Abort)
            }
        }
    }

    fn eval_splat(
        &mut self,
        args: &[ComptimeExprIr],
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let [array, value] = args else {
            self.diagnostics
                .push(Diagnostic::builtin_argument_count_mismatch(
                    "@splat",
                    "a fixed-array type and an element value",
                    Some(span),
                ));
            return Err(VmExit::Abort);
        };
        let ComptimeValue::Type(Type::FixedArray { len, element }) =
            self.eval_expr(array, frame, effects)?
        else {
            self.diagnostics
                .push(Diagnostic::builtin_argument_expectation_mismatch(
                    "@splat",
                    "a fixed-array type as its first argument",
                    Some(span),
                ));
            return Err(VmExit::Abort);
        };
        let value = self.eval_expr(value, frame, effects)?;
        let value = self.contextualize_comptime_value(value, &element, frame, effects)?;
        let mut values = Vec::new();
        let allocation = usize::try_from(len)
            .ok()
            .and_then(|len| values.try_reserve_exact(len).ok().map(|()| len));
        let Some(len) = allocation else {
            self.diagnostics.push(Diagnostic::compile_error(
                "array splat exceeds compile-time memory capacity",
                Some(span),
            ));
            return Err(VmExit::Abort);
        };
        values.resize(len, value);
        Ok(ComptimeValue::Array(values))
    }

    fn eval_link_builtin(
        &mut self,
        builtin: &str,
        kind: LinkDirectiveKind,
        args: &[ComptimeExprIr],
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let name = self.eval_string_argument(builtin, args, span, frame, effects)?;
        Ok(ComptimeValue::Link(LinkDirective {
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
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<String> {
        let [arg] = args else {
            self.diagnostics
                .push(Diagnostic::builtin_argument_count_mismatch(
                    builtin,
                    "one string argument",
                    Some(span),
                ));
            return Err(VmExit::Abort);
        };
        match self.eval_expr(arg, frame, effects)? {
            ComptimeValue::String(value) | ComptimeValue::Enum(value) => Ok(value),
            _ => {
                self.diagnostics
                    .push(Diagnostic::builtin_argument_expectation_mismatch(
                        builtin,
                        "a string argument",
                        Some(span),
                    ));
                Err(VmExit::Abort)
            }
        }
    }
}
