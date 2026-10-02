use super::eval_operand;
use crate::{
    heap::RuntimeState,
    types::{RuntimeError, RuntimeErrorKind, RuntimeFrameId, RuntimePointer, RuntimeValue},
};
use std::fmt::Write;
use ysa_diagnostics::{
    SourceLocation, Span,
    assertion::{
        ASSERT_TRACE_LIMIT, ASSERT_VALUE_DEPTH, ASSERT_VALUE_ELEMENTS, write_assertion_string,
    },
};
use ysa_mir::{AssertionInfo, AssertionReport, MirModule, Operand};
use ysa_sema::Type;

pub(super) fn eval_assertion(
    module: &MirModule,
    condition: &Operand,
    info: &AssertionInfo,
    span: Span,
    frame: RuntimeFrameId,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let report_source = info.report.as_ref().ok_or_else(|| {
        RuntimeError::message(
            "assertion source metadata is unresolved",
            module.source_path.clone(),
            Some(span),
        )
    })?;
    match eval_operand(module, condition, frame, state)? {
        RuntimeValue::Bool(true) => return Ok(RuntimeValue::Unit),
        RuntimeValue::Bool(false) => {}
        _ => {
            return Err(RuntimeError::message(
                "assertion condition is not boolean",
                Some(report_source.source_path.clone()),
                Some(span),
            ));
        }
    }
    let mut report = format!(
        "{}:{}:{}: assertion failed in {}\n  {}\n",
        report_source.source_path,
        report_source.location.line,
        report_source.location.column,
        report_source.procedure,
        report_source.condition_text
    );
    if let Some(message) = &info.message {
        let _ = writeln!(report, "  message: {message}");
    }
    for (capture, source) in info.captures.iter().zip(&report_source.capture_sources) {
        let _ = write!(report, "  {}: {} = ", source.label, capture.ty.display());
        match eval_operand(module, &capture.snapshot, frame, state)? {
            RuntimeValue::Option(None) => report.push_str("<not evaluated>"),
            RuntimeValue::Option(Some(value)) => {
                format_value(&mut report, module, &capture.ty, &value, 0);
            }
            _ => {
                return Err(RuntimeError::message(
                    "assertion snapshot is not an option",
                    Some(report_source.source_path.clone()),
                    Some(capture.span),
                ));
            }
        }
        let _ = writeln!(
            report,
            " (at {}:{})",
            source.location.line, source.location.column
        );
    }
    write_stack(&mut report, module, state, report_source, span)?;
    Err(RuntimeError {
        kind: RuntimeErrorKind::Assertion(report),
        source_path: Some(report_source.source_path.clone()),
        span: Some(span),
    })
}

fn write_stack(
    report: &mut String,
    module: &MirModule,
    state: &RuntimeState,
    assertion: &AssertionReport,
    assertion_span: Span,
) -> Result<(), RuntimeError> {
    let invalid = |message| {
        RuntimeError::message(
            message,
            Some(assertion.source_path.clone()),
            Some(assertion_span),
        )
    };
    report.push_str("  stack:\n");
    for frame in state.frames().iter().rev().take(ASSERT_TRACE_LIMIT) {
        let function = module
            .function(frame.function)
            .ok_or_else(|| invalid("assertion stack function is missing".to_owned()))?;
        let source = function.source.as_ref().ok_or_else(|| {
            invalid(format!(
                "assertion stack source metadata is unresolved for `{}`",
                function.name,
            ))
        })?;
        let span = frame.current_span.ok_or_else(|| {
            invalid(format!(
                "assertion stack location is missing for `{}`",
                function.name
            ))
        })?;
        let prefix = source.text.get(..span.start).ok_or_else(|| {
            invalid(format!(
                "assertion stack location lies outside the source for `{}`",
                function.name
            ))
        })?;
        let location = SourceLocation::after_prefix(prefix);
        let _ = writeln!(
            report,
            "    {} at {}:{}:{}",
            function.name, source.path, location.line, location.column
        );
    }
    if state.frames().len() > ASSERT_TRACE_LIMIT {
        report.push_str("    <trace truncated after 32 frames>\n");
    }
    Ok(())
}

