use crate::{LinkDirectiveKind, Value, comptime::model::ComptimeValue};

pub(super) fn display_comptime_value(value: &ComptimeValue) -> String {
    match value {
        ComptimeValue::Unit => "void".to_string(),
        ComptimeValue::Type(ty) => ty.display(),
        ComptimeValue::Allocator(allocator) => allocator.display().to_string(),
        ComptimeValue::Enum(value) => format!(".{value}"),
        ComptimeValue::Link(link) => match link.kind {
            LinkDirectiveKind::SystemLibrary => format!("@systemLibrary({:?})", link.name),
            LinkDirectiveKind::JsModule => format!("@jsModule({:?})", link.name),
            LinkDirectiveKind::ObjectFile => format!("@objectFile({:?})", link.name),
            LinkDirectiveKind::LibraryFile => format!("@libraryFile({:?})", link.name),
        },
        ComptimeValue::LinkSet(links) => format!("<link-set:{}>", links.len()),
        ComptimeValue::Int(value) => value.to_string(),
        ComptimeValue::Bool(value) => value.to_string(),
        ComptimeValue::String(value) => format!("{value:?}"),
        ComptimeValue::Array(values) => format!("<array:{}>", values.len()),
        ComptimeValue::StructValue(fields) => format!("<struct-value:{}>", fields.len()),
        ComptimeValue::OptionNone => "None".to_string(),
        ComptimeValue::OptionSome(_) => "Some(...)".to_string(),
        ComptimeValue::ErrorOk(_) => ".ok(...)".to_string(),
        ComptimeValue::ErrorErr(_) => ".err(...)".to_string(),
        ComptimeValue::Variant { name, .. } => format!(".{name}"),
        ComptimeValue::StructLiteral { span, .. } => format!("<anonymous-struct@{}>", span.start),
    }
}

pub(super) fn comptime_value_from_semantic_value(value: &Value) -> Option<ComptimeValue> {
    match value {
        Value::Int(value) => Some(ComptimeValue::Int(*value)),
        Value::Bool(value) => Some(ComptimeValue::Bool(*value)),
        Value::String(value) => Some(ComptimeValue::String(value.clone())),
        Value::Variant {
            type_name,
            name,
            payload,
        } => Some(ComptimeValue::Variant {
            type_name: Some(type_name.clone()),
            name: name.clone(),
            payload: match payload.as_deref() {
                Some(payload) => Some(Box::new(comptime_value_from_semantic_value(payload)?)),
                None => None,
            },
        }),
        Value::Allocator(value) => Some(ComptimeValue::Allocator(*value)),
        Value::Type(value) => Some(ComptimeValue::Type(value.clone())),
        Value::Struct(fields) => Some(ComptimeValue::StructValue(
            fields
                .iter()
                .map(|(name, value)| {
                    Some((name.clone(), comptime_value_from_semantic_value(value)?))
                })
                .collect::<Option<Vec<_>>>()?,
        )),
        Value::Array(values) => Some(ComptimeValue::Array(
            values
                .iter()
                .map(comptime_value_from_semantic_value)
                .collect::<Option<Vec<_>>>()?,
        )),
        Value::OptionNone => Some(ComptimeValue::OptionNone),
        Value::OptionSome(value) => Some(ComptimeValue::OptionSome(Box::new(
            comptime_value_from_semantic_value(value)?,
        ))),
        Value::Float(_)
        | Value::Abi(_)
        | Value::ExternGcMode(_)
        | Value::ExternCallbackBinding(_)
        | Value::MemoryOrder(_)
        | Value::Null(_)
        | Value::Builtin(_)
        | Value::ExternProc { .. }
        | Value::ProcRef { .. } => None,
    }
}

pub(super) fn comptime_tag_name(value: &ComptimeValue) -> Option<&str> {
    match value {
        ComptimeValue::ErrorOk(_) => Some("ok"),
        ComptimeValue::ErrorErr(_) => Some("err"),
        ComptimeValue::Enum(value) => Some(value.as_str()),
        ComptimeValue::Variant { name, .. } => Some(name.as_str()),
        _ => None,
    }
}
