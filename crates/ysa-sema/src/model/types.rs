use crate::{
    AbiKind, AggregateKey, AllocatorKind, CanonicalPath, DeclId, ExternCallbackMode, ExternGcMode,
    FlagsRepr, MemoryOrder, ModuleId, ModuleKey, TargetArchValue, TargetKindValue, TargetOsValue,
};
use std::sync::Arc;
use ysa_syntax as syntax;

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic type alternatives.
pub enum Type {
    /// Represents the type semantic form.
    Type,
    /// Represents the allocator semantic form.
    Allocator,
    /// Represents the gc semantic form.
    Gc,
    /// Represents the abi semantic form.
    Abi,
    /// Represents the target semantic form.
    Target,
    /// Represents the target kind semantic form.
    TargetKind,
    /// Represents the target arch semantic form.
    TargetArch,
    /// Represents the target os semantic form.
    TargetOs,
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
        /// The `gc_managed` component of this semantic form.
        gc_managed: bool,
        /// The `allocator` component of this semantic form.
        allocator: Option<AllocatorKind>,
    },
    /// Represents the unknown array semantic form.
    UnknownArray {
        /// The `element` component of this semantic form.
        element: Arc<Type>,
        /// The `zero_terminated` component of this semantic form.
        zero_terminated: bool,
        /// The `mutable` component of this semantic form.
        mutable: bool,
        /// The `gc_managed` component of this semantic form.
        gc_managed: bool,
        /// The `allocator` component of this semantic form.
        allocator: Option<AllocatorKind>,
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
        /// The `gc_managed` component of this semantic form.
        gc_managed: bool,
        /// The `allocator` component of this semantic form.
        allocator: Option<AllocatorKind>,
    },
    /// Represents the proc semantic form.
    Proc {
        /// The `params` component of this semantic form.
        params: ProcTypeParams,
        /// Whether an extern C procedure accepts additional `@cVarArg` arguments.
        c_variadic: bool,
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
        repr: FlagsRepr,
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
    /// Represents the allocator semantic form.
    Allocator(AllocatorKind),
    /// Represents the null semantic form.
    Null(Type),
    /// Represents the abi semantic form.
    Abi(AbiKind),
    /// Represents an extern GC policy marker.
    ExternGcMode(ExternGcMode),
    /// Represents a named extern callback-lifetime binding.
    ExternCallbackBinding(ExternCallbackBinding),
    /// Represents the target kind semantic form.
    TargetKind(TargetKindValue),
    /// Represents the target arch semantic form.
    TargetArch(TargetArchValue),
    /// Represents the target os semantic form.
    TargetOs(TargetOsValue),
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

impl Type {
    /// Performs the `display` operation for this semantic value.
    #[must_use]
    pub fn display(&self) -> String {
        match self {
            Type::Type => "type".to_string(),
            Type::Allocator => "Allocator".to_string(),
            Type::Gc => "GC".to_string(),
            Type::Abi => "Abi".to_string(),
            Type::Target => "Target".to_string(),
            Type::TargetKind => "TargetKind".to_string(),
            Type::TargetArch => "TargetArch".to_string(),
            Type::TargetOs => "TargetOs".to_string(),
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
            Type::F32 => "f32".to_string(),
            Type::F64 => "f64".to_string(),
            Type::String => "string".to_string(),
            Type::Slice {
                element,
                zero_terminated,
                mutable,
                allocator,
                ..
            } => display_sequence_type(
                if *zero_terminated { "[:0]" } else { "[]" },
                element,
                *mutable,
                *allocator,
            ),
            Type::UnknownArray {
                element,
                zero_terminated,
                mutable,
                allocator,
                ..
            } => display_sequence_type(
                if *zero_terminated { "[*:0]" } else { "[*]" },
                element,
                *mutable,
                *allocator,
            ),
            Type::FixedArray { element, len } => {
                format!("[{len}]{}", element.display())
            }
            Type::Option(inner) => format!("?{}", inner.display()),
            Type::ErrorUnion { error, payload } => {
                format!("{}!{}", error.display(), payload.display())
            }
            Type::Atomic(inner) => format!("@atomic({})", inner.display()),
            Type::Pointer {
                pointee,
                mutable,
                allocator: Some(allocator),
                ..
            } => {
                if *mutable {
                    format!("^mut ({}){}", allocator.display(), pointee.display())
                } else {
                    format!("^({}){}", allocator.display(), pointee.display())
                }
            }
            Type::Pointer {
                pointee, mutable, ..
            } => {
                if *mutable {
                    format!("^mut {}", pointee.display())
                } else {
                    format!("^{}", pointee.display())
                }
            }
            Type::Proc {
                params,
                c_variadic,
                return_type,
            } => display_proc_type(params, *c_variadic, return_type),
            Type::DynamicProtocol(protocol) => format!("@protocol({})", protocol.name),
            Type::Aggregate(aggregate) | Type::Flags { aggregate, .. } => {
                aggregate.name.to_string()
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
    allocator: Option<AllocatorKind>,
) -> String {
    let allocator = allocator.map_or_else(String::new, |kind| format!("({})", kind.display()));
    let mutability = if mutable { "mut " } else { "" };
    format!("{prefix}{allocator}{mutability}{}", element.display())
}

fn display_proc_type(params: &[ProcTypeParam], c_variadic: bool, return_type: &Type) -> String {
    let mut display = String::from("proc(");
    for (index, param) in params.iter().enumerate() {
        if index > 0 {
            display.push_str(", ");
        }
        display.push_str(&param.name);
        display.push_str(": ");
        display.push_str(&param.ty.display());
    }
    if c_variadic {
        display.push_str(", ..");
    }
    display.push_str(") ");
    display.push_str(&return_type.display());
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
                | Type::Flags { .. }
                | Type::Pointer {
                    gc_managed: false,
                    ..
                }
        )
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

    /// Performs the `uses_gc_managed_refs` operation for this semantic value.
    #[must_use]
    pub fn uses_gc_managed_refs(&self) -> bool {
        match self {
            Type::Slice {
                element,
                gc_managed,
                ..
            }
            | Type::UnknownArray {
                element,
                gc_managed,
                ..
            } => *gc_managed || element.uses_gc_managed_refs(),
            Type::FixedArray { element, .. } => element.uses_gc_managed_refs(),
            Type::Option(inner) | Type::Atomic(inner) => inner.uses_gc_managed_refs(),
            Type::ErrorUnion { error, payload } => {
                error.uses_gc_managed_refs() || payload.uses_gc_managed_refs()
            }
            Type::Pointer {
                pointee,
                gc_managed,
                ..
            } => *gc_managed || pointee.uses_gc_managed_refs(),
            _ => false,
        }
    }

    /// Performs the `allocator_kind` operation for this semantic value.
    #[must_use]
    pub fn allocator_kind(&self) -> Option<AllocatorKind> {
        match self {
            Type::Slice { allocator, .. }
            | Type::UnknownArray { allocator, .. }
            | Type::Pointer { allocator, .. } => *allocator,
            _ => None,
        }
    }
}

impl PartialEq for AggregateType {
    fn eq(&self, other: &Self) -> bool {
        if let (Some(lhs), Some(rhs)) = (&self.generated_identity, &other.generated_identity) {
            return lhs == rhs;
        }
        if self.is_resolved() && other.is_resolved() {
            return self.module_key == other.module_key && self.decl_id == other.decl_id;
        }
        self.name == other.name && (!self.is_resolved() || !other.is_resolved())
    }
}

impl Eq for AggregateType {}
