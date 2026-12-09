use crate::{LinkDirectiveKind, Value, comptime::model::ComptimeValue};

pub(super) fn display_comptime_value(value: &ComptimeValue) -> String {
    match value {
        ComptimeValue::Unit => "void".to_string(),
        ComptimeValue::Type(ty) => ty.display(),
        ComptimeValue::Enum(value) => format!(".{value}"),
        ComptimeValue::Link(link) => match link.kind {
            LinkDirectiveKind::SystemLibrary => format!("@systemLibrary({:?})", link.name),
            LinkDirectiveKind::JsModule => format!("@jsModule({:?})", link.name),
            LinkDirectiveKind::ObjectFile => format!("@objectFile({:?})", link.name),
            LinkDirectiveKind::LibraryFile => format!("@libraryFile({:?})", link.name),
        },
        ComptimeValue::LinkSet(links) => format!("<link-set:{}>", links.len()),
        ComptimeValue::Int { value, ty } => crate::integer::magnitude(ty, *value).map_or_else(
            |_| "<invalid integer>".to_string(),
            |value| value.to_string(),
        ),
        ComptimeValue::Bool(value) => value.to_string(),
        ComptimeValue::String(value) => format!("{value:?}"),
        ComptimeValue::Array(values) => format!("<array:{}>", values.len()),
        ComptimeValue::StructValue(fields) => {
            let fields = fields
                .iter()
                .map(|(name, value)| format!("{name}: {}", display_comptime_value(value)))
                .collect::<Vec<_>>();
            format!(".{{{}}}", fields.join(", "))
        }
        ComptimeValue::OptionNone => "None".to_string(),
        ComptimeValue::OptionSome(value) => format!("Some({})", display_comptime_value(value)),
        ComptimeValue::ErrorUnion {
            is_error: false, ..
        } => ".ok(...)".to_string(),
        ComptimeValue::ErrorUnion { is_error: true, .. } => ".err(...)".to_string(),
        ComptimeValue::Variant { name, .. } => format!(".{name}"),
        ComptimeValue::StructLiteral { span, .. } => format!("<anonymous-struct@{}>", span.start),
    }
}

pub(super) fn comptime_value_from_semantic_value(value: &Value) -> Option<ComptimeValue> {
    match value {
        Value::Int(value) => Some(ComptimeValue::integer(*value)),
        Value::Bool(value) => Some(ComptimeValue::Bool(*value)),
        Value::String(value) => Some(ComptimeValue::String(value.clone())),
        Value::Variant { tag, name, payload } => Some(ComptimeValue::Variant {
            tag: tag.clone(),
            name: name.clone(),
            payload: match payload.as_deref() {
                Some(payload) => Some(Box::new(comptime_value_from_semantic_value(payload)?)),
                None => None,
            },
        }),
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
        | Value::RecursionContract(_)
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
        ComptimeValue::ErrorUnion {
            is_error: false, ..
        } => Some("ok"),
        ComptimeValue::ErrorUnion { is_error: true, .. } => Some("err"),
        ComptimeValue::Enum(value) => Some(value.as_str()),
        ComptimeValue::Variant { name, .. } => Some(name.as_str()),
        _ => None,
    }
}
