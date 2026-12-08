use super::{
    ComptimeExprIr, ComptimeFrame, ComptimeLoopSourceIr, ComptimeStmtIr, ComptimeTypeIr,
    ComptimeValue, ComptimeVm, Diagnostic, Span, VmEffect, VmExit, VmResult,
    display_comptime_value,
};
use std::fmt::Write;
use ysa_diagnostics::SourceLocation;
use ysa_diagnostics::assertion::{
    ASSERT_CAPTURE_LIMIT, ASSERT_TRACE_LIMIT, ASSERT_VALUE_DEPTH, ASSERT_VALUE_ELEMENTS,
    write_assertion_string,
};

pub(super) fn capture_span(expr: &ComptimeExprIr) -> Option<Span> {
    match expr {
        ComptimeExprIr::Name(_, span)
        | ComptimeExprIr::Field { span, .. }
        | ComptimeExprIr::Call { span, .. }
        | ComptimeExprIr::BuiltinCall { span, .. } => Some(*span),
        _ => None,
    }
}

fn collect_captures(
    expr: &ComptimeExprIr,
    captures: &mut Vec<(Span, Option<ComptimeValue>)>,
) -> Result<(), Span> {
    match expr {
        ComptimeExprIr::Field { base, .. }
        | ComptimeExprIr::Neg(base, _)
        | ComptimeExprIr::Not(base)
        | ComptimeExprIr::OptionSome(base, _)
        | ComptimeExprIr::Try(base, _) => collect_captures(base, captures)?,
        ComptimeExprIr::Compare(lhs, _, rhs, _)
        | ComptimeExprIr::Binary(lhs, _, rhs, _)
        | ComptimeExprIr::OrElse(lhs, rhs, _)
        | ComptimeExprIr::Logical(lhs, _, rhs, _) => {
            collect_captures(lhs, captures)?;
            collect_captures(rhs, captures)?;
        }
        ComptimeExprIr::Array(values, _)
        | ComptimeExprIr::Call { args: values, .. }
        | ComptimeExprIr::BuiltinCall { args: values, .. } => {
            for value in values {
                collect_captures(value, captures)?;
            }
        }
        ComptimeExprIr::StructValue(_, fields, _) => {
            for (_, value) in fields {
                collect_captures(value, captures)?;
            }
        }
        ComptimeExprIr::Variant { owner, payload, .. } => {
            collect_captures(owner, captures)?;
            if let Some(value) = payload {
                collect_captures(value, captures)?;
            }
        }
        ComptimeExprIr::Catch { value, block, .. } => {
            collect_captures(value, captures)?;
            collect_block_captures(block, captures)?;
        }
        ComptimeExprIr::Type(ty) => collect_type_captures(ty, captures)?,
        ComptimeExprIr::Assert { .. }
        | ComptimeExprIr::StructType { .. }
        | ComptimeExprIr::Int(_)
        | ComptimeExprIr::Bool(_)
        | ComptimeExprIr::String(_)
        | ComptimeExprIr::OptionNone(_)
        | ComptimeExprIr::Name(..) => {}
    }
    if let Some(span) = capture_span(expr) {
        if captures.len() == ASSERT_CAPTURE_LIMIT {
            return Err(span);
        }
        captures.push((span, None));
    }
    Ok(())
}

/// Collects the arguments of type calls inside a type, such as the `u16` of
/// `[3]Pair(u16)`, which the VM evaluates as expressions.
fn collect_type_captures(
    ty: &ComptimeTypeIr,
    captures: &mut Vec<(Span, Option<ComptimeValue>)>,
) -> Result<(), Span> {
    match ty {
        ComptimeTypeIr::Call { args, .. } | ComptimeTypeIr::BuiltinCall { args, .. } => {
            for arg in args {
                collect_captures(arg, captures)?;
            }
        }
        ComptimeTypeIr::Slice { element, .. }
        | ComptimeTypeIr::UnknownArray { element, .. }
        | ComptimeTypeIr::FixedArray { element, .. }
        | ComptimeTypeIr::Option(element)
        | ComptimeTypeIr::Pointer {
            pointee: element, ..
        } => collect_type_captures(element, captures)?,
        ComptimeTypeIr::ErrorUnion(error, payload) => {
            collect_type_captures(error, captures)?;
            collect_type_captures(payload, captures)?;
        }
        ComptimeTypeIr::Proc {
            params,
            return_type,
        } => {
            for (_, param) in params {
                collect_type_captures(param, captures)?;
            }
            collect_type_captures(return_type, captures)?;
        }
        ComptimeTypeIr::Resolved(_) | ComptimeTypeIr::Named(_) => {}
    }
    Ok(())
}