fn format_value(
    out: &mut String,
    module: &MirModule,
    ty: &Type,
    value: &RuntimeValue,
    depth: usize,
) {
    if depth == ASSERT_VALUE_DEPTH {
        out.push_str("<depth limit>");
        return;
    }
    match value {
        RuntimeValue::Int(value) => {
            if matches!(
                ty,
                Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::USize | Type::Flags { .. }
            ) {
                let _ = write!(out, "{}", value.cast_unsigned());
            } else {
                let _ = write!(out, "{value}");
            }
        }
        RuntimeValue::Bool(value) => {
            let _ = write!(out, "{value}");
        }
        RuntimeValue::F32(bits) => format_float(out, u64::from(*bits), 23, 8, 127, 6),
        RuntimeValue::F64(bits) => format_float(out, *bits, 52, 11, 1023, 13),
        RuntimeValue::String(value) => write_assertion_string(out, value),
        RuntimeValue::Option(value) => match (ty, value) {
            (_, None) => out.push_str("None"),
            (Type::Option(inner), Some(value)) => {
                out.push_str("Some(");
                format_value(out, module, inner, value, depth + 1);
                out.push(')');
            }
            _ => out.push_str("<invalid option>"),
        },
        RuntimeValue::Slice(slice) => {
            let _ = write!(out, "{{ length: {} }}", slice.len);
        }
        RuntimeValue::Struct(values) => format_aggregate(out, module, ty, values, depth),
        RuntimeValue::Pointer(pointer) => match pointer {
            RuntimePointer::TypeTrace(_) => out.push_str("<type visitor>"),
            RuntimePointer::Dangling => out.push_str("<dangling pointer>"),
            RuntimePointer::String { byte_index, .. } => {
                let _ = write!(out, "<string pointer, byte {byte_index}>");
            }
            RuntimePointer::Frame {
                frame,
                local,
                projections,
            } => {
                let _ = write!(
                    out,
                    "<frame {}:{}, local {}, {} projections>",
                    frame.index,
                    frame.generation,
                    local.0,
                    projections.len()
                );
            }
            RuntimePointer::Heap {
                allocation,
                element_index,
                projections,
            } => {
                let _ = write!(
                    out,
                    "<allocation {}, element {element_index}, {} projections>",
                    allocation.0,
                    projections.len()
                );
            }
        },
        RuntimeValue::Union { .. } => out.push_str("<union storage>"),
        RuntimeValue::Null => out.push_str("null"),
        RuntimeValue::Unit => out.push_str("void"),
        RuntimeValue::Allocator(kind) => {
            let _ = write!(out, "{kind:?}");
        }
        RuntimeValue::Gc => out.push_str("GC"),
        RuntimeValue::ProcRef(id) | RuntimeValue::Closure { function: id, .. } => {
            if let Some(function) = module.function(*id) {
                out.push_str(&function.name);
            }
        }
        RuntimeValue::ProtocolObject { .. } => out.push_str("<protocol object>"),
    }
}

fn format_float(
    out: &mut String,
    bits: u64,
    fraction_bits: u32,
    exponent_bits: u32,
    offset: i32,
    digits: usize,
) {
    if bits >> (fraction_bits + exponent_bits) != 0 {
        out.push('-');
    }
    let mask = (1_u64 << exponent_bits) - 1;
    let exponent = (bits >> fraction_bits) & mask;
    let fraction = bits & ((1_u64 << fraction_bits) - 1);
    if exponent == mask {
        out.push_str(if fraction == 0 { "inf" } else { "nan" });
        return;
    }
    let leading = u8::from(exponent != 0);
    let aligned = if fraction_bits == 23 {
        fraction << 1
    } else {
        fraction
    };
    let exponent = i32::from((exponent.max(1) & 2047) as u16) - offset;
    let _ = write!(out, "0x{leading}.{aligned:0digits$x}p{exponent}");
}

fn format_aggregate(
    out: &mut String,
    module: &MirModule,
    ty: &Type,
    values: &[RuntimeValue],
    depth: usize,
) {
    match ty {
        Type::Aggregate(aggregate) => {
            if let Some(shape) = module.structs.get_aggregate(aggregate) {
                if shape.kind == ysa_mir::MirAggregateKind::Tag {
                    let active = values.first().and_then(|value| match value {
                        RuntimeValue::Int(tag) => usize::try_from(*tag).ok()?.checked_add(1),
                        _ => None,
                    });
                    if let Some(index) = active
                        && let (Some(name), Some(ty), Some(value)) = (
                            shape.field_names.get(index),
                            shape.field_types.get(index),
                            values.get(index),
                        )
                    {
                        let _ = write!(out, "{{ tag: {}, {name}: ", index - 1);
                        format_value(out, module, ty, value, depth + 1);
                        out.push_str(" }");
                    } else {
                        out.push_str("<invalid tag>");
                    }
                    return;
                }
                out.push_str("{ ");
                for (index, ((name, ty), value)) in shape
                    .field_names
                    .iter()
                    .zip(&shape.field_types)
                    .zip(values)
                    .take(ASSERT_VALUE_ELEMENTS)
                    .enumerate()
                {
                    if index != 0 {
                        out.push_str(", ");
                    }
                    let _ = write!(out, "{name}: ");
                    format_value(out, module, ty, value, depth + 1);
                }
                if values.len() > ASSERT_VALUE_ELEMENTS {
                    out.push_str(", <truncated>");
                }
                out.push_str(" }");
                return;
            }
        }
        Type::ErrorUnion { error, payload } => {
            if let Some(RuntimeValue::Bool(ok)) = values.first() {
                let (label, ty, index) = if *ok {
                    ("ok(", payload, 2)
                } else {
                    ("error(", error, 1)
                };
                if let Some(value) = values.get(index) {
                    out.push_str(label);
                    format_value(out, module, ty, value, depth + 1);
                    out.push(')');
                    return;
                }
            }
        }
        Type::FixedArray { element, .. } => {
            out.push('[');
            for (i, value) in values.iter().take(ASSERT_VALUE_ELEMENTS).enumerate() {
                if i != 0 {
                    out.push_str(", ");
                }
                format_value(out, module, element, value, depth + 1);
            }
            if values.len() > ASSERT_VALUE_ELEMENTS {
                out.push_str(", <truncated>");
            }
            out.push(']');
            return;
        }
        _ => {}
    }
    out.push_str("<aggregate>");
}
