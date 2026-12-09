//! Structured compiler diagnostics and source-location rendering.

use std::fmt;

pub mod assertion;
mod constructors;
mod kinds;

pub use kinds::*;

/// A half-open byte range in a source file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    /// Inclusive byte offset where the range begins.
    pub start: usize,
    /// Exclusive byte offset where the range ends.
    pub end: usize,
}

impl Span {
    /// Creates a source span from half-open byte offsets.
    #[must_use]
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

/// One-based line and column coordinates in a source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceLocation {
    /// One-based source line.
    pub line: usize,
    /// One-based UTF-8 character column.
    pub column: usize,
}

impl SourceLocation {
    /// Locates the position immediately after a valid UTF-8 source prefix.
    #[must_use]
    pub fn after_prefix(prefix: &str) -> Self {
        let mut location = Self { line: 1, column: 1 };
        for ch in prefix.chars() {
            if ch == '\n' {
                location.line += 1;
                location.column = 1;
            } else {
                location.column += 1;
            }
        }
        location
    }
}

/// Diagnostic severity used by compiler and editor clients.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Severity {
    /// A compilation-stopping error.
    Error,
    /// A non-fatal warning.
    Warning,
}

/// A structured compiler diagnostic with optional source provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Severity assigned to the diagnostic.
    pub severity: Severity,
    /// Machine-readable diagnostic category and payload.
    pub kind: DiagnosticKind,
    /// Pre-rendered concise message for protocol consumers.
    pub message: String,
    /// Source range associated with the diagnostic, when known.
    pub span: Option<Span>,
    /// Source path associated with the diagnostic, when known.
    pub source_path: Option<String>,
}

