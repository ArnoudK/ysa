use crate::{AbiKind, AggregateType, ProcTypeParam, Type};
use std::sync::Arc;

/// Performs the `substitute_type_args` semantic operation.
#[must_use]
pub fn substitute_type_args(ty: &Type, type_args: &[(String, Type)]) -> Type {
    if let Type::Aggregate(aggregate) = ty
        && aggregate.module_key.is_none()
        && let Some((_, replacement)) = type_args
            .iter()
            .find(|(name, _)| name.as_str() == aggregate.name.as_ref())
    {
        return replacement.clone();
    }
    match ty {
        Type::Slice {
            element,
            zero_terminated,
            mutable,
        } => Type::Slice {
            element: Arc::new(substitute_type_args(element, type_args)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
        },
        Type::UnknownArray {
            element,
            zero_terminated,
            mutable,
        } => Type::UnknownArray {
            element: Arc::new(substitute_type_args(element, type_args)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
        },
        Type::FixedArray { element, len } => Type::FixedArray {
            element: Arc::new(substitute_type_args(element, type_args)),
            len: *len,
        },
        Type::Pointer { pointee, mutable } => Type::Pointer {
            pointee: Arc::new(substitute_type_args(pointee, type_args)),
            mutable: *mutable,
        },
        Type::Option(inner) => Type::Option(Arc::new(substitute_type_args(inner, type_args))),
        Type::ErrorUnion { error, payload } => Type::ErrorUnion {
            error: Arc::new(substitute_type_args(error, type_args)),
            payload: Arc::new(substitute_type_args(payload, type_args)),
        },
        Type::Atomic(inner) => Type::Atomic(Arc::new(substitute_type_args(inner, type_args))),
        Type::Proc {
            params,
            return_type,
        } => Type::Proc {
            params: params
                .iter()
                .map(|param| ProcTypeParam {
                    name: param.name.clone(),
                    ty: substitute_type_args(&param.ty, type_args),
                })
                .collect(),
            return_type: Arc::new(substitute_type_args(return_type, type_args)),
        },
        Type::Aggregate(aggregate) if aggregate.module_key.is_none() => {
            Type::Aggregate(AggregateType {
                decl_id: aggregate.decl_id,
                module_key: None,
                generated_identity: aggregate.generated_identity.clone(),
                name: substitute_call_type_args(&aggregate.name, type_args).into(),
            })
        }
        _ => ty.clone(),
    }
}

fn substitute_call_type_args(name: &str, type_args: &[(String, Type)]) -> String {
    let Some((factory, arguments)) = crate::generated_names::call_parts(name) else {
        return name.to_string();
    };
    let mut result = format!("{factory}(");
    let mut chars = arguments.char_indices().peekable();
    let mut quoted = false;
    let mut escaped = false;
    while let Some((start, ch)) = chars.next() {
        if !quoted && (ch.is_ascii_alphabetic() || ch == '_') {
            let mut end = start + ch.len_utf8();
            while let Some(&(index, next)) = chars.peek() {
                if !next.is_ascii_alphanumeric() && next != '_' {
                    break;
                }
                end = index + next.len_utf8();
                chars.next();
            }
            let identifier = &arguments[start..end];
            let is_member = arguments[..start].trim_end().ends_with('.');
            if !is_member
                && let Some((_, ty)) = type_args.iter().find(|(param, _)| param == identifier)
            {
                result.push_str(&ty.display());
            } else {
                result.push_str(identifier);
            }
            continue;
        }
        result.push(ch);
        if escaped {
            escaped = false;
        } else if quoted && ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            quoted = !quoted;
        }
    }
    result.push(')');
    result
}

/// Performs the `specialization_key_for_type` semantic operation.
#[must_use]
pub fn specialization_key_for_type(ty: &Type) -> String {
    match ty {
        Type::Slice {
            element,
            zero_terminated,
            mutable,
        } => identity_parts(
            "slice",
            [
                zero_terminated.to_string(),
                mutable.to_string(),
                specialization_key_for_type(element),
            ],
        ),
        Type::UnknownArray {
            element,
            zero_terminated,
            mutable,
        } => identity_parts(
            "many",
            [
                zero_terminated.to_string(),
                mutable.to_string(),
                specialization_key_for_type(element),
            ],
        ),
        Type::FixedArray { element, len } => identity_parts(
            "array",
            [len.to_string(), specialization_key_for_type(element)],
        ),
        Type::Pointer { pointee, mutable } => identity_parts(
            "ptr",
            [mutable.to_string(), specialization_key_for_type(pointee)],
        ),
        Type::Option(inner) => identity_parts("option", [specialization_key_for_type(inner)]),
        Type::ErrorUnion { error, payload } => identity_parts(
            "error",
            [
                specialization_key_for_type(error),
                specialization_key_for_type(payload),
            ],
        ),
        Type::Atomic(inner) => identity_parts("atomic", [specialization_key_for_type(inner)]),
        Type::Proc {
            params,
            return_type,
        } => identity_parts(
            "proc",
            params
                .iter()
                .map(|param| specialization_key_for_type(&param.ty))
                .chain(std::iter::once(specialization_key_for_type(return_type))),
        ),
        Type::Aggregate(aggregate) => {
            identity_parts("aggregate", [aggregate_identity_key(aggregate)])
        }
        Type::DynamicProtocol(aggregate) => {
            identity_parts("protocol", [aggregate_identity_key(aggregate)])
        }
        Type::Flags { aggregate, repr } => identity_parts(
            "flags",
            [
                aggregate_identity_key(aggregate),
                repr.storage_type().display(),
            ],
        ),
        Type::Module(path) => identity_parts("module", [canonical_path_identity_key(path)]),
        Type::Type
        | Type::Abi
        | Type::Link
        | Type::LinkSet
        | Type::MemoryOrder
        | Type::Bool
        | Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::USize
        | Type::ISize
        | Type::F32
        | Type::F64
        | Type::String
        | Type::ConstInt
        | Type::ConstFloat
        | Type::Unit
        | Type::Unknown => ty.display(),
    }
}

pub(crate) fn identity_parts(kind: &str, parts: impl IntoIterator<Item = String>) -> String {
    use std::fmt::Write;
    let mut key = format!("{kind}[");
    for part in parts {
        let _ = write!(key, "{}:{part}", part.len());
    }
    key.push(']');
    key
}

pub(crate) fn canonical_path_identity_key(path: &crate::CanonicalPath) -> String {
    identity_parts(
        "path",
        std::iter::once(module_identity_key(&path.module))
            .chain(path.segments.iter().map(ToString::to_string))
            .chain(std::iter::once(identity_parts(
                "instantiation",
                path.instantiation.iter().map(ToString::to_string),
            ))),
    )
}

fn module_identity_key(module: &crate::ModuleKey) -> String {
    let (kind, name) = match module {
        crate::ModuleKey::SourcePath(name) => ("source", name),
        crate::ModuleKey::Builtin(name) => ("builtin", name),
        crate::ModuleKey::Synthetic(name) => ("synthetic", name),
    };
    identity_parts(kind, [name.to_string()])
}

fn aggregate_identity_key(aggregate: &AggregateType) -> String {
    if let Some(identity) = &aggregate.generated_identity {
        return identity_parts("generated", [canonical_path_identity_key(identity)]);
    }
    if let Some(module) = &aggregate.module_key
        && aggregate.decl_id != AggregateType::UNRESOLVED_DECL_ID
    {
        return identity_parts(
            "decl",
            [module_identity_key(module), aggregate.decl_id.0.to_string()],
        );
    }
    identity_parts("unresolved", [aggregate.name.to_string()])
}

impl AbiKind {
    /// Performs the `display` operation for this semantic value.
    #[must_use]
    pub fn display(self) -> &'static str {
        match self {
            Self::C => ".c",
        }
    }
}
