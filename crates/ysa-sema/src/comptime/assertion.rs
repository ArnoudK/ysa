use super::{
    ComptimeExprIr, ComptimeFrame, ComptimeValue, ComptimeVm, Diagnostic, Span, VmEffect,
    display_comptime_value,
};
use std::fmt::Write;
use ysa_diagnostics::assertion::{
    ASSERT_TRACE_LIMIT, ASSERT_VALUE_DEPTH, ASSERT_VALUE_ELEMENTS, write_assertion_string,
};

pub(super) fn capture_label(expr: &ComptimeExprIr) -> Option<String> {
    match expr {
        ComptimeExprIr::Name(name) => Some(name.clone()),
        ComptimeExprIr::Field(base, field, _) => Some(format!("{}.{field}", capture_label(base)?)),
        ComptimeExprIr::Call { callee, .. } => Some(format!("{}(...)", callee.join("."))),
        _ => None,
    }
}

impl ComptimeVm<'_, '_> {
    pub(super) fn eval_assertion(
        &mut self,
        condition: &ComptimeExprIr,
        text: &str,
        message: Option<&ComptimeExprIr>,
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        let previous = self.assertion_captures.replace(Vec::new());
        let result = self.eval_expr(condition, frame, effects);
        let captures = self.assertion_captures.take();
        self.assertion_captures = previous;
        let Some(captures) = captures else {
            self.diagnostics.push(
                Diagnostic::compile_error("assertion capture state is missing", Some(span))
                    .with_source_path(frame.scope_module.display()),
            );
            return None;
        };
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
                    return None;
                };
                Some(message)
            }
            None => None,
        };
        match result? {
            ComptimeValue::Bool(true) => Some(ComptimeValue::Unit),
            ComptimeValue::Bool(false) => {
                let mut report = format!(
                    "assertion failed in {}\n  {text}\n",
                    frame.proc_head.canonical_path.mangle()
                );
                if let Some(message) = message {
                    let _ = writeln!(report, "  message: {message}");
                }
                for (name, value) in captures {
                    let _ = writeln!(report, "  {name} = {}", format_capture(&value, 0));
                }
                report.push_str("  stack:\n");
                for (name, path, location) in
                    self.assertion_stack.iter().rev().take(ASSERT_TRACE_LIMIT)
                {
                    let _ = writeln!(
                        report,
                        "    {name} at {} (byte {})",
                        path.display(),
                        location.start
                    );
                }
                if self.assertion_stack.len() > ASSERT_TRACE_LIMIT {
                    report.push_str("    <trace truncated after 32 frames>\n");
                }
                self.diagnostics.push(
                    Diagnostic::compile_error(report, Some(span))
                        .with_source_path(frame.scope_module.display()),
                );
                None
            }
            _ => {
                self.diagnostics
                    .push(Diagnostic::builtin_argument_expectation_mismatch(
                        "@assert",
                        "a boolean condition",
                        Some(span),
                    ));
                None
            }
        }
    }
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
        ComptimeValue::ErrorOk(value) => format!("ok({})", format_capture(value, depth + 1)),
        ComptimeValue::ErrorErr(value) => format!("error({})", format_capture(value, depth + 1)),
        ComptimeValue::Variant {
            name,
            payload: Some(value),
            ..
        } => format!(".{name}{{{}}}", format_capture(value, depth + 1)),
        _ => display_comptime_value(value),
    }
}
