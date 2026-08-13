use crate::{
    AbiKind, AggregateType, AllocatorKind, ProcTypeParam, TargetArchValue, TargetKindValue,
    TargetOsValue, Type,
};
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
            gc_managed,
            allocator,
        } => Type::Slice {
            element: Arc::new(substitute_type_args(element, type_args)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            gc_managed: *gc_managed,
            allocator: *allocator,
        },
        Type::UnknownArray {
            element,
            zero_terminated,
            mutable,
            gc_managed,
            allocator,
        } => Type::UnknownArray {
            element: Arc::new(substitute_type_args(element, type_args)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            gc_managed: *gc_managed,
            allocator: *allocator,
        },
        Type::FixedArray { element, len } => Type::FixedArray {
            element: Arc::new(substitute_type_args(element, type_args)),
            len: *len,
        },
        Type::Pointer {
            pointee,
            mutable,
            gc_managed,
            allocator,
        } => Type::Pointer {
            pointee: Arc::new(substitute_type_args(pointee, type_args)),
            mutable: *mutable,
            gc_managed: *gc_managed,
            allocator: *allocator,
        },
        Type::Option(inner) => Type::Option(Arc::new(substitute_type_args(inner, type_args))),
        Type::ErrorUnion { error, payload } => Type::ErrorUnion {
            error: Arc::new(substitute_type_args(error, type_args)),
            payload: Arc::new(substitute_type_args(payload, type_args)),
        },
        Type::Atomic(inner) => Type::Atomic(Arc::new(substitute_type_args(inner, type_args))),
        Type::Proc {
            params,
            c_variadic,
            return_type,
        } => Type::Proc {
            c_variadic: *c_variadic,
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
            let mut name = aggregate.name.to_string();
            for (arg_name, replacement) in type_args {
                name = name.replace(
                    &format!("({arg_name})"),
                    &format!("({})", replacement.display()),
                );
                name = name.replace(
                    &format!(", {arg_name}"),
                    &format!(", {}", replacement.display()),
                );
            }
            Type::Aggregate(AggregateType {
                decl_id: aggregate.decl_id,
                module_key: None,
                generated_identity: aggregate.generated_identity.clone(),
                name: name.into(),
            })
        }
        _ => ty.clone(),
    }
}

/// Performs the `specialization_key_for_type` semantic operation.
#[must_use]
pub fn specialization_key_for_type(ty: &Type) -> String {
    match ty {
        Type::Slice {
            element,
            zero_terminated,
            mutable,
            gc_managed,
            allocator,
        } => format!(
            "{}{}{}{}{}",
            if *zero_terminated { "[:0]" } else { "[]" },
            allocator
                .map(|allocator| format!("({})", allocator.display()))
                .unwrap_or_default(),
            if *mutable { "mut " } else { "" },
            if *gc_managed { "gc " } else { "" },
            specialization_key_for_type(element)
        ),
        Type::UnknownArray {
            element,
            zero_terminated,
            mutable,
            gc_managed,
            allocator,
        } => format!(
            "{}{}{}{}{}",
            if *zero_terminated { "[*:0]" } else { "[*]" },
            allocator
                .map(|allocator| format!("({})", allocator.display()))
                .unwrap_or_default(),
            if *mutable { "mut " } else { "" },
            if *gc_managed { "gc " } else { "" },
            specialization_key_for_type(element)
        ),
        Type::FixedArray { element, len } => {
            format!("[{len}]{}", specialization_key_for_type(element))
        }
        Type::Pointer {
            pointee,
            mutable,
            gc_managed,
            allocator,
        } => format!(
            "^{}{}{}{}",
            if *mutable { "mut " } else { "" },
            allocator
                .map(|allocator| format!("({})", allocator.display()))
                .unwrap_or_default(),
            if *gc_managed { "gc " } else { "" },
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

impl AllocatorKind {
    /// Performs the `display` operation for this semantic value.
    #[must_use]
    pub fn display(self) -> &'static str {
        match self {
            Self::C => ".c_alloc",
            Self::Arena => ".arena_alloc",
            Self::Gc => "GC allocator",
            Self::Stack => ".stack",
        }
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

impl TargetKindValue {
    /// Performs the `display` operation for this semantic value.
    #[must_use]
    pub fn display(self) -> &'static str {
        match self {
            Self::Native => ".native",
            Self::JavaScript => ".javascript",
        }
    }
}

impl TargetArchValue {
    /// Performs the `display` operation for this semantic value.
    #[must_use]
    pub fn display(self) -> &'static str {
        match self {
            Self::None => ".none",
            Self::X86_64 => ".x86_64",
            Self::Aarch64 => ".aarch64",
        }
    }
}

impl TargetOsValue {
    /// Performs the `display` operation for this semantic value.
    #[must_use]
    pub fn display(self) -> &'static str {
        match self {
            Self::None => ".none",
            Self::Linux => ".linux",
        }
    }
}