/// Machine-readable diagnostic categories emitted by the compiler pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiagnosticKind {
    /// Reports a feature that is unavailable for the selected target.
    UnsupportedTargetFeature {
        /// Target capability violation.
        message: String,
    },
    /// A semantic restriction selected by the build script was violated.
    BuildCheckViolation {
        /// Explanation with the selected check name.
        message: String,
    },
    /// Reports an invalid build-script entry point or returned graph.
    InvalidBuildScript {
        /// Build-script contract violation.
        message: String,
    },
    /// Reports malformed compiler MIR without terminating the compiler process.
    InvalidMir {
        /// Structural validation failure.
        message: String,
    },
    /// Reports an invalid explicit native export declaration.
    InvalidExport {
        /// Export contract violation.
        message: String,
    },
    /// Reports an invalid flags declaration or operation.
    InvalidFlags {
        /// Precise contract violation.
        message: String,
    },
    /// Reports an invalid tag representation.
    InvalidTag {
        /// Precise contract violation.
        message: String,
    },
    /// Reports parse error.
    ParseError {
        /// message information used to render this diagnostic.
        message: String,
    },
    /// A declaration reuses a compiler primitive type name.
    ShadowedBuiltinType {
        /// Primitive type name reused by the declaration.
        name: String,
    },
    /// A declaration hides another name in the same lexical environment.
    ShadowedName {
        /// The repeated name.
        name: String,
        /// Original declaration span in the same source file.
        previous: Span,
        /// Original declaration's line and character column.
        location: SourceLocation,
        /// Whether the new name is a match pattern binding.
        in_pattern: bool,
    },
    /// Reports return type mismatch.
    ReturnTypeMismatch {
        /// expected information used to render this diagnostic.
        expected: String,
        /// actual information used to render this diagnostic.
        actual: String,
        /// guidance information used to render this diagnostic.
        guidance: Option<TypeMismatchGuidance>,
    },
    /// Reports binding type mismatch.
    BindingTypeMismatch {
        /// binding information used to render this diagnostic.
        binding: String,
        /// expected information used to render this diagnostic.
        expected: String,
        /// actual information used to render this diagnostic.
        actual: String,
        /// guidance information used to render this diagnostic.
        guidance: Option<TypeMismatchGuidance>,
    },
    /// Reports assignment type mismatch.
    AssignmentTypeMismatch {
        /// expected information used to render this diagnostic.
        expected: String,
        /// actual information used to render this diagnostic.
        actual: String,
        /// guidance information used to render this diagnostic.
        guidance: Option<TypeMismatchGuidance>,
    },
    /// Reports or else fallback type mismatch.
    OrElseFallbackTypeMismatch {
        /// expected information used to render this diagnostic.
        expected: String,
        /// actual information used to render this diagnostic.
        actual: String,
        /// guidance information used to render this diagnostic.
        guidance: Option<TypeMismatchGuidance>,
    },
    /// Reports call argument type mismatch.
    CallArgumentTypeMismatch {
        /// parameter information used to render this diagnostic.
        parameter: String,
        /// expected information used to render this diagnostic.
        expected: String,
        /// actual information used to render this diagnostic.
        actual: String,
        /// guidance information used to render this diagnostic.
        guidance: Option<TypeMismatchGuidance>,
    },
    /// Reports protocol constraint requires type param.
    ProtocolConstraintRequiresTypeParam {
        /// protocol information used to render this diagnostic.
        protocol: String,
    },
    /// Reports unknown protocol.
    UnknownProtocol {
        /// protocol information used to render this diagnostic.
        protocol: String,
    },
    /// Reports const requires comptime value.
    ConstRequiresComptimeValue {
        /// name information used to render this diagnostic.
        name: String,
    },
    /// Reports runtime only value use.
    RuntimeOnlyValueUse {
        /// context information used to render this diagnostic.
        context: String,
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports builtin argument count mismatch.
    BuiltinArgumentCountMismatch {
        /// builtin information used to render this diagnostic.
        builtin: String,
        /// expected information used to render this diagnostic.
        expected: String,
    },
    /// Reports builtin argument expectation mismatch.
    BuiltinArgumentExpectationMismatch {
        /// builtin information used to render this diagnostic.
        builtin: String,
        /// expectation information used to render this diagnostic.
        expectation: String,
    },
    /// Reports null requires pointer type.
    NullRequiresPointerType {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports builtin conversion not allowed.
    BuiltinConversionNotAllowed {
        /// builtin information used to render this diagnostic.
        builtin: String,
        /// actual information used to render this diagnostic.
        actual: String,
        /// target information used to render this diagnostic.
        target: String,
    },
    /// Reports this requires type container.
    ThisRequiresTypeContainer,
    /// Reports invalid import path.
    InvalidImportPath,
    /// Reports a named import of a package the project does not declare.
    UnknownPackage {
        /// Package name the import requested.
        name: String,
    },
    /// Reports top level main reserved.
    TopLevelMainReserved,
    /// Reports top level main not unique.
    TopLevelMainNotUnique,
    /// Reports top level main cannot be comptime.
    TopLevelMainCannotBeComptime,
    /// Reports top level main cannot have comptime parameters.
    TopLevelMainCannotHaveComptimeParameters,
    /// Reports top level main return not runtime.
    TopLevelMainReturnNotRuntime {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports expected proc head at index.
    ExpectedProcHeadAtIndex {
        /// index information used to render this diagnostic.
        index: u32,
    },
    /// Reports proc syntax incomplete.
    ProcSyntaxIncomplete {
        /// action information used to render this diagnostic.
        action: ProcSyntaxAction,
        /// `proc_name` information used to render this diagnostic.
        proc_name: String,
    },
    /// Reports a parsed declaration that semantic declaration collection did not register.
    DeclarationSyntaxNotRegistered {
        /// Source declaration kind.
        declaration_kind: String,
        /// Source declaration name.
        name: String,
    },
    /// Reports specialization not reified.
    SpecializationNotReified {
        /// specialization information used to render this diagnostic.
        specialization: String,
    },
    /// Reports missing source generic proc.
    MissingSourceGenericProc {
        /// source information used to render this diagnostic.
        source: String,
        /// specialization information used to render this diagnostic.
        specialization: String,
    },
    /// Reports specialization request did not produce proc.
    SpecializationRequestDidNotProduceProc,
    /// Reports recursive struct layout.
    RecursiveStructLayout {
        /// `struct_name` information used to render this diagnostic.
        struct_name: String,
    },
    /// Reports missing struct layout decl.
    MissingStructLayoutDecl {
        /// `struct_name` information used to render this diagnostic.
        struct_name: String,
    },
    /// Reports unsupported clayout field.
    UnsupportedCLayoutField {
        /// `struct_name` information used to render this diagnostic.
        struct_name: String,
        /// `field_name` information used to render this diagnostic.
        field_name: String,
    },
    /// Reports unsupported native cextern signature.
    UnsupportedNativeCExternSignature {
        /// reason information used to render this diagnostic.
        reason: String,
    },
    /// Reports native build js module unsupported.
    NativeBuildJsModuleUnsupported {
        /// module information used to render this diagnostic.
        module: String,
    },
    /// Reports an invalid source-declared native link file.
    NativeLinkFileInvalid {
        /// Declared path.
        path: String,
        /// Validation or resolution failure.
        reason: String,
    },
    /// Reports generated declaration canonical path conflict.
    GeneratedDeclarationCanonicalPathConflict {
        /// path information used to render this diagnostic.
        path: String,
    },
    /// Reports generated struct id conflict.
    GeneratedStructIdConflict,
    /// Reports generated const decl id conflict.
    GeneratedConstDeclIdConflict,
    /// Reports generated proc decl id conflict.
    GeneratedProcDeclIdConflict,
    /// Reports generated specialization missing instantiation key.
    GeneratedSpecializationMissingInstantiationKey,
    /// Reports generated specialization path mismatch.
    GeneratedSpecializationPathMismatch {
        /// actual information used to render this diagnostic.
        actual: String,
        /// expected information used to render this diagnostic.
        expected: String,
    },
    /// Reports generated specialization has comptime params.
    GeneratedSpecializationHasComptimeParams,
    /// Reports generated specialization unsubstituted type params.
    GeneratedSpecializationUnsubstitutedTypeParams,
    /// Reports generated specialization decl conflict.
    GeneratedSpecializationDeclConflict {
        /// path information used to render this diagnostic.
        path: String,
    },
    /// Reports generated specialization canonical path conflict.
    GeneratedSpecializationCanonicalPathConflict {
        /// path information used to render this diagnostic.
        path: String,
    },
    /// Reports generated specialization decl id conflict.
    GeneratedSpecializationDeclIdConflict,
    /// Reports generated member target container missing.
    GeneratedMemberTargetContainerMissing {
        /// `container_id` information used to render this diagnostic.
        container_id: u32,
    },
    /// Reports unknown comptime proc.
    UnknownComptimeProc {
        /// name information used to render this diagnostic.
        name: String,
    },
    /// Reports comptime arguments could not resolve.
    ComptimeArgumentsCouldNotResolve {
        /// call information used to render this diagnostic.
        call: String,
    },
    /// Reports a constant whose compile-time initializer could not be evaluated.
    ComptimeConstNotEvaluated {
        /// The constant's name.
        name: String,
        /// Why evaluation stopped.
        reason: ComptimeConstFailure,
    },
    /// Reports comptime proc could not evaluate.
    ComptimeProcCouldNotEvaluate {
        /// call information used to render this diagnostic.
        call: String,
    },
    /// Reports comptime proc return type required.
    /// Reports a runtime call to a compile-time procedure whose result is a runtime value.
    ComptimeProcCalledAtRuntime {
        /// The called procedure.
        name: String,
        /// Its return type.
        return_type: String,
    },
    /// Reports comptime proc return type required.
    ComptimeProcReturnTypeRequired {
        /// call information used to render this diagnostic.
        call: String,
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports comptime match no arm.
    ComptimeMatchNoArm,
    /// Reports link expects comptime expression.
    LinkExpectsComptimeExpression,
    /// Reports link result type mismatch.
    LinkResultTypeMismatch,
    /// Reports compile error.
    CompileError {
        /// message information used to render this diagnostic.
        message: String,
    },
    /// Reports unknown comptime builtin.
    UnknownComptimeBuiltin {
        /// name information used to render this diagnostic.
        name: String,
    },
    /// Reports comptime field access unsupported.
    ComptimeFieldAccessUnsupported,
    /// Reports unknown module.
    UnknownModule {
        /// module information used to render this diagnostic.
        module: String,
    },
    /// Reports module member missing.
    ModuleMemberMissing {
        /// module information used to render this diagnostic.
        module: String,
        /// member information used to render this diagnostic.
        member: String,
    },
    /// Reports comptime equality type mismatch.
    ComptimeEqualityTypeMismatch,
    /// Reports anonymous struct nested item unsupported.
    AnonymousStructNestedItemUnsupported,
    /// Reports a range slice of a fixed array that has no storage of its own.
    SliceOfTemporaryArray,
    /// Reports a runtime read of a module constant whose value has no runtime form.
    ConstantNotReadableAtRuntime {
        /// Name of the constant.
        name: String,
        /// Display form of the constant's type.
        actual: String,
    },
    /// Reports a binding or constant whose sequence holds only untyped numbers.
    UntypedSequence {
        /// Name of the binding or constant.
        name: String,
        /// Display form of the inferred untyped type.
        actual: String,
        /// Display form of a concrete type the author can declare.
        suggested: String,
    },
    /// Reports a call whose callee is a value that cannot be called.
    NotCallable {
        /// Display form of the callee's type.
        actual: String,
    },
    /// Reports a `@name` that is not a builtin.
    UnknownBuiltin {
        /// Name written after `@`.
        name: String,
        /// How to fix the name, when one is known.
        hint: Option<String>,
    },
    /// Reports unknown builtin type constructor.
    UnknownBuiltinTypeConstructor {
        /// name information used to render this diagnostic.
        name: String,
    },
    /// Reports mem copy destination requires mutable slice.
    MemCopyDestinationRequiresMutableSlice {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports mem copy destination requires mutable.
    MemCopyDestinationRequiresMutable,
    /// Reports mem copy source requires slice.
    MemCopySourceRequiresSlice {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports mem copy slice storage mismatch.
    MemCopySliceStorageMismatch {
        /// builtin information used to render this diagnostic.
        builtin: String,
        /// destination information used to render this diagnostic.
        destination: String,
        /// source information used to render this diagnostic.
        source: String,
    },
    /// Reports builtin integer argument type mismatch.
    BuiltinIntegerArgumentTypeMismatch {
        /// builtin information used to render this diagnostic.
        builtin: String,
        /// argument information used to render this diagnostic.
        argument: String,
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports builtin integer argument negative.
    BuiltinIntegerArgumentNegative {
        /// builtin information used to render this diagnostic.
        builtin: String,
        /// argument information used to render this diagnostic.
        argument: String,
    },
    /// Reports mem copy overlap.
    MemCopyOverlap {
        /// builtin information used to render this diagnostic.
        builtin: String,
    },
    /// Reports mem set destination requires mutable slice.
    MemSetDestinationRequiresMutableSlice {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports mem set destination requires mutable.
    MemSetDestinationRequiresMutable,
    /// Reports mem set value type mismatch.
    MemSetValueTypeMismatch {
        /// expected information used to render this diagnostic.
        expected: String,
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports unknown binding.
    UnknownBinding {
        /// name information used to render this diagnostic.
        name: String,
    },
    /// Reports non pointer dereference.
    NonPointerDereference {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports unary `-` on an operand that is not a signed integer or a float.
    InvalidUnaryNegation {
        /// The operand type.
        actual: String,
    },
    /// Reports logical not requires bool.
    LogicalNotRequiresBool {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports a non-`bool` operand of `and` / `or`.
    LogicalOperatorRequiresBool {
        /// Operator keyword (`and` or `or`).
        operator: String,
        /// Which operand is wrong (`left` or `right`).
        side: String,
        /// Type found for that operand.
        actual: String,
    },
    /// Reports array element type mismatch.
    ArrayElementTypeMismatch {
        /// expected information used to render this diagnostic.
        expected: String,
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports option some argument count mismatch.
    OptionSomeArgumentCountMismatch {
        /// actual information used to render this diagnostic.
        actual: usize,
    },
    /// Reports try error type mismatch.
    TryErrorTypeMismatch {
        /// `actual_error` information used to render this diagnostic.
        actual_error: String,
        /// `return_error` information used to render this diagnostic.
        return_error: String,
    },
    /// Reports try requires error union return.
    TryRequiresErrorUnionReturn,
    /// Reports try requires error union.
    TryRequiresErrorUnion {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports or else requires option.
    OrElseRequiresOption {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports catch requires error union.
    CatchRequiresErrorUnion {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports catch block must give or return.
    CatchBlockMustGiveOrReturn,
    /// Reports unknown inferred member.
    UnknownInferredMember {
        /// member information used to render this diagnostic.
        member: String,
    },
    /// Reports address of non place.
    AddressOfNonPlace,
    /// Reports invalid index type.
    InvalidIndexType {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports invalid slice range bound.
    InvalidSliceRangeBound {
        /// bound information used to render this diagnostic.
        bound: SliceRangeBound,
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports non slice range target.
    NonSliceRangeTarget {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports invalid tag construction.
    InvalidTagConstruction,
    /// Reports unknown tag variant.
    UnknownTagVariant {
        /// tag information used to render this diagnostic.
        tag: String,
        /// variant information used to render this diagnostic.
        variant: String,
    },
    /// Reports tag variant unexpected payload.
    TagVariantUnexpectedPayload {
        /// tag information used to render this diagnostic.
        tag: String,
        /// variant information used to render this diagnostic.
        variant: String,
    },
    /// Reports tag variant payload type mismatch.
    TagVariantPayloadTypeMismatch {
        /// tag information used to render this diagnostic.
        tag: String,
        /// variant information used to render this diagnostic.
        variant: String,
        /// expected information used to render this diagnostic.
        expected: String,
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports tag variant missing payload.
    TagVariantMissingPayload {
        /// tag information used to render this diagnostic.
        tag: String,
        /// variant information used to render this diagnostic.
        variant: String,
        /// expected information used to render this diagnostic.
        expected: String,
    },
    /// Reports tag struct literal construction.
    TagStructLiteralConstruction,
    /// Reports an operation that requires an opaque handle's hidden representation.
    OpaqueOperation {
        /// Opaque type name.
        name: String,
        /// Rejected operation.
        operation: String,
    },
    /// Reports invalid struct literal target.
    InvalidStructLiteralTarget {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports a type name that names nothing visible where it is written.
    UnknownType {
        /// The name as written.
        name: String,
    },
    /// Reports unknown struct type.
    UnknownStructType {
        /// name information used to render this diagnostic.
        name: String,
    },
    /// Reports duplicate struct field.
    DuplicateStructField {
        /// field information used to render this diagnostic.
        field: String,
    },
    /// Reports unknown struct field.
    UnknownStructField {
        /// structure information used to render this diagnostic.
        structure: String,
        /// field information used to render this diagnostic.
        field: String,
    },
    /// Reports struct field type mismatch.
    StructFieldTypeMismatch {
        /// field information used to render this diagnostic.
        field: String,
        /// expected information used to render this diagnostic.
        expected: String,
        /// actual information used to render this diagnostic.
        actual: String,
        /// Optional actionable guidance for the mismatch.
        guidance: Option<TypeMismatchGuidance>,
    },
    /// Reports missing struct field.
    MissingStructField {
        /// structure information used to render this diagnostic.
        structure: String,
        /// field information used to render this diagnostic.
        field: String,
    },
    /// Reports missing tag value field.
    MissingTagValueField {
        /// tag information used to render this diagnostic.
        tag: String,
        /// field information used to render this diagnostic.
        field: String,
    },
    /// Reports missing slice field.
    MissingSliceField {
        /// field information used to render this diagnostic.
        field: String,
    },
    /// Reports missing unknown array field.
    MissingUnknownArrayField {
        /// field information used to render this diagnostic.
        field: String,
    },
    /// Reports missing string field.
    MissingStringField {
        /// field information used to render this diagnostic.
        field: String,
    },
    /// Reports nullable field access.
    NullableFieldAccess {
        /// nullable information used to render this diagnostic.
        nullable: String,
        /// field information used to render this diagnostic.
        field: String,
    },
    /// Reports nullable dereference.
    NullableDereference {
        /// `nullable_pointer` information used to render this diagnostic.
        nullable_pointer: bool,
    },
    /// Reports module value field.
    ModuleValueField {
        /// field information used to render this diagnostic.
        field: String,
    },
    /// Reports missing type field.
    MissingTypeField {
        /// ty information used to render this diagnostic.
        ty: String,
        /// field information used to render this diagnostic.
        field: String,
    },
    /// Reports not container.
    NotContainer {
        /// name information used to render this diagnostic.
        name: String,
    },
    /// Reports unknown container.
    UnknownContainer {
        /// name information used to render this diagnostic.
        name: String,
    },
    /// Reports non indexable type.
    NonIndexableType {
        /// actual information used to render this diagnostic.
        actual: String,
        /// `assignment_target` information used to render this diagnostic.
        assignment_target: bool,
    },
    /// Reports duplicate match arm.
    DuplicateMatchArm {
        /// pattern information used to render this diagnostic.
        pattern: String,
    },
    /// Reports a name bound more than once by one recursive pattern.
    DuplicatePatternBinding {
        /// Repeated binding name.
        name: String,
    },
    /// Reports a match arm that a previous arm already covers.
    UnreachableMatchArm {
        /// explanation of which previous coverage makes this arm unreachable.
        reason: String,
    },
    /// Reports invalid variant pattern.
    InvalidVariantPattern {
        /// variant information used to render this diagnostic.
        variant: String,
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports unknown error variant.
    UnknownErrorVariant {
        /// variant information used to render this diagnostic.
        variant: String,
    },
    /// Reports tag variant pattern unexpected capture.
    TagVariantPatternUnexpectedCapture {
        /// tag information used to render this diagnostic.
        tag: String,
        /// variant information used to render this diagnostic.
        variant: String,
    },
    /// Reports tag variant pattern missing capture.
    TagVariantPatternMissingCapture {
        /// tag information used to render this diagnostic.
        tag: String,
        /// variant information used to render this diagnostic.
        variant: String,
    },
    /// Reports option none pattern mismatch.
    OptionNonePatternMismatch {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports option some pattern mismatch.
    OptionSomePatternMismatch {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports int pattern mismatch.
    IntPatternMismatch {
        /// value information used to render this diagnostic.
        value: i128,
        /// actual information used to render this diagnostic.
        actual: String,
        /// The smallest and largest value of `actual` when it is an integer type.
        range: Option<(i128, i128)>,
    },
    /// Reports an empty or reversed integer match range.
    InvalidMatchRange {
        /// Human-readable range spelling.
        range: String,
    },
    /// Reports bool pattern mismatch.
    BoolPatternMismatch {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports string pattern mismatch.
    StringPatternMismatch {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports non exhaustive match.
    NonExhaustiveMatch,
    /// Reports invalid for binding count.
    InvalidForBindingCount {
        /// source information used to render this diagnostic.
        source: ForSourceKind,
    },
    /// Reports invalid for source.
    InvalidForSource {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports for range bounds incompatible.
    ForRangeBoundsIncompatible {
        /// start information used to render this diagnostic.
        start: String,
        /// end information used to render this diagnostic.
        end: String,
    },
    /// Reports for range requires integer bounds.
    ForRangeRequiresIntegerBounds {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports for range bounds incompatible with type.
    ForRangeBoundsIncompatibleWithType {
        /// start information used to render this diagnostic.
        start: String,
        /// end information used to render this diagnostic.
        end: String,
        /// range information used to render this diagnostic.
        range: String,
    },
    /// Reports ordered comparison requires numeric.
    OrderedComparisonRequiresNumeric,
    /// Reports float operator requires float.
    FloatOperatorRequiresFloat,
    /// Reports integer arithmetic requires integer.
    IntegerArithmeticRequiresInteger,
    /// Reports operator operands untyped.
    OperatorOperandsUntyped,
    /// Reports operator operands incompatible.
    OperatorOperandsIncompatible {
        /// left information used to render this diagnostic.
        left: String,
        /// right information used to render this diagnostic.
        right: String,
    },
    /// Reports wrapping or bitwise requires integer.
    WrappingOrBitwiseRequiresInteger,
    /// Reports comparison operands untyped.
    ComparisonOperandsUntyped,
    /// Reports comparison operands incompatible.
    ComparisonOperandsIncompatible {
        /// left information used to render this diagnostic.
        left: String,
        /// right information used to render this diagnostic.
        right: String,
    },
    /// Reports float comparison requires float.
    FloatComparisonRequiresFloat,
    /// Reports plain comparison does not compare floats.
    PlainComparisonDoesNotCompareFloats,
    /// Reports comparison requires integer or bool.
    ComparisonRequiresIntegerOrBool,
    /// Reports const int divide by zero.
    ConstIntDivideByZero,
    /// Reports const int modulo by zero.
    ConstIntModuloByZero,
    /// Reports float operation in const int.
    FloatOperationInConstInt,
    /// Reports const int operation overflow or invalid.
    ConstIntOperationOverflowOrInvalid,
    /// Reports invalid assignment target.
    InvalidAssignmentTarget {
        /// root information used to render this diagnostic.
        root: String,
        /// reason information used to render this diagnostic.
        reason: AssignmentTargetReason,
    },
    /// Reports while condition type mismatch.
    WhileConditionTypeMismatch {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports a non-boolean match guard.
    MatchGuardTypeMismatch {
        /// Actual guard type.
        actual: String,
    },
    /// Reports an invalid inline-assembly statement.
    InvalidAsm {
        /// What was invalid about the statement.
        message: String,
    },
    /// Reports an invalid untagged-union declaration or use.
    InvalidUnion {
        /// The union name involved.
        union: String,
        /// What was invalid about the declaration or use.
        message: String,
    },
    /// Reports an invalid use of a compiler builtin.
    InvalidBuiltinUse {
        /// The builtin name that was used incorrectly.
        builtin: String,
        /// What was wrong with the use.
        message: String,
    },
    /// Reports break outside loop.
    BreakOutsideLoop,
    /// Reports continue outside loop.
    ContinueOutsideLoop,
    /// Reports a labeled break or continue with no enclosing loop of that name.
    UnknownLoopLabel {
        /// The label name that was written.
        label: String,
        /// Names of enclosing labeled loops, innermost first.
        available: Vec<String>,
    },
    /// Reports give outside catch.
    GiveOutsideCatch,
    /// Reports a struct type declared in the body of a runtime procedure.
    LocalStructType {
        /// The local constant the struct type was bound to.
        name: String,
    },
    /// Reports a `void` call used as a value instead of as a statement.
    VoidValue {
        /// Where the call's value was used.
        usage: VoidValueUse,
    },
    /// Reports give type mismatch.
    GiveTypeMismatch {
        /// expected information used to render this diagnostic.
        expected: String,
        /// actual information used to render this diagnostic.
        actual: String,
        /// guidance information used to render this diagnostic.
        guidance: Option<TypeMismatchGuidance>,
    },
    /// Reports a reference that can outlive its storage.
    InvalidReferenceLifetime {
        /// Precise lifetime rule that was violated.
        reason: String,
    },
    /// Reports incompatible simultaneously-live reference access.
    BorrowConflict {
        /// The access that conflicts with a live borrow.
        conflict: BorrowConflict,
        /// Source span where the earlier borrow was created.
        borrowed_at: Span,
    },
    /// Reports unhandled error union expression.
    UnhandledErrorUnionExpression {
        /// ty information used to render this diagnostic.
        ty: String,
    },
    /// Reports missing return.
    MissingReturn {
        /// expected information used to render this diagnostic.
        expected: String,
    },
    /// Reports unreachable code.
    UnreachableCode,
    /// Reports discarded value.
    DiscardedValue {
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports control flow in defer.
    ControlFlowInDefer {
        /// keyword information used to render this diagnostic.
        keyword: String,
    },
    /// Reports invalid shift count.
    InvalidShiftCount {
        /// count information used to render this diagnostic.
        count: i64,
        /// width information used to render this diagnostic.
        width: u32,
    },
    /// Reports call argument count mismatch.
    CallArgumentCountMismatch {
        /// callable information used to render this diagnostic.
        callable: CallableKind,
        /// name information used to render this diagnostic.
        name: Option<String>,
        /// expected information used to render this diagnostic.
        expected: usize,
        /// actual information used to render this diagnostic.
        actual: usize,
    },
    /// Reports runtime generic requires type args.
    RuntimeGenericRequiresTypeArgs {
        /// `proc_name` information used to render this diagnostic.
        proc_name: String,
    },
    /// Reports missing container member.
    MissingContainerMember {
        /// container information used to render this diagnostic.
        container: String,
        /// member information used to render this diagnostic.
        member: String,
    },
    /// Reports missing module member.
    MissingModuleMember {
        /// module information used to render this diagnostic.
        module: Option<String>,
        /// member information used to render this diagnostic.
        member: String,
    },
    /// Reports an attempt to use a declaration outside its defining module.
    PrivateDeclaration {
        /// Defining module display name.
        module: String,
        /// Declaration name.
        declaration: String,
    },
    /// Reports protocol missing method.
    ProtocolMissingMethod {
        /// ty information used to render this diagnostic.
        ty: String,
        /// protocol information used to render this diagnostic.
        protocol: String,
        /// method information used to render this diagnostic.
        method: String,
    },
    /// Reports protocol method signature mismatch.
    ProtocolMethodSignatureMismatch {
        /// ty information used to render this diagnostic.
        ty: String,
        /// protocol information used to render this diagnostic.
        protocol: String,
        /// method information used to render this diagnostic.
        method: String,
    },
}

/// Source text and path used to translate byte spans into display locations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    /// Display path of the source file.
    pub path: String,
    /// UTF-8 source contents.
    pub text: String,
    line_starts: Vec<usize>,
}

impl SourceFile {
    /// Creates source-location context for diagnostic rendering.
    #[must_use]
    pub fn new(path: impl Into<String>, text: impl Into<String>) -> Self {
        let text = text.into();
        let mut line_starts = vec![0];
        line_starts.extend(
            text.bytes()
                .enumerate()
                .filter_map(|(index, byte)| (byte == b'\n').then_some(index + 1)),
        );
        Self {
            path: path.into(),
            text,
            line_starts,
        }
    }

    /// Converts a byte offset to a one-based source location.
    #[must_use]
    pub fn line_col(&self, offset: usize) -> SourceLocation {
        let mut clamped = offset.min(self.text.len());
        while !self.text.is_char_boundary(clamped) {
            clamped -= 1;
        }
        let line = self.line_starts.partition_point(|start| *start <= clamped);
        SourceLocation {
            line,
            column: self.text[self.line_starts[line - 1]..clamped]
                .chars()
                .count()
                + 1,
        }
    }

    /// Formats the start of a span as `path:line:column`.
    #[must_use]
    pub fn display_span(&self, span: Span) -> String {
        let start = self.line_col(span.start);
        format!("{}:{}:{}", self.path, start.line, start.column)
    }

    /// Returns a one-based source line without its line terminator.
    #[must_use]
    pub fn line_text(&self, line_number: usize) -> Option<&str> {
        self.text.lines().nth(line_number.saturating_sub(1))
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.span {
            Some(span) => write!(
                f,
                "{:?} [{}..{}]: {}",
                self.severity, span.start, span.end, self.message
            ),
            None => write!(f, "{:?}: {}", self.severity, self.message),
        }
    }
}

impl Diagnostic {
    /// Attaches a source path when the diagnostic does not already have one.
    #[must_use]
    pub fn with_source_path(mut self, source_path: impl Into<String>) -> Self {
        if self.source_path.is_none() {
            self.source_path = Some(source_path.into());
        }
        self
    }

    /// Renders this diagnostic with source coordinates and a caret annotation.
    #[must_use]
    pub fn render(&self, source: &SourceFile) -> String {
        match self.span {
            Some(span) => {
                let location = source.line_col(span.start);
                let line = source.line_text(location.line).unwrap_or("");
                let caret_width = span
                    .end
                    .saturating_sub(span.start)
                    .max(1)
                    .min(line.chars().count().max(1));
                let caret_indent = " ".repeat(location.column.saturating_sub(1));
                let caret_marks = "^".repeat(caret_width);
                format!(
                    "{path}:{line_no}:{column}: {severity}: {message}\n{line_no:>4} | {source_line}\n     | {indent}{carets}",
                    path = self.source_path.as_deref().unwrap_or(&source.path),
                    line_no = location.line,
                    column = location.column,
                    severity = self.severity.label(),
                    message = self.message,
                    source_line = line,
                    indent = caret_indent,
                    carets = caret_marks,
                )
            }
            None => format!("{}: {}", self.severity.label(), self.message),
        }
    }
}

impl Severity {
    /// Returns the lowercase protocol label for this severity.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Diagnostic, SourceFile, Span};

    #[test]
    fn source_file_maps_offsets_to_line_and_column() {
        let source = SourceFile::new("test.ysa", "a\nbc\ndef");
        assert_eq!(source.line_col(0).line, 1);
        assert_eq!(source.line_col(0).column, 1);
        assert_eq!(source.line_col(2).line, 2);
        assert_eq!(source.line_col(2).column, 1);
        assert_eq!(source.line_col(5).line, 3);
        assert_eq!(source.line_col(5).column, 1);
    }

    #[test]
    fn diagnostic_renders_with_source_location() {
        let source = SourceFile::new("test.ysa", "alpha\nbeta\n");
        let diagnostic = Diagnostic::parse_error("overflowed", Some(Span::new(6, 10)));
        assert_eq!(
            diagnostic.render(&source),
            "test.ysa:2:1: error: overflowed\n   2 | beta\n     | ^^^^"
        );
    }
}

#[cfg(test)]
mod source_position_tests {
    use super::{SourceFile, SourceLocation};
    #[test]
    fn source_positions_handle_unicode_boundaries_and_out_of_range_offsets() {
        let source = SourceFile::new("unicode.ysa", "a\n😀x\n");
        for (offset, line, column) in [
            (0, 1, 1),
            (2, 2, 1),
            (3, 2, 1),
            (6, 2, 2),
            (7, 2, 3),
            (usize::MAX, 3, 1),
        ] {
            assert_eq!(source.line_col(offset), SourceLocation { line, column });
        }
    }
}
