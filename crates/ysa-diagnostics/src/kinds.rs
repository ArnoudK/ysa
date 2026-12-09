//! Diagnostic kind enumeration and its human-readable rendering.

use crate::DiagnosticKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Identifies which bound of a slice range is invalid.
pub enum SliceRangeBound {
    /// The inclusive start bound.
    Start,
    /// The exclusive end bound.
    End,
}

/// Describes the value iterated by a `for` statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForSourceKind {
    /// A slice value.
    Slice,
    /// An integer range.
    Range,
}

/// Identifies the callable category used in an argument-count diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallableKind {
    /// A foreign procedure.
    ExternProc,
    /// A language procedure.
    Proc,
    /// A receiver method.
    Method,
}

/// Identifies the compiler action that required complete procedure syntax.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcSyntaxAction {
    /// Semantic body analysis.
    Analyze,
    /// Generic specialization.
    Specialize,
}

/// Explains why a syntactic place cannot be assigned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignmentTargetReason {
    /// The root binding is not reassignable.
    NonReassignableRoot,
    /// The root binding does not permit mutation through projections.
    NonMutableRoot,
    /// The target is reached through a read-only view.
    ReadonlyView,
    /// The projected path contains an immutable component.
    ImmutablePath,
}

/// An access that conflicts with a live borrow; see `DiagnosticKind::BorrowConflict`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BorrowConflict {
    /// Two arguments of one call borrow the same storage, one of them mutably.
    /// The positions are one-based.
    Arguments(usize, usize),
    /// A new borrow overlaps the live borrow that the named binding holds.
    Overlap {
        /// The binding that holds the live borrow.
        holder: String,
        /// Whether the new borrow is the mutable one.
        new_is_mutable: bool,
    },
    /// The owner's storage is written while the named binding borrows it.
    Write {
        /// The written storage's owner.
        owner: String,
        /// The binding that holds the live borrow.
        holder: String,
    },
    /// The owner is read while the named binding borrows it mutably.
    Read {
        /// The read storage's owner.
        owner: String,
        /// The binding that holds the live mutable borrow.
        holder: String,
    },
}

/// Why a constant's compile-time initializer produced no value; see
/// `DiagnosticKind::ComptimeConstNotEvaluated`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComptimeConstFailure {
    /// The initializer has a form the compile-time evaluator does not run.
    UnsupportedExpression,
    /// Evaluation stopped without a more specific located error.
    Failed,
    /// Evaluation produced a struct value, and neither the constant's
    /// declared type nor a directly called procedure names its type.
    UntypedStruct,
    /// Evaluation produced the displayed value, which no constant can hold.
    Value(String),
}

/// Where a `void` call was used as a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoidValueUse {
    /// The value of a `give` or `return`, named by its keyword.
    Jump(String),
    /// The initializer of the named binding.
    Binding(String),
    /// The value of `_ =`.
    Discard,
    /// An operand, argument, field or element of another expression.
    Operand,
}

/// Optional actionable guidance attached to a type mismatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeMismatchGuidance {
    /// Match a nullable value before using its payload.
    MatchNullable,
    /// Handle or propagate an error union before using its payload.
    HandleErrorUnion,
    /// Write a float literal or convert explicitly where an integer constant meets a float.
    FloatLiteral,
    /// An integer constant lies outside the expected integer type's range.
    IntegerOutOfRange {
        /// The constant's value.
        value: i128,
        /// The integer type it must fit.
        ty: &'static str,
        /// The smallest value of the expected type.
        min: i128,
        /// The largest value of the expected type.
        max: i128,
    },
}

impl SliceRangeBound {
    /// Returns the source-facing name of this range bound.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::End => "end",
        }
    }
}

fn render_type_mismatch_guidance(
    guidance: Option<TypeMismatchGuidance>,
    expected: &str,
    actual: &str,
    fallback: String,
) -> String {
    match guidance {
        Some(TypeMismatchGuidance::MatchNullable) => {
            format!(
                "Expected `{expected}`. Found nullable `{actual}` instead. Handle `?T` with `match` first."
            )
        }
        Some(TypeMismatchGuidance::HandleErrorUnion) => {
            format!(
                "Expected `{expected}`. Found `{actual}` instead. Handle the error union with `try`, `catch`, or `match`."
            )
        }
        Some(TypeMismatchGuidance::FloatLiteral) => {
            format!(
                "Expected `{expected}`. Found `{actual}` instead. Integers do not become floats: write a float literal such as `5.0`, or convert with `@floatFromInt`."
            )
        }
        Some(TypeMismatchGuidance::IntegerOutOfRange {
            value,
            ty,
            min,
            max,
        }) => format!("`{value}` does not fit in `{ty}`, whose values are {min} to {max}"),
        None => fallback,
    }
}

