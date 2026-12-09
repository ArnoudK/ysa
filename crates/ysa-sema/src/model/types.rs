use crate::{
    AbiKind, AggregateKey, CanonicalPath, DeclId, ExternCallbackMode, ExternGcMode, MemoryOrder,
    ModuleId, ModuleKey, RecursionContract, UnsignedRepr,
};
use std::sync::Arc;
use ysa_syntax as syntax;

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic type alternatives.
pub enum Type {
    /// Represents the type semantic form.
    Type,
    /// Represents the abi semantic form.
    Abi,
    /// Represents the link semantic form.
    Link,
    /// Represents the link set semantic form.
    LinkSet,
    /// Atomic memory ordering values.
    MemoryOrder,
    /// Represents the bool semantic form.
    Bool,
    /// Represents the i8 semantic form.
    I8,
    /// Represents the i16 semantic form.
    I16,
    /// Represents the i32 semantic form.
    I32,
    /// Represents the i64 semantic form.
    I64,
    /// Represents the u8 semantic form.
    U8,
    /// Represents the u16 semantic form.
    U16,
    /// Represents the u32 semantic form.
    U32,
    /// Represents the u64 semantic form.
    U64,
    /// Represents the usize semantic form: an unsigned pointer-sized integer.
    USize,
    /// Represents the isize semantic form: a signed pointer-sized integer.
    ISize,
    /// Represents the f32 semantic form.
    F32,
    /// Represents the f64 semantic form.
    F64,
    /// Represents the string semantic form.
    String,
    /// Represents the slice semantic form.
    Slice {
        /// The `element` component of this semantic form.
        element: Arc<Type>,
        /// The `zero_terminated` component of this semantic form.
        zero_terminated: bool,
        /// The `mutable` component of this semantic form.
        mutable: bool,
    },
    /// Represents the unknown array semantic form.
    UnknownArray {
        /// The `element` component of this semantic form.
        element: Arc<Type>,
        /// The `zero_terminated` component of this semantic form.
        zero_terminated: bool,
        /// The `mutable` component of this semantic form.
        mutable: bool,
    },
    /// Represents the fixed array semantic form.
    FixedArray {
        /// The `element` component of this semantic form.
        element: Arc<Type>,
        /// The `len` component of this semantic form.
        len: u64,
    },
    /// Represents the option semantic form.
    Option(Arc<Type>),
    /// Represents the error union semantic form.
    ErrorUnion {
        /// The `error` component of this semantic form.
        error: Arc<Type>,
        /// The `payload` component of this semantic form.
        payload: Arc<Type>,
    },
    /// A shared value accessed only through explicit atomic operations.
    Atomic(Arc<Type>),
    /// Represents the pointer semantic form.
    Pointer {
        /// The `pointee` component of this semantic form.
        pointee: Arc<Type>,
        /// The `mutable` component of this semantic form.
        mutable: bool,
    },
    /// Represents the proc semantic form.
    Proc {
        /// The `params` component of this semantic form.
        params: ProcTypeParams,
        /// The `return_type` component of this semantic form.
        return_type: Arc<Type>,
    },
    /// An explicitly erased protocol object: object pointer plus immutable method table.
    DynamicProtocol(AggregateType),
    /// Represents the aggregate semantic form.
    Aggregate(AggregateType),
    /// A nominal flags set represented by an unsigned integer.
    Flags {
        /// Stable declaration identity.
        aggregate: AggregateType,
        /// Fixed-width storage representation.
        repr: UnsignedRepr,
    },
    /// Represents the module semantic form.
    Module(CanonicalPath),
    /// Represents the const int semantic form.
    ConstInt,
    /// Represents the const float semantic form.
    ConstFloat,
    /// Represents the unit semantic form.
    Unit,
    /// Represents the unknown semantic form.
    Unknown,
}

#[derive(Clone, Debug)]
/// Semantic aggregate type representation.
pub struct AggregateType {
    /// The `decl_id` component of this semantic value.
    pub decl_id: DeclId,
    /// The `module_key` component of this semantic value.
    pub module_key: Option<ModuleKey>,
    /// Stable identity of a compile-time generated type across elaboration modules.
    pub generated_identity: Option<CanonicalPath>,
    /// The `name` component of this semantic value.
    pub name: Arc<str>,
}

