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
        } => format!(
            "{}{}{}",
            if *zero_terminated { "[:0]" } else { "[]" },
            if *mutable { "mut " } else { "" },
            specialization_key_for_type(element)
        ),
        Type::UnknownArray {
            element,
            zero_terminated,
            mutable,
        } => format!(
            "{}{}{}",
            if *zero_terminated { "[*:0]" } else { "[*]" },
            if *mutable { "mut " } else { "" },
            specialization_key_for_type(element)
        ),
        Type::FixedArray { element, len } => {
            format!("[{len}]{}", specialization_key_for_type(element))
        }
        Type::Pointer { pointee, mutable } => format!(
            "^{}{}",
            if *mutable { "mut " } else { "" },
            specialization_key_for_type(pointee)
        ),
        Type::Option(inner) => format!("?{}", specialization_key_for_type(inner)),
        Type::ErrorUnion { error, payload } => format!(
            "{}!{}",
            specialization_key_for_type(error),
            specialization_key_for_type(payload)
        ),
        Type::Atomic(inner) => format!("@atomic({})", specialization_key_for_type(inner)),
        Type::Proc {
            params,
            return_type,
            ..
        } => {
            let mut key = String::from("proc(");
            for (index, param) in params.iter().enumerate() {
                if index > 0 {
                    key.push(',');
                }
                key.push_str(&param.name);
                key.push(':');
                key.push_str(&specialization_key_for_type(&param.ty));
            }
            key.push(')');
            key.push_str(&specialization_key_for_type(return_type));
            key
        }
        Type::Aggregate(aggregate) => match &aggregate.module_key {
            Some(module_key) => format!(
                "aggregate({:?},decl:{},name:{})",
                module_key, aggregate.decl_id.0, aggregate.name
            ),
            None => format!("aggregate(unresolved:{})", aggregate.name),
        },
        Type::Module(path) => format!("module({})", path.mangle()),
        _ => ty.display(),
    }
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