impl DiagnosticKind {
    /// Renders the concise user-facing message for this structured diagnostic.
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "the exhaustive one-to-one diagnostic renderer keeps every variant explicit"
    )]
    pub fn render(&self) -> String {
        match self {
            Self::UnsupportedTargetFeature { message }
            | Self::InvalidBuildScript { message }
            | Self::BuildCheckViolation { message }
            | Self::InvalidMir { message }
            | Self::InvalidExport { message }
            | Self::InvalidFlags { message }
            | Self::InvalidTag { message }
            | Self::ParseError { message } => message.clone(),
            Self::ReturnTypeMismatch {
                expected,
                actual,
                guidance,
            } => render_type_mismatch_guidance(
                *guidance,
                expected,
                actual,
                format!("Return type mismatch. Expected `{expected}`. Found `{actual}` instead."),
            ),
            Self::BindingTypeMismatch {
                binding,
                expected,
                actual,
                guidance,
            } => render_type_mismatch_guidance(
                *guidance,
                expected,
                actual,
                format!("Binding `{binding}` expects `{expected}`. Found `{actual}` instead."),
            ),
            Self::AssignmentTypeMismatch {
                expected,
                actual,
                guidance,
            } => render_type_mismatch_guidance(
                *guidance,
                expected,
                actual,
                format!("Cannot assign `{actual}` to `{expected}`."),
            ),
            Self::OrElseFallbackTypeMismatch {
                expected,
                actual,
                guidance,
            } => render_type_mismatch_guidance(
                *guidance,
                expected,
                actual,
                format!("`orelse` fallback expects `{expected}`. Found `{actual}` instead."),
            ),
            Self::CallArgumentTypeMismatch {
                parameter,
                expected,
                actual,
                guidance,
            } => render_type_mismatch_guidance(
                *guidance,
                expected,
                actual,
                format!("argument for `{parameter}` expects `{expected}` but got `{actual}`"),
            ),
            Self::ProtocolConstraintRequiresTypeParam { protocol } => {
                format!("`@conforms({protocol})` can only be used as a `type` parameter")
            }
            Self::UnknownProtocol { protocol } => {
                format!("unknown protocol `{protocol}`")
            }
            Self::ConstRequiresComptimeValue { name } => {
                format!("`{name}` must be initialized with a comptime value")
            }
            Self::RuntimeOnlyValueUse { context, actual } => {
                format!("{context}; got compile-time-only `{actual}`")
            }
            Self::BuiltinArgumentCountMismatch { builtin, expected } => {
                format!("{builtin} expects {expected}")
            }
            Self::BuiltinArgumentExpectationMismatch {
                builtin,
                expectation,
            } => {
                format!("{builtin} expects {expectation}")
            }
            Self::NullRequiresPointerType { actual } => {
                format!("@null expects a pointer type but got `{actual}`")
            }
            Self::BuiltinConversionNotAllowed {
                builtin,
                actual,
                target,
            } => {
                format!("{builtin} cannot convert `{actual}` to `{target}`")
            }
            Self::ThisRequiresTypeContainer => {
                "`@This()` is only valid inside a type container".to_string()
            }
            Self::InvalidImportPath => {
                "@import takes `std`, `builtin`, a package name, or a relative path that starts with `.` and ends with `.ysa`".to_string()
            }
            Self::UnknownPackage { name } => format!(
                "unknown package `{name}`; declare it as a dependency in build.ysa"
            ),
            Self::TopLevelMainReserved => {
                "top-level `main` is reserved for the program entry proc".to_string()
            }
            Self::TopLevelMainNotUnique => {
                "top-level `main` must be the unique program entry proc".to_string()
            }
            Self::TopLevelMainCannotBeComptime => {
                "top-level `main` cannot be a comptime proc".to_string()
            }
            Self::TopLevelMainCannotHaveComptimeParameters => {
                "top-level `main` cannot have comptime-only parameters".to_string()
            }
            Self::TopLevelMainReturnNotRuntime { actual } => {
                format!("top-level `main` must return a runtime value, got `{actual}`")
            }
            Self::ExpectedProcHeadAtIndex { index } => {
                format!("internal error: expected proc head at index {index}")
            }
            Self::ProcSyntaxIncomplete { action, proc_name } => match action {
                ProcSyntaxAction::Analyze => {
                    format!("could not analyze proc `{proc_name}` because its syntax is incomplete")
                }
                ProcSyntaxAction::Specialize => {
                    format!(
                        "could not specialize proc `{proc_name}` because its syntax is incomplete"
                    )
                }
            },
            Self::DeclarationSyntaxNotRegistered {
                declaration_kind,
                name,
            } => format!(
                "internal error: parsed {declaration_kind} declaration `{name}` was not registered"
            ),
            Self::SpecializationNotReified { specialization } => {
                format!(
                    "internal error: specialization `{specialization}` was not reified before body analysis"
                )
            }
            Self::MissingSourceGenericProc {
                source,
                specialization,
            } => {
                format!(
                    "internal error: missing source generic proc `{source}` for specialization `{specialization}`"
                )
            }
            Self::SpecializationRequestDidNotProduceProc => {
                "internal error: specialization request did not produce a proc".to_string()
            }
            Self::RecursiveStructLayout { struct_name } => {
                format!("recursive struct layout is not supported for `{struct_name}`")
            }
            Self::MissingStructLayoutDecl { struct_name } => {
                format!("missing struct declaration for layout `{struct_name}`")
            }
            Self::UnsupportedCLayoutField {
                struct_name,
                field_name,
            } => {
                format!("unsupported C layout for field `{field_name}` in struct `{struct_name}`")
            }
            Self::UnsupportedNativeCExternSignature { reason }
            | Self::InvalidReferenceLifetime { reason } => reason.clone(),
            Self::NativeBuildJsModuleUnsupported { module } => {
                format!(
                    "native builds do not support JavaScript module link requirements; `{module}` requires a JavaScript module dependency"
                )
            }
            Self::NativeLinkFileInvalid { path, reason } => {
                format!("cannot use native link file `{path}`: {reason}")
            }
            Self::GeneratedDeclarationCanonicalPathConflict { path } => {
                format!("generated declaration `{path}` conflicts with an existing canonical path")
            }
            Self::GeneratedStructIdConflict => {
                "generated struct conflicts with an existing declaration or container id"
                    .to_string()
            }
            Self::GeneratedConstDeclIdConflict => {
                "generated const conflicts with an existing declaration id".to_string()
            }
            Self::GeneratedProcDeclIdConflict => {
                "generated proc conflicts with an existing declaration id".to_string()
            }
            Self::GeneratedSpecializationMissingInstantiationKey => {
                "generated specialization is missing an instantiation key".to_string()
            }
            Self::GeneratedSpecializationPathMismatch { actual, expected } => {
                format!(
                    "generated specialization path `{actual}` does not match expected path `{expected}`"
                )
            }
            Self::GeneratedSpecializationHasComptimeParams => {
                "generated specialization cannot keep comptime-only parameters".to_string()
            }
            Self::GeneratedSpecializationUnsubstitutedTypeParams => {
                "generated specialization contains unsubstituted generic type parameters"
                    .to_string()
            }
            Self::GeneratedSpecializationDeclConflict { path } => {
                format!(
                    "generated specialization `{path}` conflicts with an existing generated declaration"
                )
            }
            Self::GeneratedSpecializationCanonicalPathConflict { path } => {
                format!(
                    "generated specialization `{path}` conflicts with an existing canonical path"
                )
            }
            Self::GeneratedSpecializationDeclIdConflict => {
                "generated specialization conflicts with an existing declaration id".to_string()
            }
            Self::GeneratedMemberTargetContainerMissing { container_id } => {
                format!("generated member target container `{container_id}` does not exist")
            }
            Self::UnknownComptimeProc { name } => {
                format!("unknown comptime proc `{name}`")
            }
            Self::ComptimeArgumentsCouldNotResolve { call } => {
                format!("could not resolve comptime arguments for `{call}`")
            }
            Self::ComptimeConstNotEvaluated { name, reason } => match reason {
                ComptimeConstFailure::UnsupportedExpression => format!(
                    "constant `{name}` calls a `comptime proc`, so it is evaluated at compile time, \
                     but its initializer uses an expression compile-time code cannot evaluate"
                ),
                ComptimeConstFailure::Failed => {
                    format!("could not evaluate constant `{name}` at compile time")
                }
                ComptimeConstFailure::UntypedStruct => format!(
                    "constant `{name}` evaluated to a struct value, but its struct type is not \
                     known here; declare the type, as in `{name} : Point : ...`"
                ),
                ComptimeConstFailure::Value(value) => format!(
                    "constant `{name}` evaluated to `{value}`, which a constant cannot hold; \
                     a constant holds a number, boolean, string, array, option, type, or \
                     tag variant without a payload"
                ),
            },
            Self::ComptimeProcCouldNotEvaluate { call } => {
                format!("could not evaluate comptime proc `{call}`")
            }
            Self::ComptimeProcCalledAtRuntime { name, return_type } => format!(
                "`{name}` is a compile-time procedure returning `{return_type}`, so only \
                 compile-time code can call it; call it from a `comptime proc` or from a \
                 constant declared outside any procedure, or make `{name}` a runtime procedure"
            ),
            Self::ComptimeProcReturnTypeRequired { call, actual } => {
                format!("comptime proc `{call}` returned `{actual}` where a struct type was required")
            }
            Self::ComptimeMatchNoArm => {
                "comptime match did not match any arm".to_string()
            }
            Self::LinkExpectsComptimeExpression => {
                "@link expects a comptime expression that the VM can evaluate".to_string()
            }
            Self::LinkResultTypeMismatch => {
                "@link expects a comptime `Link` or `LinkSet` result".to_string()
            }
            Self::CompileError { message } => format!("@compileError: {message}"),
            Self::UnknownComptimeBuiltin { name } => {
                format!("unknown comptime builtin `@{name}`")
            }
            Self::ComptimeFieldAccessUnsupported => {
                "comptime field access requires a module or struct value".to_string()
            }
            Self::UnknownModule { module } => format!("unknown module `{module}`"),
            Self::ModuleMemberMissing { module, member } => {
                format!("module `{module}` has no member `{member}`")
            }
            Self::ComptimeEqualityTypeMismatch => {
                "comptime equality comparisons require matching comptime values".to_string()
            }
            Self::AnonymousStructNestedItemUnsupported => {
                "generated anonymous structs currently only support nested `proc` and `const` items".to_string()
            }
            Self::NotCallable { actual } => format!("cannot call a value of type `{actual}`"),
            Self::SliceOfTemporaryArray => "only a fixed array stored in a binding, field, or element can be sliced; bind this value to a name first".to_string(),
            Self::ConstantNotReadableAtRuntime { name, actual } => format!(
                "module constant `{name}` of type `{actual}` cannot be read at runtime; only numbers, booleans, strings, and arrays, structs, tags, or options of them can"
            ),
            Self::UntypedSequence {
                name,
                actual,
                suggested,
            } => format!(
                "`{name}` holds untyped numbers (`{actual}`), which have no runtime type; declare its type, as in `{name} : {suggested} : ...`"
            ),
            Self::UnknownBuiltin { name, hint } => match hint {
                Some(hint) => format!("unknown builtin `@{name}`; {hint}"),
                None => format!("unknown builtin `@{name}`"),
            },
            Self::UnknownBuiltinTypeConstructor { name } => {
                format!("unknown builtin type constructor `@{name}`")
            }
            Self::MemCopyDestinationRequiresMutableSlice { actual } => {
                format!("@memCopy destination must be a mutable slice, got `{actual}`")
            }
            Self::MemCopyDestinationRequiresMutable => {
                "@memCopy destination must be mutable".to_string()
            }
            Self::MemCopySourceRequiresSlice { actual } => {
                format!("@memCopy source must be a slice, got `{actual}`")
            }
            Self::MemCopySliceStorageMismatch {
                builtin,
                destination,
                source,
            } => {
                format!(
                    "{builtin} requires matching slice storage types, got `{destination}` and `{source}`"
                )
            }
            Self::BuiltinIntegerArgumentTypeMismatch {
                builtin,
                argument,
                actual,
            } => {
                format!("{builtin} {argument} expects an integer value, got `{actual}`")
            }
            Self::BuiltinIntegerArgumentNegative { builtin, argument } => {
                format!("{builtin} {argument} cannot be negative")
            }
            Self::MemCopyOverlap { builtin } => {
                format!("{builtin} source and destination overlap; overlapping copies are not allowed")
            }
            Self::MemSetDestinationRequiresMutableSlice { actual } => {
                format!("@memSet destination must be a mutable slice, got `{actual}`")
            }
            Self::MemSetDestinationRequiresMutable => {
                "@memSet destination must be mutable".to_string()
            }
            Self::MemSetValueTypeMismatch { expected, actual } => {
                format!("@memSet value expects `{expected}`, got `{actual}`")
            }
            Self::UnknownBinding { name } => format!("unknown binding `{name}`"),
            Self::NonPointerDereference { actual } => {
                format!("cannot dereference non-pointer type `{actual}`")
            }
            Self::InvalidUnaryNegation { actual } => {
                format!("unary `-` requires a signed integer or float operand, got `{actual}`")
            }
            Self::LogicalNotRequiresBool { actual } => {
                format!("logical `not` requires `bool`, got `{actual}`")
            }
            Self::LogicalOperatorRequiresBool {
                operator,
                side,
                actual,
            } => format!(
                "logical `{operator}` requires `bool` operands, but the {side} operand is \
                 `{actual}`; compare explicitly (for example `value != 0`) to get a `bool`"
            ),
            Self::ArrayElementTypeMismatch { expected, actual } => {
                format!("array literal element expects `{expected}` but got `{actual}`")
            }
            Self::OptionSomeArgumentCountMismatch { actual } => {
                format!("`Some(...)` expects exactly one argument, got {actual}")
            }
            Self::TryErrorTypeMismatch {
                actual_error,
                return_error,
            } => {
                format!("`try` cannot return `{actual_error}` from a proc returning `{return_error}`")
            }
            Self::TryRequiresErrorUnionReturn => {
                "`try` requires the current proc to return `Error!T`".to_string()
            }
            Self::TryRequiresErrorUnion { actual } => {
                format!("`try` requires `Error!T`, got `{actual}`")
            }
            Self::OrElseRequiresOption { actual } => {
                format!("`orelse` requires `?T`, got `{actual}`")
            }
            Self::CatchRequiresErrorUnion { actual } => {
                format!("`catch` requires `Error!T`, got `{actual}`")
            }
            Self::CatchBlockMustGiveOrReturn => {
                "`catch` block must end every path with `give` or `return`".to_string()
            }
            Self::UnknownInferredMember { member } => {
                format!("unknown inferred member `.{member}`")
            }
            Self::AddressOfNonPlace => {
                "cannot take the address of a non-place expression".to_string()
            }
            Self::InvalidAsm { message } => {
                format!("invalid `@asm`: {message}")
            }
            Self::InvalidUnion { union, message } => {
                format!("invalid union `{union}`: {message}")
            }
            Self::InvalidIndexType { actual } => {
                format!("slice index expects an integer value, got `{actual}`")
            }
            Self::InvalidSliceRangeBound { bound, actual } => {
                format!(
                    "slice range {} expects an integer value, got `{actual}`",
                    (*bound).label()
                )
            }
            Self::NonSliceRangeTarget { actual } => {
                format!("cannot take a slice range from type `{actual}`")
            }
            Self::InvalidTagConstruction => {
                "tag construction requires `Type.variant{value}`".to_string()
            }
            Self::UnknownTagVariant { tag, variant } => {
                format!("tag `{tag}` has no variant `{variant}`")
            }
            Self::TagVariantUnexpectedPayload { tag, variant } => {
                format!("tag variant `{tag}.{variant}` has no payload; write `{tag}.{variant}` without braces")
            }
            Self::TagVariantPayloadTypeMismatch {
                tag,
                variant,
                expected,
                actual,
            } => {
                format!("tag variant `{tag}.{variant}` expects `{expected}` but got `{actual}`")
            }
            Self::TagVariantMissingPayload {
                tag,
                variant,
                expected,
            } => {
                format!("tag variant `{tag}.{variant}` expects `{expected}`; provide a payload")
            }
            Self::TagStructLiteralConstruction => {
                "tag value construction requires `Type.variant{value}`, not a struct literal"
                    .to_string()
            }
            Self::OpaqueOperation { name, operation } => {
                format!("opaque type `{name}` does not permit {operation}")
            }
            Self::InvalidStructLiteralTarget { actual } => {
                format!("struct value literals require a struct type, got `{actual}`")
            }
            Self::UnknownType { name } => {
                format!("unknown type `{name}`; no type with that name is visible here")
            }
            Self::UnknownStructType { name } => {
                format!("unknown struct type `{name}`")
            }
            Self::DuplicateStructField { field } => {
                format!("duplicate field `{field}` in struct value literal")
            }
            Self::UnknownStructField { structure, field } => {
                format!("struct `{structure}` has no field `{field}`")
            }
            Self::StructFieldTypeMismatch {
                field,
                expected,
                actual,
                guidance,
            } => render_type_mismatch_guidance(
                *guidance,
                expected,
                actual,
                format!("field `{field}` expects `{expected}` but got `{actual}`"),
            ),
            Self::MissingStructField { structure, field } => {
                format!("struct value literal for `{structure}` is missing field `{field}`")
            }
            Self::MissingTagValueField { tag, field } => {
                format!("tag `{tag}` has no value field `{field}`")
            }
            Self::MissingSliceField { field } => {
                format!("slice has no field `{field}`")
            }
            Self::MissingUnknownArrayField { field } => {
                format!(
                    "unknown-length array view `[*]T` has no field `{field}`; `[*]T` is not a pointer and only supports indexing"
                )
            }
            Self::MissingStringField { field } => {
                format!("string has no field `{field}`")
            }
            Self::NullableFieldAccess { nullable, field } => {
                format!(
                    "nullable `{nullable}` has no field `{field}`; handle it with `match` first"
                )
            }
            Self::NullableDereference { nullable_pointer } => {
                if *nullable_pointer {
                    "cannot dereference nullable pointer; handle `?T` with `match` first"
                        .to_string()
                } else {
                    "cannot dereference nullable value; handle `?T` with `match` first".to_string()
                }
            }
            Self::ModuleValueField { field } => {
                format!("module containers have no value field `{field}`")
            }
            Self::MissingTypeField { ty, field } => {
                format!("type `{ty}` has no field `{field}`")
            }
            Self::NotContainer { name } => {
                format!("`{name}` is not a container")
            }
            Self::UnknownContainer { name } => {
                format!("`{name}` is not a known container")
            }
            Self::NonIndexableType {
                actual,
                assignment_target,
            } => {
                if *assignment_target {
                    format!("cannot index type `{actual}` in assignment target")
                } else {
                    format!("cannot index type `{actual}`")
                }
            }
            Self::DuplicateMatchArm { pattern } => {
                format!("duplicate `{pattern}` match arm")
            }
            Self::ShadowedName {
                name,
                location,
                in_pattern: false,
                ..
            } => {
                format!("`{name}` shadows a declaration at {}:{}; use a different name", location.line, location.column)
            }
            Self::ShadowedName {
                name,
                location,
                in_pattern: true,
                ..
            } => format!(
                "match pattern `{name}` binds a new name, which shadows the declaration at {}:{}; to compare with `{name}`, bind another name and add a guard, as in `other if other == {name}`",
                location.line, location.column
            ),
            Self::ShadowedBuiltinType { name } => {
                format!("`{name}` shadows a primitive type; use a different name")
            }
            Self::DuplicatePatternBinding { name } => {
                format!("match pattern binds `{name}` more than once")
            }
            Self::UnreachableMatchArm { reason } => {
                format!("unreachable match arm: {reason}")
            }
            Self::InvalidVariantPattern { variant, actual } => {
                format!("variant pattern `.{variant}` is not compatible with `{actual}`")
            }
            Self::UnknownErrorVariant { variant } => {
                format!("error union has no variant `{variant}`")
            }
            Self::TagVariantPatternUnexpectedCapture { tag, variant } => {
                format!("tag variant `{tag}.{variant}` has no payload; use `.{variant}`")
            }
            Self::TagVariantPatternMissingCapture { tag, variant } => {
                format!(
                    "tag variant `{tag}.{variant}` requires a capture like `.{variant} |value|`"
                )
            }
            Self::OptionNonePatternMismatch { actual } => {
                format!("`None` match pattern is not compatible with `{actual}`")
            }
            Self::OptionSomePatternMismatch { actual } => {
                format!("`Some(...)` match pattern is not compatible with `{actual}`")
            }
            Self::IntPatternMismatch {
                value,
                actual,
                range: Some((min, max)),
            } => format!(
                "match pattern `{value}` does not fit in `{actual}`, whose values are {min} to {max}"
            ),
            Self::IntPatternMismatch {
                value,
                actual,
                range: None,
            } => format!("match pattern `{value}` is not compatible with `{actual}`"),
            Self::InvalidMatchRange { range } => {
                format!("match range `{range}` contains no values")
            }
            Self::BoolPatternMismatch { actual } => {
                format!("boolean match pattern is not compatible with `{actual}`")
            }
            Self::StringPatternMismatch { actual } => {
                format!("string match pattern is not compatible with `{actual}`")
            }
            Self::NonExhaustiveMatch => {
                "match must include `_` or be exhaustive for `bool`, `?T`, `Error!T`, or `tag`"
                    .to_string()
            }
            Self::InvalidForBindingCount { source } => match source {
                ForSourceKind::Slice => {
                    "slice `for` expects `|item|` or `|index, item|`".to_string()
                }
                ForSourceKind::Range => "range `for` expects exactly one binding".to_string(),
            },
            Self::InvalidForSource { actual } => {
                format!("`for` only accepts slices or ranges, got `{actual}`")
            }
            Self::ForRangeBoundsIncompatible { start, end } => {
                format!("`for` range bounds `{start}` and `{end}` are not compatible")
            }
            Self::ForRangeRequiresIntegerBounds { actual } => {
                format!("`for` ranges require integer bounds, got `{actual}`")
            }
            Self::ForRangeBoundsIncompatibleWithType { start, end, range } => {
                format!(
                    "`for` range bounds `{start}` and `{end}` are not compatible with `{range}`"
                )
            }
            Self::OrderedComparisonRequiresNumeric => {
                "ordered comparison operators require numeric operands".to_string()
            }
            Self::FloatOperatorRequiresFloat => {
                "float operators require floating-point operands; use integer operators for integers"
                    .to_string()
            }
            Self::IntegerArithmeticRequiresInteger => {
                "integer arithmetic operators require integer operands; use dot-suffixed operators for floats"
                    .to_string()
            }
            Self::OperatorOperandsUntyped => "operator operands could not be typed".to_string(),
            Self::OperatorOperandsIncompatible { left, right } => {
                format!("operator operands `{left}` and `{right}` are not compatible")
            }
            Self::WrappingOrBitwiseRequiresInteger => {
                "wrapping and bitwise operators require integer operands".to_string()
            }
            Self::ComparisonOperandsUntyped => {
                "comparison operands could not be typed".to_string()
            }
            Self::ComparisonOperandsIncompatible { left, right } => {
                format!("comparison operands `{left}` and `{right}` are not compatible")
            }
            Self::FloatComparisonRequiresFloat => {
                "float comparison operators require floating-point operands".to_string()
            }
            Self::PlainComparisonDoesNotCompareFloats => {
                "plain comparison operators do not compare floats; use dot-suffixed comparisons"
                    .to_string()
            }
            Self::ComparisonRequiresIntegerOrBool => {
                "comparison operators require integer operands or bool equality".to_string()
            }
            Self::ConstIntDivideByZero => {
                "divide by zero in compile-time constant".to_string()
            }
            Self::ConstIntModuloByZero => {
                "modulo by zero in compile-time constant".to_string()
            }
            Self::FloatOperationInConstInt => {
                "float operation cannot be evaluated as an integer constant".to_string()
            }
            Self::ConstIntOperationOverflowOrInvalid => {
                "compile-time integer operation overflowed or was invalid".to_string()
            }
            Self::InvalidAssignmentTarget { root, reason } => match reason {
                AssignmentTargetReason::NonReassignableRoot => {
                    format!(
                        "cannot reassign `{root}` because the binding is non-reassignable; declare it with `:=` or `: Type =` when reassignment is intended"
                    )
                }
                AssignmentTargetReason::NonMutableRoot => {
                    format!(
                        "cannot mutate through `{root}` because the binding is nonmut; use `{root} : mut Type = value` when field or index mutation is intended"
                    )
                }
                AssignmentTargetReason::ReadonlyView => {
                    format!(
                        "cannot assign through `{root}` because the referenced view is read-only; use a `mut` pointer, slice, or unknown-length array view"
                    )
                }
                AssignmentTargetReason::ImmutablePath => {
                    format!(
                        "cannot assign through `{root}`; declare the root as mutable or use a mutable pointer, slice, or unknown-length array view"
                    )
                }
            },
            Self::WhileConditionTypeMismatch { actual } => {
                format!("`while` condition must be `bool`, got `{actual}`")
            }
            Self::MatchGuardTypeMismatch { actual } => {
                format!("match guard must be `bool`, got `{actual}`")
            }
            Self::InvalidBuiltinUse { builtin, message } => {
                format!("invalid use of `@{builtin}`: {message}")
            }
            Self::BreakOutsideLoop => "`break` is only valid inside loops".to_string(),
            Self::ContinueOutsideLoop => "`continue` is only valid inside loops".to_string(),
            Self::UnknownLoopLabel { label, available } => {
                if available.is_empty() {
                    format!("no enclosing loop is named `{label}`")
                } else {
                    let names = available.join("`, `");
                    format!(
                        "no enclosing loop is named `{label}`; the enclosing labels are `{names}`"
                    )
                }
            }
            Self::GiveOutsideCatch => "`give` is only valid inside `catch` blocks".to_string(),
            Self::LocalStructType { name } => format!(
                "a struct type cannot be declared inside a runtime procedure; declare `{name}` at module level, or return the struct from a `comptime proc`"
            ),
            Self::VoidValue { usage } => match usage {
                VoidValueUse::Jump(keyword) => format!(
                    "a `void` call has no value to pass to `{keyword}`; call it as its own statement, then write a bare `{keyword}`"
                ),
                VoidValueUse::Binding(name) => format!(
                    "a `void` call has no value to bind to `{name}`; call it as its own statement"
                ),
                VoidValueUse::Discard => "a `void` call has no value to discard; call it as its own statement without `_ =`".to_string(),
                VoidValueUse::Operand => "a `void` call has no value to use here; call it as its own statement".to_string(),
            },
            Self::GiveTypeMismatch {
                expected,
                actual,
                guidance,
            } => render_type_mismatch_guidance(
                *guidance,
                expected,
                actual,
                format!("`give` expects `{expected}`. Found `{actual}` instead."),
            ),
            Self::BorrowConflict { conflict, .. } => match conflict {
                BorrowConflict::Arguments(first, second) => format!(
                    "arguments {first} and {second} borrow the same storage, and one of them mutably; pass storage that does not overlap"
                ),
                BorrowConflict::Overlap { holder, new_is_mutable: true } => format!(
                    "cannot borrow this storage mutably while `{holder}` borrows it; the borrow lasts until the last use of `{holder}`"
                ),
                BorrowConflict::Overlap { holder, new_is_mutable: false } => format!(
                    "cannot borrow this storage while `{holder}` borrows it mutably; the borrow lasts until the last use of `{holder}`"
                ),
                BorrowConflict::Write { owner, holder } => format!(
                    "cannot write `{owner}` while `{holder}` borrows it; the borrow lasts until the last use of `{holder}`"
                ),
                BorrowConflict::Read { owner, holder } => format!(
                    "cannot read `{owner}` while `{holder}` borrows it mutably; read through `{holder}`, or after its last use"
                ),
            },
            Self::UnhandledErrorUnionExpression { ty } => {
                format!("unhandled `{ty}`; use `try`, `catch`, or `match`")
            }
            Self::MissingReturn { expected } => {
                format!("procedure can reach the end without returning `{expected}`")
            }
            Self::UnreachableCode => "unreachable statement".to_string(),
            Self::DiscardedValue { actual } => {
                format!("unused value of type `{actual}`; explicitly discard it with `_ = expression`")
            }
            Self::ControlFlowInDefer { keyword } => {
                format!("`{keyword}` cannot transfer control from inside a deferred cleanup block")
            }
            Self::InvalidShiftCount { count, width } => {
                format!("shift count `{count}` is outside the valid range `0..{width}`")
            }
            Self::CallArgumentCountMismatch {
                callable,
                name,
                expected,
                actual,
            } => match callable {
                CallableKind::ExternProc => {
                    format!("extern proc expects {expected} arguments but got {actual}")
                }
                CallableKind::Proc => {
                    let name = name.as_deref().unwrap_or("<proc>");
                    format!("proc `{name}` expects {expected} arguments but got {actual}")
                }
                CallableKind::Method => {
                    let name = name.as_deref().unwrap_or("<method>");
                    format!("method `{name}` expects {expected} arguments but got {actual}")
                }
            },
            Self::RuntimeGenericRequiresTypeArgs { proc_name } => {
                format!(
                    "generic proc `{proc_name}` is runtime-reachable and requires concrete compile-time type arguments"
                )
            }
            Self::MissingContainerMember { container, member } => {
                format!("container `{container}` has no member `{member}`")
            }
            Self::MissingModuleMember { module, member } => match module {
                Some(module) => format!("module `{module}` has no member `{member}`"),
                None => format!("module has no member `{member}`"),
            },
            Self::PrivateDeclaration {
                module,
                declaration,
            } => format!(
                "declaration `{declaration}` is private to module `{module}`; add `pub` to its declaration to export it"
            ),
            Self::ProtocolMissingMethod {
                ty,
                protocol,
                method,
            } => {
                format!("type `{ty}` does not conform to `{protocol}`; missing method `{method}`")
            }
            Self::ProtocolMethodSignatureMismatch {
                ty,
                protocol,
                method,
            } => {
                format!(
                    "type `{ty}` does not conform to `{protocol}`; method `{method}` has an incompatible signature"
                )
            }
        }
    }
}