impl From<&ysa_syntax::ResolvedTypeSyntax> for AggregateType {
    fn from(binding: &ysa_syntax::ResolvedTypeSyntax) -> Self {
        Self {
            decl_id: DeclId(binding.decl_id),
            module_key: binding.module_key.clone(),
            generated_identity: binding.generated_identity.clone(),
            name: Arc::clone(&binding.name),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic proc type param representation.
pub struct ProcTypeParam {
    /// The `name` component of this semantic value.
    pub name: String,
    /// The `ty` component of this semantic value.
    pub ty: Type,
}

/// Semantic proc type params alias.
pub type ProcTypeParams = Arc<[ProcTypeParam]>;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
/// Maps a native callback parameter to its declared lifetime and userdata parameter.
pub struct ExternCallbackBinding {
    /// Callback invocation lifetime promised by native code.
    pub mode: ExternCallbackMode,
    /// Name of the procedure-typed extern parameter.
    pub callback_param: String,
    /// Pointer parameter retained alongside the callback, when present.
    pub userdata_param: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic value alternatives.
pub enum Value {
    /// Represents the int semantic form.
    Int(i64),
    /// Represents the float semantic form.
    Float(u64),
    /// Represents the bool semantic form.
    Bool(bool),
    /// Represents the string semantic form.
    String(String),
    /// Represents the struct semantic form.
    Struct(Vec<(String, Value)>),
    /// Represents the array semantic form.
    Array(Vec<Value>),
    /// Represents a tag variant semantic form.
    Variant {
        /// Resolved identity of the declaring tag.
        tag: AggregateType,
        /// Selected variant name.
        name: String,
        /// Compile-time payload, when present.
        payload: Option<Box<Value>>,
    },
    /// Represents the null semantic form.
    Null(Type),
    /// Represents the abi semantic form.
    Abi(AbiKind),
    /// Represents an extern GC policy marker.
    ExternGcMode(ExternGcMode),
    /// Represents an external or assembly recursion contract marker.
    RecursionContract(RecursionContract),
    /// Represents a named extern callback-lifetime binding.
    ExternCallbackBinding(ExternCallbackBinding),
    /// Represents an atomic memory ordering.
    MemoryOrder(MemoryOrder),
    /// Represents the option none semantic form.
    OptionNone,
    /// Represents the option some semantic form.
    OptionSome(Box<Value>),
    /// Represents the builtin semantic form.
    Builtin(syntax::BuiltinKind),
    /// Represents the extern proc semantic form.
    ExternProc {
        /// The `abi` component of this semantic form.
        abi: AbiKind,
        /// GC interaction policy for this extern.
        gc_mode: ExternGcMode,
        /// Declared recursion contract for this extern boundary.
        contract: RecursionContract,
        /// Callback lifetime contracts for this extern.
        callback_bindings: Arc<[ExternCallbackBinding]>,
        /// The `symbol` component of this semantic form.
        symbol: String,
        /// The `ty` component of this semantic form.
        ty: Type,
    },
    /// Represents the proc ref semantic form.
    ProcRef {
        /// The `canonical_path` component of this semantic form.
        canonical_path: CanonicalPath,
        /// The `module_id` component of this semantic form.
        module_id: ModuleId,
        /// The `decl_id` component of this semantic form.
        decl_id: DeclId,
        /// The `ty` component of this semantic form.
        ty: Type,
    },
    /// Represents the type semantic form.
    Type(Type),
}

/// How a displayed type names its structs, tags, and other aggregates.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AggregateNames {
    /// The declared name alone: `Point`.
    Short,
    /// The name prefixed with its module: `package:geometry/lib.ysa::Point`.
    Qualified,
}

impl Type {
    /// Displays the type as source code names it, such as `^mut []Point`.
    #[must_use]
    pub fn display(&self) -> String {
        self.render(AggregateNames::Short)
    }

    /// Displays an expected and an actual type for a mismatch message.
    ///
    /// Two different types can print the same text, such as two `Point`
    /// structs from different modules. Then both are displayed with each
    /// aggregate qualified by its module, so the message tells them apart.
    #[must_use]
    pub fn display_mismatch(expected: &Type, actual: &Type) -> (String, String) {
        let short = (expected.display(), actual.display());
        if short.0 != short.1 || expected == actual {
            return short;
        }
        (
            expected.render(AggregateNames::Qualified),
            actual.render(AggregateNames::Qualified),
        )
    }

    fn render(&self, names: AggregateNames) -> String {
        match self {
            Type::Type => "type".to_string(),
            Type::Abi => "Abi".to_string(),
            Type::Link => "Link".to_string(),
            Type::LinkSet => "LinkSet".to_string(),
            Type::MemoryOrder => "MemoryOrder".to_string(),
            Type::Bool => "bool".to_string(),
            Type::I8 => "i8".to_string(),
            Type::I16 => "i16".to_string(),
            Type::I32 => "i32".to_string(),
            Type::I64 => "i64".to_string(),
            Type::U8 => "u8".to_string(),
            Type::U16 => "u16".to_string(),
            Type::U32 => "u32".to_string(),
            Type::U64 => "u64".to_string(),
            Type::USize => "usize".to_string(),
            Type::ISize => "isize".to_string(),
            Type::F32 => "f32".to_string(),
            Type::F64 => "f64".to_string(),
            Type::String => "string".to_string(),
            Type::Slice {
                element,
                zero_terminated,
                mutable,
                ..
            } => display_sequence_type(
                if *zero_terminated { "[:0]" } else { "[]" },
                element,
                *mutable,
                names,
            ),
            Type::UnknownArray {
                element,
                zero_terminated,
                mutable,
                ..
            } => display_sequence_type(
                if *zero_terminated { "[*:0]" } else { "[*]" },
                element,
                *mutable,
                names,
            ),
            Type::FixedArray { element, len } => {
                format!("[{len}]{}", element.render(names))
            }
            Type::Option(inner) => format!("?{}", inner.render(names)),
            Type::ErrorUnion { error, payload } => {
                format!("{}!{}", error.render(names), payload.render(names))
            }
            Type::Atomic(inner) => format!("@atomic({})", inner.render(names)),
            Type::Pointer {
                pointee, mutable, ..
            } => {
                if *mutable {
                    format!("^mut {}", pointee.render(names))
                } else {
                    format!("^{}", pointee.render(names))
                }
            }
            Type::Proc {
                params,
                return_type,
            } => display_proc_type(params, return_type, names),
            Type::DynamicProtocol(protocol) => format!("@protocol({})", protocol.name),
            Type::Aggregate(aggregate) | Type::Flags { aggregate, .. } => {
                match (&aggregate.module_key, names) {
                    (Some(module), AggregateNames::Qualified) => {
                        format!("{}::{}", module.display(), aggregate.name)
                    }
                    _ => aggregate.name.to_string(),
                }
            }
            Type::Module(_) => "module".to_string(),
            Type::ConstInt => "untyped int".to_string(),
            Type::ConstFloat => "untyped float".to_string(),
            Type::Unit => "void".to_string(),
            Type::Unknown => "_".to_string(),
        }
    }
}

fn display_sequence_type(
    prefix: &str,
    element: &Type,
    mutable: bool,
    names: AggregateNames,
) -> String {
    let mutability = if mutable { "mut " } else { "" };
    format!("{prefix}{mutability}{}", element.render(names))
}

fn display_proc_type(
    params: &[ProcTypeParam],
    return_type: &Type,
    names: AggregateNames,
) -> String {
    let mut display = String::from("proc(");
    for (index, param) in params.iter().enumerate() {
        if index > 0 {
            display.push_str(", ");
        }
        display.push_str(&param.name);
        display.push_str(": ");
        display.push_str(&param.ty.render(names));
    }
    display.push_str(") ");
    display.push_str(&return_type.render(names));
    display
}

impl AggregateType {
    /// Sentinel declaration identity used until aggregate resolution assigns a real declaration.
    pub const UNRESOLVED_DECL_ID: DeclId = DeclId(u32::MAX);

    /// Performs the `unresolved` operation for this semantic value.
    pub fn unresolved(name: impl Into<Arc<str>>) -> Self {
        Self {
            decl_id: Self::UNRESOLVED_DECL_ID,
            module_key: None,
            generated_identity: None,
            name: name.into(),
        }
    }

    /// Performs the `is_resolved` operation for this semantic value.
    #[must_use]
    pub fn is_resolved(&self) -> bool {
        self.decl_id != Self::UNRESOLVED_DECL_ID && self.module_key.is_some()
    }

    /// Returns the stable key when this aggregate has complete semantic identity.
    #[must_use]
    pub fn resolved_key(&self) -> Option<AggregateKey> {
        if let Some(identity) = &self.generated_identity {
            return Some(AggregateKey {
                module: identity.module.clone(),
                decl_id: self.decl_id,
                generated_identity: Some(identity.clone()),
            });
        }
        if self.decl_id == Self::UNRESOLVED_DECL_ID {
            return None;
        }
        Some(AggregateKey {
            module: self.module_key.clone()?,
            decl_id: self.decl_id,
            generated_identity: self.generated_identity.clone(),
        })
    }
}

impl Type {
    /// For a fixed array whose innermost elements are untyped numbers, returns
    /// the same shape with `i64` or `f64` elements; otherwise `None`.
    #[must_use]
    pub fn untyped_sequence_suggestion(&self) -> Option<Type> {
        let Self::FixedArray { element, len } = self else {
            return None;
        };
        let element = match element.as_ref() {
            Self::ConstInt => Self::I64,
            Self::ConstFloat => Self::F64,
            nested => nested.untyped_sequence_suggestion()?,
        };
        Some(Self::FixedArray {
            element: Arc::new(element),
            len: *len,
        })
    }

    /// Returns whether values of this type exist only during compile-time evaluation.
    #[must_use]
    pub fn is_compile_time_only(&self) -> bool {
        match self {
            Self::Type | Self::Abi | Self::Link | Self::LinkSet | Self::Module(_) => true,
            Self::Slice { element, .. }
            | Self::UnknownArray { element, .. }
            | Self::FixedArray { element, .. }
            | Self::Option(element)
            | Self::Atomic(element) => element.is_compile_time_only(),
            Self::Pointer { pointee, .. } => pointee.is_compile_time_only(),
            Self::ErrorUnion { error, payload } => {
                error.is_compile_time_only() || payload.is_compile_time_only()
            }
            _ => false,
        }
    }

    /// Returns whether this type can be stored directly in `@atomic(T)`.
    #[must_use]
    pub fn supports_atomic_storage(&self) -> bool {
        matches!(
            self,
            Type::Bool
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
                | Type::Flags { .. }
                | Type::Pointer { .. }
        )
    }

    /// Returns whether a volatile access can use one scalar instruction.
    #[must_use]
    pub fn supports_volatile_storage(&self) -> bool {
        self.supports_atomic_storage() || matches!(self, Type::F32 | Type::F64)
    }

    /// Returns whether this type contains an invalid atomic storage declaration.
    #[must_use]
    pub fn contains_invalid_atomic_storage(&self) -> bool {
        match self {
            Type::Atomic(inner) => !inner.supports_atomic_storage(),
            Type::Slice { element, .. }
            | Type::UnknownArray { element, .. }
            | Type::FixedArray { element, .. }
            | Type::Option(element) => element.contains_invalid_atomic_storage(),
            Type::ErrorUnion { error, payload } => {
                error.contains_invalid_atomic_storage() || payload.contains_invalid_atomic_storage()
            }
            Type::Pointer { pointee, .. } => pointee.contains_invalid_atomic_storage(),
            Type::Proc {
                params,
                return_type,
                ..
            } => {
                params
                    .iter()
                    .any(|param| param.ty.contains_invalid_atomic_storage())
                    || return_type.contains_invalid_atomic_storage()
            }
            _ => false,
        }
    }

    /// The first named type in this type that resolved to no declaration.
    #[must_use]
    pub fn unresolved_name(&self) -> Option<&str> {
        match self {
            Type::Aggregate(aggregate) => {
                (!aggregate.is_resolved()).then_some(aggregate.name.as_ref())
            }
            Type::Slice { element, .. }
            | Type::UnknownArray { element, .. }
            | Type::FixedArray { element, .. }
            | Type::Option(element)
            | Type::Atomic(element) => element.unresolved_name(),
            Type::ErrorUnion { error, payload } => error
                .unresolved_name()
                .or_else(|| payload.unresolved_name()),
            Type::Pointer { pointee, .. } => pointee.unresolved_name(),
            Type::Proc {
                params,
                return_type,
                ..
            } => params
                .iter()
                .find_map(|param| param.ty.unresolved_name())
                .or_else(|| return_type.unresolved_name()),
            _ => None,
        }
    }
}

impl PartialEq for AggregateType {
    fn eq(&self, other: &Self) -> bool {
        match (&self.generated_identity, &other.generated_identity) {
            (Some(lhs), Some(rhs)) => lhs == rhs,
            (Some(_), None) | (None, Some(_)) => false,
            (None, None) => match (self.is_resolved(), other.is_resolved()) {
                (true, true) => {
                    self.module_key == other.module_key && self.decl_id == other.decl_id
                }
                (false, false) => self.name == other.name,
                _ => false,
            },
        }
    }
}

impl Eq for AggregateType {}