fn collect_block_captures(
    block: &[ComptimeStmtIr],
    captures: &mut Vec<(Span, Option<ComptimeValue>)>,
) -> Result<(), Span> {
    for statement in block {
        match statement {
            ComptimeStmtIr::Assign { value, .. }
            | ComptimeStmtIr::Bind { value, .. }
            | ComptimeStmtIr::Expr(value) => collect_captures(value, captures)?,
            ComptimeStmtIr::Give(value) | ComptimeStmtIr::Return(value) => {
                if let Some(value) = value {
                    collect_captures(value, captures)?;
                }
            }
            ComptimeStmtIr::Defer { block, .. } => collect_block_captures(block, captures)?,
            ComptimeStmtIr::Loop(statement) => {
                match &statement.source {
                    ComptimeLoopSourceIr::While(expr) | ComptimeLoopSourceIr::Values(expr) => {
                        collect_captures(expr, captures)?;
                    }
                    ComptimeLoopSourceIr::Range { start, end, .. } => {
                        collect_captures(start, captures)?;
                        collect_captures(end, captures)?;
                    }
                }
                collect_block_captures(&statement.body, captures)?;
            }
            ComptimeStmtIr::Break { .. } | ComptimeStmtIr::Continue { .. } => {}
            ComptimeStmtIr::Match { value, arms, .. } => {
                collect_captures(value, captures)?;
                for arm in arms {
                    if let Some((guard, _)) = &arm.guard {
                        collect_captures(guard, captures)?;
                    }
                    collect_block_captures(&arm.block, captures)?;
                }
            }
        }
    }
    Ok(())
}

impl ComptimeVm<'_, '_> {
    pub(super) fn eval_assertion(
        &mut self,
        condition: &ComptimeExprIr,
        condition_span: Span,
        message: Option<&ComptimeExprIr>,
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let mut captures = Vec::new();
        if let Err(span) = collect_captures(condition, &mut captures) {
            self.diagnostics.push(
                Diagnostic::invalid_builtin_use(
                    "assert",
                    "exceeds 64 captured expressions; split the condition",
                    Some(span),
                )
                .with_source_path(frame.scope_module.display()),
            );
            return Err(VmExit::Abort);
        }
        let instantiations = self.seen_instantiations.clone();
        let next_decl_id = *self.next_decl_id;
        let next_container_id = *self.next_container_id;
        let effect_count = effects.len();
        let previous = self.assertion_captures.replace(captures);
        let previous_generation = std::mem::replace(&mut self.generated_declaration, false);
        let result = self.eval_expr(condition, frame, effects);
        let generated_declaration = self.generated_declaration;
        self.generated_declaration |= previous_generation;
        let captures = self.assertion_captures.take();
        self.assertion_captures = previous;
        if generated_declaration {
            *self.seen_instantiations = instantiations;
            *self.next_decl_id = next_decl_id;
            *self.next_container_id = next_container_id;
            effects.truncate(effect_count);
            if !matches!(result, Err(VmExit::Abort)) {
                self.diagnostics.push(
                    Diagnostic::invalid_builtin_use(
                        "assert",
                        "condition generates a declaration; create it before the assertion",
                        Some(condition_span),
                    )
                    .with_source_path(frame.scope_module.display()),
                );
            }
            return Err(VmExit::Abort);
        }
        let Some(captures) = captures else {
            self.diagnostics.push(
                Diagnostic::compile_error("assertion capture state is missing", Some(span))
                    .with_source_path(frame.scope_module.display()),
            );
            return Err(VmExit::Abort);
        };
        let value = result?;
        let message = match message {
            Some(message) => {
                let ComptimeValue::String(message) = self.eval_expr(message, frame, effects)?
                else {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_expectation_mismatch(
                            "@assert",
                            "a compile-time string message",
                            Some(span),
                        ));
                    return Err(VmExit::Abort);
                };
                Some(message)
            }
            None => None,
        };
        match value {
            ComptimeValue::Bool(true) => Ok(ComptimeValue::Unit),
            ComptimeValue::Bool(false) => {
                let report = match self.assertion_report(
                    condition_span,
                    message.as_deref(),
                    span,
                    frame,
                    &captures,
                ) {
                    Ok(report) => report,
                    Err(reason) => format!("cannot report compile-time assertion: {reason}"),
                };
                self.diagnostics.push(
                    Diagnostic::compile_error(report, Some(span))
                        .with_source_path(frame.scope_module.display()),
                );
                Err(VmExit::Abort)
            }
            _ => {
                self.diagnostics
                    .push(Diagnostic::builtin_argument_expectation_mismatch(
                        "@assert",
                        "a boolean condition",
                        Some(span),
                    ));
                Err(VmExit::Abort)
            }
        }
    }

    fn assertion_report(
        &self,
        condition_span: Span,
        message: Option<&str>,
        span: Span,
        frame: &ComptimeFrame,
        captures: &[(Span, Option<ComptimeValue>)],
    ) -> Result<String, &'static str> {
        let source = self
            .module_envs
            .get(&frame.scope_module)
            .ok_or("assertion module has no source")?
            .source;
        let text = excerpt(source, condition_span)?;
        let mut report = format!(
            "assertion failed in {}\n  {text}\n",
            frame.proc_head.canonical_path.mangle()
        );
        if let Some(message) = message {
            let _ = writeln!(report, "  message: {message}");
        }
        for (span, value) in captures {
            let name = excerpt(source, *span)?;
            let location = source_location(source, *span)?;
            let value = value.as_ref().map_or_else(
                || "<not evaluated>".to_owned(),
                |value| format_capture(value, 0),
            );
            if value == name {
                // A type name such as `u32` reads as itself.
                continue;
            }
            let _ = writeln!(
                report,
                "  {name} = {value} (at {}:{})",
                location.line, location.column
            );
        }
        let location = source_location(source, span)?;
        let _ = writeln!(
            report,
            "  stack:\n    {} at {}:{}:{}",
            frame.proc_head.canonical_path.mangle(),
            frame.scope_module.display(),
            location.line,
            location.column
        );
        for (name, path, span) in self
            .assertion_stack
            .iter()
            .rev()
            .take(ASSERT_TRACE_LIMIT - 1)
        {
            let source = self
                .module_envs
                .get(path)
                .ok_or("call-site module has no source")?
                .source;
            let location = source_location(source, *span)?;
            let _ = writeln!(
                report,
                "    called {name} from {}:{}:{}",
                path.display(),
                location.line,
                location.column
            );
        }
        if self.assertion_stack.len() >= ASSERT_TRACE_LIMIT {
            report.push_str("    <trace truncated after 32 frames>\n");
        }
        Ok(report)
    }
}

