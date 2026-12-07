//! Structural identity of evaluated compile-time arguments.

use super::ComptimeValue;
use crate::model::utils::{canonical_path_identity_key, identity_parts};
use crate::{CanonicalPath, Type, specialization_key_for_type};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum ComptimeArgKey {
    Unit,
    Type(String),
    Enum(String),
    Link(String),
    LinkSet(Vec<Self>),
    Integer(i128),
    Bool(bool),
    String(String),
    Array(Vec<Self>),
    Struct(Vec<(String, Self)>),
    None,
    Some(Box<Self>),
    ErrorUnion {
        ty: String,
        is_error: bool,
        value: Box<Self>,
    },
    Variant {
        tag: String,
        name: String,
        payload: Option<Box<Self>>,
    },
}

impl ComptimeArgKey {
    pub(super) fn from_value(value: &ComptimeValue) -> Option<Self> {
        Some(match value {
            ComptimeValue::Unit => Self::Unit,
            ComptimeValue::Type(ty) => Self::Type(specialization_key_for_type(ty)),
            ComptimeValue::Enum(name) => Self::Enum(name.clone()),
            ComptimeValue::Link(link) => Self::Link(identity_parts(
                "link",
                [
                    match link.kind {
                        crate::LinkDirectiveKind::SystemLibrary => "system",
                        crate::LinkDirectiveKind::JsModule => "js",
                        crate::LinkDirectiveKind::ObjectFile => "object",
                        crate::LinkDirectiveKind::LibraryFile => "library",
                    }
                    .into(),
                    link.name.clone(),
                    canonical_path_identity_key(&CanonicalPath::new(link.module_key.clone())),
                ],
            )),
            ComptimeValue::LinkSet(links) => Self::LinkSet(
                links
                    .iter()
                    .map(|link| Self::from_value(&ComptimeValue::Link(link.clone())))
                    .collect::<Option<_>>()?,
            ),
            ComptimeValue::Int { value, ty } => {
                Self::Integer(crate::integer::magnitude(ty, *value).ok()?)
            }
            ComptimeValue::Bool(value) => Self::Bool(*value),
            ComptimeValue::String(value) => Self::String(value.clone()),
            ComptimeValue::Array(values) => {
                Self::Array(values.iter().map(Self::from_value).collect::<Option<_>>()?)
            }
            ComptimeValue::StructValue(fields) => {
                let mut fields = fields
                    .iter()
                    .map(|(name, value)| Some((name.clone(), Self::from_value(value)?)))
                    .collect::<Option<Vec<_>>>()?;
                fields.sort_by(|left, right| left.0.cmp(&right.0));
                Self::Struct(fields)
            }
            ComptimeValue::OptionNone => Self::None,
            ComptimeValue::OptionSome(value) => Self::Some(Box::new(Self::from_value(value)?)),
            ComptimeValue::ErrorUnion {
                ty,
                is_error,
                value,
            } => Self::ErrorUnion {
                ty: specialization_key_for_type(ty),
                is_error: *is_error,
                value: Box::new(Self::from_value(value)?),
            },
            ComptimeValue::Variant { tag, name, payload } => Self::Variant {
                tag: specialization_key_for_type(&Type::Aggregate(tag.clone())),
                name: name.clone(),
                payload: match payload {
                    Some(value) => Some(Box::new(Self::from_value(value)?)),
                    None => None,
                },
            },
            ComptimeValue::StructLiteral { .. } => return None,
        })
    }

    pub(super) fn encode(&self) -> String {
        match self {
            Self::Unit => "unit".into(),
            Self::Type(ty) => identity_parts("type", [ty.clone()]),
            Self::Enum(name) => identity_parts("enum", [name.clone()]),
            Self::Link(value) => value.clone(),
            Self::LinkSet(values) => identity_parts("links", values.iter().map(Self::encode)),
            Self::Integer(value) => identity_parts("int", [value.to_string()]),
            Self::Bool(value) => identity_parts("bool", [value.to_string()]),
            Self::String(value) => identity_parts("string", [value.clone()]),
            Self::Array(values) => identity_parts("array", values.iter().map(Self::encode)),
            Self::Struct(fields) => identity_parts(
                "struct",
                fields
                    .iter()
                    .map(|(name, value)| identity_parts("field", [name.clone(), value.encode()])),
            ),
            Self::None => "none".into(),
            Self::Some(value) => identity_parts("some", [value.encode()]),
            Self::ErrorUnion {
                ty,
                is_error,
                value,
            } => identity_parts("error", [ty.clone(), is_error.to_string(), value.encode()]),
            Self::Variant { tag, name, payload } => identity_parts(
                "variant",
                [tag.clone(), name.clone()]
                    .into_iter()
                    .chain(payload.iter().map(|value| value.encode())),
            ),
        }
    }
}

pub(super) fn argument_keys(args: &[ComptimeValue]) -> Option<Vec<ComptimeArgKey>> {
    args.iter().map(ComptimeArgKey::from_value).collect()
}

pub(super) fn encode_arguments(keys: &[ComptimeArgKey]) -> String {
    identity_parts("args", keys.iter().map(ComptimeArgKey::encode))
}
