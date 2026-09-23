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
    /// Reports create alloc cannot create gc allocator.
    CreateAllocCannotCreateGcAllocator,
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
    /// Reports allocator cannot allocate comptime only.
    AllocatorCannotAllocateComptimeOnly {
        /// builtin information used to render this diagnostic.
        builtin: String,
        /// actual information used to render this diagnostic.
        actual: String,
    },
    /// Reports allocator unsupported operation.
    AllocatorUnsupportedOperation {
        /// builtin information used to render this diagnostic.
        builtin: String,
        /// allocator information used to render this diagnostic.
        allocator: String,
    },
    /// Reports allocator value mismatch.
    AllocatorValueMismatch {
        /// builtin information used to render this diagnostic.
        builtin: String,
        /// allocator information used to render this diagnostic.
        allocator: String,
        /// `value_allocator` information used to render this diagnostic.
        value_allocator: String,
    },
    /// Reports allocator free unsupported.
    AllocatorFreeUnsupported {
        /// supported information used to render this diagnostic.
        supported: String,
    },
    /// Reports allocator free requires pointer or slice.
    AllocatorFreeRequiresPointerOrSlice,
    /// Reports this requires type container.
    ThisRequiresTypeContainer,
    /// Reports invalid import path.
    InvalidImportPath,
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
    /// Reports struct field stack allocated reference.
    StructFieldStackAllocatedReference {
        /// allocator information used to render this diagnostic.
        allocator: String,
    },
    /// Reports proc return stack allocated reference.
    ProcReturnStackAllocatedReference {
        /// allocator information used to render this diagnostic.
        allocator: String,
    },
    /// Reports proc param stack allocated reference.
    ProcParamStackAllocatedReference {
        /// allocator information used to render this diagnostic.
        allocator: String,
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
    /// Reports comptime proc could not evaluate.
    ComptimeProcCouldNotEvaluate {
        /// call information used to render this diagnostic.
        call: String,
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
    /// Reports legacy link system library builtin.
    LegacyLinkSystemLibraryBuiltin,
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
    /// Reports invalid unary negation.
    InvalidUnaryNegation,
    /// Reports logical not requires bool.
    LogicalNotRequiresBool {
        /// actual information used to render this diagnostic.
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
    /// Reports allocator policy needs context.
    AllocatorPolicyNeedsContext {
        /// policy information used to render this diagnostic.
        policy: String,
    },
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
    /// Reports give type mismatch.
    GiveTypeMismatch {
        /// expected information used to render this diagnostic.
        expected: String,
        /// actual information used to render this diagnostic.
        actual: String,
        /// guidance information used to render this diagnostic.
        guidance: Option<TypeMismatchGuidance>,
    },
    /// Reports return stack allocated reference.
    ReturnStackAllocatedReference {
        /// allocator information used to render this diagnostic.
        allocator: String,
    },
    /// Reports a reference that can outlive its storage.
    InvalidReferenceLifetime {
        /// Precise lifetime rule that was violated.
        reason: String,
        /// Source span where the reference origin was created.
        origin: Span,
    },
    /// Reports incompatible simultaneously-live reference access.
    BorrowConflict {
        /// Precise access conflict.
        reason: String,
        /// Source span where the earlier borrow was created.
        borrowed_at: Span,
    },
    /// Reports access through an explicitly invalidated allocation reference.
    UseAfterInvalidation {
        /// Operation that invalidated the allocation.
        operation: String,
        /// Source span of the invalidating operation.
        invalidated_at: Span,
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
}

impl SourceFile {
    /// Creates source-location context for diagnostic rendering.
    #[must_use]
    pub fn new(path: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            text: text.into(),
        }
    }

    /// Converts a byte offset to a one-based source location.
    #[must_use]
    pub fn line_col(&self, offset: usize) -> SourceLocation {
        let clamped = offset.min(self.text.len());
        SourceLocation::after_prefix(&self.text[..clamped])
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
    use super::{Diagnostic, ProcSyntaxAction, SourceFile, Span};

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

    #[test]
    fn structured_module_diagnostics_preserve_rendered_messages() {
        assert_eq!(
            Diagnostic::protocol_constraint_requires_type_param("Writer", None).message,
            "`@conforms(Writer)` can only be used as a `type` parameter"
        );
        assert_eq!(
            Diagnostic::unknown_protocol("Missing", None).message,
            "unknown protocol `Missing`"
        );
        assert_eq!(
            Diagnostic::const_requires_comptime_value("bad_const", None).message,
            "`bad_const` must be initialized with a comptime value"
        );
        assert_eq!(
            Diagnostic::runtime_only_value_use(
                "expression statements must be runtime-lowerable",
                "module",
                None,
            )
            .message,
            "expression statements must be runtime-lowerable; got compile-time-only `module`"
        );
    }

    #[test]
    fn structured_driver_diagnostics_preserve_rendered_messages() {
        assert_eq!(
            Diagnostic::unsupported_native_c_extern_signature(
                "native C extern proc parameters cannot use `string`",
                None,
            )
            .message,
            "native C extern proc parameters cannot use `string`"
        );
        assert_eq!(
            Diagnostic::native_build_js_module_unsupported("canvas", None).message,
            "native builds do not support JavaScript module link requirements; `canvas` requires a JavaScript module dependency"
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the table-style compatibility test intentionally covers the complete builtin diagnostic set"
    )]
    fn structured_builtin_diagnostics_preserve_rendered_messages() {
        assert_eq!(
            Diagnostic::builtin_argument_count_mismatch("@withGC", "no arguments", None).message,
            "@withGC expects no arguments"
        );
        assert_eq!(
            Diagnostic::builtin_argument_expectation_mismatch(
                "@createAlloc",
                "an allocator policy",
                None,
            )
            .message,
            "@createAlloc expects an allocator policy"
        );
        assert_eq!(
            Diagnostic::create_alloc_cannot_create_gc_allocator(None).message,
            "@createAlloc cannot create a GC allocator; use `gc.allocator()`"
        );
        assert_eq!(
            Diagnostic::null_requires_pointer_type("i32", None).message,
            "@null expects a pointer type but got `i32`"
        );
        assert_eq!(
            Diagnostic::builtin_conversion_not_allowed("@intCast", "bool", "i32", None).message,
            "@intCast cannot convert `bool` to `i32`"
        );
        assert_eq!(
            Diagnostic::allocator_cannot_allocate_comptime_only("allocator.create", "type", None)
                .message,
            "allocator.create cannot allocate compile-time-only `type`"
        );
        assert_eq!(
            Diagnostic::allocator_unsupported_operation("allocator.realloc", ".arena_alloc", None)
                .message,
            "allocator.realloc does not support `.arena_alloc`"
        );
        assert_eq!(
            Diagnostic::allocator_value_mismatch(
                "allocator.free",
                ".c_alloc",
                ".arena_alloc",
                None
            )
            .message,
            "allocator.free with `.c_alloc` does not match value allocated with `.arena_alloc`"
        );
        assert_eq!(
            Diagnostic::allocator_free_unsupported(".c_alloc", None).message,
            "allocator.free only supports `.c_alloc`"
        );
        assert_eq!(
            Diagnostic::allocator_free_requires_pointer_or_slice(None).message,
            "allocator.free expects a pointer or slice value"
        );
        assert_eq!(
            Diagnostic::this_requires_type_container(None).message,
            "`@This()` is only valid inside a type container"
        );
        assert_eq!(
            Diagnostic::invalid_import_path(None).message,
            "@import paths must start with `.` and end with `.ysa`; only builtin imports like `std` may omit that form"
        );
        assert_eq!(
            Diagnostic::top_level_main_reserved(None).message,
            "top-level `main` is reserved for the program entry proc"
        );
        assert_eq!(
            Diagnostic::top_level_main_not_unique(None).message,
            "top-level `main` must be the unique program entry proc"
        );
        assert_eq!(
            Diagnostic::top_level_main_cannot_be_comptime(None).message,
            "top-level `main` cannot be a comptime proc"
        );
        assert_eq!(
            Diagnostic::top_level_main_cannot_have_comptime_parameters(None).message,
            "top-level `main` cannot have comptime-only parameters"
        );
        assert_eq!(
            Diagnostic::top_level_main_return_not_runtime("type", None).message,
            "top-level `main` must return a runtime value, got `type`"
        );
        assert_eq!(
            Diagnostic::struct_field_stack_allocated_reference(".stack", None).message,
            "struct fields cannot use `.stack`-allocated reference types because they may escape the current frame"
        );
        assert_eq!(
            Diagnostic::proc_return_stack_allocated_reference(".stack", None).message,
            "procedures cannot return `.stack`-allocated reference types"
        );
        assert_eq!(
            Diagnostic::proc_param_stack_allocated_reference(".stack", None).message,
            "procedure parameters cannot use `.stack`-allocated reference types"
        );
        assert_eq!(
            Diagnostic::expected_proc_head_at_index(7, None).message,
            "internal error: expected proc head at index 7"
        );
        assert_eq!(
            Diagnostic::proc_syntax_incomplete(ProcSyntaxAction::Analyze, "main", None).message,
            "could not analyze proc `main` because its syntax is incomplete"
        );
        assert_eq!(
            Diagnostic::proc_syntax_incomplete(ProcSyntaxAction::Specialize, "identity", None)
                .message,
            "could not specialize proc `identity` because its syntax is incomplete"
        );
        assert_eq!(
            Diagnostic::specialization_not_reified("main__T_i32", None).message,
            "internal error: specialization `main__T_i32` was not reified before body analysis"
        );
        assert_eq!(
            Diagnostic::missing_source_generic_proc("identity", "identity__T_i32", None).message,
            "internal error: missing source generic proc `identity` for specialization `identity__T_i32`"
        );
        assert_eq!(
            Diagnostic::specialization_request_did_not_produce_proc(None).message,
            "internal error: specialization request did not produce a proc"
        );
        assert_eq!(
            Diagnostic::recursive_struct_layout("Node", None).message,
            "recursive struct layout is not supported for `Node`"
        );
        assert_eq!(
            Diagnostic::missing_struct_layout_decl("Node", None).message,
            "missing struct declaration for layout `Node`"
        );
        assert_eq!(
            Diagnostic::unsupported_c_layout_field("Node", "next", None).message,
            "unsupported C layout for field `next` in struct `Node`"
        );
        assert_eq!(
            Diagnostic::generated_declaration_canonical_path_conflict("mod::Generated", None)
                .message,
            "generated declaration `mod::Generated` conflicts with an existing canonical path"
        );
        assert_eq!(
            Diagnostic::generated_struct_id_conflict(None).message,
            "generated struct conflicts with an existing declaration or container id"
        );
        assert_eq!(
            Diagnostic::generated_const_decl_id_conflict(None).message,
            "generated const conflicts with an existing declaration id"
        );
        assert_eq!(
            Diagnostic::generated_proc_decl_id_conflict(None).message,
            "generated proc conflicts with an existing declaration id"
        );
        assert_eq!(
            Diagnostic::generated_specialization_missing_instantiation_key(None).message,
            "generated specialization is missing an instantiation key"
        );
        assert_eq!(
            Diagnostic::generated_specialization_path_mismatch("actual", "expected", None).message,
            "generated specialization path `actual` does not match expected path `expected`"
        );
        assert_eq!(
            Diagnostic::generated_specialization_has_comptime_params(None).message,
            "generated specialization cannot keep comptime-only parameters"
        );
        assert_eq!(
            Diagnostic::generated_specialization_unsubstituted_type_params(None).message,
            "generated specialization contains unsubstituted generic type parameters"
        );
        assert_eq!(
            Diagnostic::generated_specialization_decl_conflict("identity(i32)", None).message,
            "generated specialization `identity(i32)` conflicts with an existing generated declaration"
        );
        assert_eq!(
            Diagnostic::generated_specialization_canonical_path_conflict("identity(i32)", None)
                .message,
            "generated specialization `identity(i32)` conflicts with an existing canonical path"
        );
        assert_eq!(
            Diagnostic::generated_specialization_decl_id_conflict(None).message,
            "generated specialization conflicts with an existing declaration id"
        );
        assert_eq!(
            Diagnostic::generated_member_target_container_missing(42, None).message,
            "generated member target container `42` does not exist"
        );
        assert_eq!(
            Diagnostic::unknown_comptime_proc("Make", None).message,
            "unknown comptime proc `Make`"
        );
        assert_eq!(
            Diagnostic::comptime_arguments_could_not_resolve("Make(i32)", None).message,
            "could not resolve comptime arguments for `Make(i32)`"
        );
        assert_eq!(
            Diagnostic::comptime_proc_could_not_evaluate("Make(i32)", None).message,
            "could not evaluate comptime proc `Make(i32)`"
        );
        assert_eq!(
            Diagnostic::comptime_proc_return_type_required("Make(i32)", "i32", None).message,
            "comptime proc `Make(i32)` returned `i32` where a struct type was required"
        );
        assert_eq!(
            Diagnostic::comptime_match_no_arm(None).message,
            "comptime match did not match any arm"
        );
        assert_eq!(
            Diagnostic::legacy_link_system_library_builtin(None).message,
            "`@linkSystemLibrary` is not valid YSA; use `@link(@systemLibrary(\"name\"))`"
        );
        assert_eq!(
            Diagnostic::link_expects_comptime_expression(None).message,
            "@link expects a comptime expression that the VM can evaluate"
        );
        assert_eq!(
            Diagnostic::link_result_type_mismatch(None).message,
            "@link expects a comptime `Link` or `LinkSet` result"
        );
        assert_eq!(
            Diagnostic::compile_error("boom", None).message,
            "@compileError: boom"
        );
        assert_eq!(
            Diagnostic::unknown_comptime_builtin("foo", None).message,
            "unknown comptime builtin `@foo`"
        );
        assert_eq!(
            Diagnostic::comptime_field_access_unsupported(None).message,
            "comptime field access requires a module or struct value"
        );
        assert_eq!(
            Diagnostic::unknown_module("missing.ysa", None).message,
            "unknown module `missing.ysa`"
        );
        assert_eq!(
            Diagnostic::module_member_missing("std", "nope", None).message,
            "module `std` has no member `nope`"
        );
        assert_eq!(
            Diagnostic::comptime_equality_type_mismatch(None).message,
            "comptime equality comparisons require matching comptime values"
        );
        assert_eq!(
            Diagnostic::anonymous_struct_nested_item_unsupported(None).message,
            "generated anonymous structs currently only support nested `proc` and `const` items"
        );
        assert_eq!(
            Diagnostic::unknown_builtin_type_constructor("box", None).message,
            "unknown builtin type constructor `@box`"
        );
        assert_eq!(
            Diagnostic::mem_copy_destination_requires_mutable_slice("i32", None).message,
            "@memCopy destination must be a mutable slice, got `i32`"
        );
        assert_eq!(
            Diagnostic::mem_copy_destination_requires_mutable(None).message,
            "@memCopy destination must be mutable"
        );
        assert_eq!(
            Diagnostic::mem_copy_source_requires_slice("bool", None).message,
            "@memCopy source must be a slice, got `bool`"
        );
        assert_eq!(
            Diagnostic::mem_copy_slice_storage_mismatch("@memCopy", "[]mut i32", "[]mut u8", None,)
                .message,
            "@memCopy requires matching slice storage types, got `[]mut i32` and `[]mut u8`"
        );
        assert_eq!(
            Diagnostic::builtin_integer_argument_type_mismatch("@memCopyN", "count", "bool", None,)
                .message,
            "@memCopyN count expects an integer value, got `bool`"
        );
        assert_eq!(
            Diagnostic::builtin_integer_argument_negative("@memCopyN", "count", None).message,
            "@memCopyN count cannot be negative"
        );
        assert_eq!(
            Diagnostic::mem_copy_overlap("@memCopy", None).message,
            "@memCopy source and destination overlap; overlapping copies are not allowed"
        );
        assert_eq!(
            Diagnostic::mem_set_destination_requires_mutable_slice("i32", None).message,
            "@memSet destination must be a mutable slice, got `i32`"
        );
        assert_eq!(
            Diagnostic::mem_set_destination_requires_mutable(None).message,
            "@memSet destination must be mutable"
        );
        assert_eq!(
            Diagnostic::mem_set_value_type_mismatch("i32", "bool", None).message,
            "@memSet value expects `i32`, got `bool`"
        );
    }
}