fn excerpt(source: &str, span: Span) -> Result<&str, &'static str> {
    source
        .get(span.start..span.end)
        .ok_or("expression span lies outside its original source")
}

fn source_location(source: &str, span: Span) -> Result<SourceLocation, &'static str> {
    let prefix = source
        .get(..span.start)
        .ok_or("location lies outside its original source")?;
    Ok(SourceLocation::after_prefix(prefix))
}

fn format_capture(value: &ComptimeValue, depth: usize) -> String {
    if depth == ASSERT_VALUE_DEPTH {
        return "<depth limit>".to_owned();
    }
    match value {
        ComptimeValue::String(value) => {
            let mut result = String::new();
            write_assertion_string(&mut result, value);
            result
        }
        ComptimeValue::Array(values) => {
            let mut result = String::from("[");
            for (index, value) in values.iter().take(ASSERT_VALUE_ELEMENTS).enumerate() {
                if index != 0 {
                    result.push_str(", ");
                }
                result.push_str(&format_capture(value, depth + 1));
            }
            if values.len() > ASSERT_VALUE_ELEMENTS {
                result.push_str(", <truncated>");
            }
            result.push(']');
            result
        }
        ComptimeValue::StructValue(fields) => {
            let mut result = String::from("{ ");
            for (index, (name, value)) in fields.iter().take(ASSERT_VALUE_ELEMENTS).enumerate() {
                if index != 0 {
                    result.push_str(", ");
                }
                let _ = write!(result, "{name}: {}", format_capture(value, depth + 1));
            }
            if fields.len() > ASSERT_VALUE_ELEMENTS {
                result.push_str(", <truncated>");
            }
            result.push_str(" }");
            result
        }
        ComptimeValue::OptionSome(value) => format!("Some({})", format_capture(value, depth + 1)),
        ComptimeValue::ErrorUnion {
            is_error: false,
            value,
            ..
        } => format!("ok({})", format_capture(value, depth + 1)),
        ComptimeValue::ErrorUnion {
            is_error: true,
            value,
            ..
        } => format!("error({})", format_capture(value, depth + 1)),
        ComptimeValue::Variant {
            name,
            payload: Some(value),
            ..
        } => format!(".{name}{{{}}}", format_capture(value, depth + 1)),
        _ => display_comptime_value(value),
    }
}
