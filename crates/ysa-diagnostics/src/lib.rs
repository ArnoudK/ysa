//! Structured compiler diagnostics and source-location rendering.

use std::fmt;

mod constructors;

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
    /// Reports malformed compiler MIR without terminating the compiler process.
    InvalidMir {
        /// Structural validation failure.
        message: String,
    },
    /// Reports parse error.
    ParseError {
        /// message information used to render this diagnostic.
        message: String,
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
    /// Reports target unavailable.
    TargetUnavailable,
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
    /// Reports unknown target field.
    UnknownTargetField {
        /// field information used to render this diagnostic.
        field: String,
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
    /// Reports comptime match payload capture unsupported.
    ComptimeMatchPayloadCaptureUnsupported,
    /// Reports comptime match pattern unsupported.
    ComptimeMatchPatternUnsupported,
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
    /// Reports missing target field.
    MissingTargetField {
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
    /// Reports unknown target variant.
    UnknownTargetVariant {
        /// target information used to render this diagnostic.
        target: String,
        /// variant information used to render this diagnostic.
        variant: String,
    },
    /// Reports target variant unexpected capture.
    TargetVariantUnexpectedCapture {
        /// variant information used to render this diagnostic.
        variant: String,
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
    /// Reports break outside loop.
    BreakOutsideLoop,
    /// Reports continue outside loop.
    ContinueOutsideLoop,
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

/// Identifies which bound of a slice range is invalid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// Optional actionable guidance attached to a type mismatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeMismatchGuidance {
    /// Match a nullable value before using its payload.
    MatchNullable,
    /// Handle or propagate an error union before using its payload.
    HandleErrorUnion,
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
            Self::InvalidMir { message } | Self::ParseError { message } => message.clone(),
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
            Self::CreateAllocCannotCreateGcAllocator => {
                "@createAlloc cannot create a GC allocator; use `gc.allocator()`".to_string()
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
            Self::AllocatorCannotAllocateComptimeOnly { builtin, actual } => {
                format!("{builtin} cannot allocate compile-time-only `{actual}`")
            }
            Self::AllocatorUnsupportedOperation { builtin, allocator } => {
                format!("{builtin} does not support `{allocator}`")
            }
            Self::AllocatorValueMismatch {
                builtin,
                allocator,
                value_allocator,
            } => {
                format!(
                    "{builtin} with `{allocator}` does not match value allocated with `{value_allocator}`"
                )
            }
            Self::AllocatorFreeUnsupported { supported } => {
                format!("allocator.free only supports `{supported}`")
            }
            Self::AllocatorFreeRequiresPointerOrSlice => {
                "allocator.free expects a pointer or slice value".to_string()
            }
            Self::ThisRequiresTypeContainer => {
                "`@This()` is only valid inside a type container".to_string()
            }
            Self::InvalidImportPath => {
                "@import paths must start with `.` and end with `.ysa`; only builtin imports like `std` may omit that form".to_string()
            }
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
            Self::StructFieldStackAllocatedReference { allocator } => {
                format!(
                    "struct fields cannot use `{allocator}`-allocated reference types because they may escape the current frame"
                )
            }
            Self::ProcReturnStackAllocatedReference { allocator } => {
                format!("procedures cannot return `{allocator}`-allocated reference types")
            }
            Self::ProcParamStackAllocatedReference { allocator } => {
                format!("procedure parameters cannot use `{allocator}`-allocated reference types")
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
            Self::UnsupportedNativeCExternSignature { reason } => reason.clone(),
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
            Self::ComptimeProcCouldNotEvaluate { call } => {
                format!("could not evaluate comptime proc `{call}`")
            }
            Self::ComptimeProcReturnTypeRequired { call, actual } => {
                format!("comptime proc `{call}` returned `{actual}` where a struct type was required")
            }
            Self::ComptimeMatchNoArm => {
                "comptime match did not match any arm".to_string()
            }
            Self::LegacyLinkSystemLibraryBuiltin => {
                "`@linkSystemLibrary` is not valid YSA; use `@link(@systemLibrary(\"name\"))`"
                    .to_string()
            }
            Self::LinkExpectsComptimeExpression => {
                "@link expects a comptime expression that the VM can evaluate".to_string()
            }
            Self::LinkResultTypeMismatch => {
                "@link expects a comptime `Link` or `LinkSet` result".to_string()
            }
            Self::TargetUnavailable => {
                "@target is only available when the compiler has an explicit build target"
                    .to_string()
            }
            Self::CompileError { message } => format!("@compileError: {message}"),
            Self::UnknownComptimeBuiltin { name } => {
                format!("unknown comptime builtin `@{name}`")
            }
            Self::UnknownTargetField { field } => {
                format!("@target() has no field `{field}`; expected `kind`, `arch`, `os`, or `triple`")
            }
            Self::ComptimeFieldAccessUnsupported => {
                "comptime field access is only supported on `@target()` or module values"
                    .to_string()
            }
            Self::UnknownModule { module } => format!("unknown module `{module}`"),
            Self::ModuleMemberMissing { module, member } => {
                format!("module `{module}` has no member `{member}`")
            }
            Self::ComptimeEqualityTypeMismatch => {
                "comptime equality comparisons require matching comptime values".to_string()
            }
            Self::ComptimeMatchPayloadCaptureUnsupported => {
                "comptime matches do not support payload captures".to_string()
            }
            Self::ComptimeMatchPatternUnsupported => {
                "comptime matches currently support only `_`, integers, booleans, strings, and enum-like `.<name>` patterns".to_string()
            }
            Self::AnonymousStructNestedItemUnsupported => {
                "generated anonymous structs currently only support nested `proc` and `const` items".to_string()
            }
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
            Self::InvalidUnaryNegation => {
                "unary `-` currently requires an integer constant operand".to_string()
            }
            Self::LogicalNotRequiresBool { actual } => {
                format!("logical `not` requires `bool`, got `{actual}`")
            }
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
            Self::AllocatorPolicyNeedsContext { policy } => {
                format!(
                    "allocator policy `.{policy}` needs an expected context; use `@createAlloc(.{policy})` to create an allocator"
                )
            }
            Self::UnknownInferredMember { member } => {
                format!("unknown inferred member `.{member}`")
            }
            Self::AddressOfNonPlace => {
                "cannot take the address of a non-place expression".to_string()
            }
            Self::InvalidIndexType { actual } => {
                format!("slice index expects an integer value, got `{actual}`")
            }
            Self::InvalidSliceRangeBound { bound, actual } => {
                format!(
                    "slice range {} expects an integer value, got `{actual}`",
                    bound.label()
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
                format!("tag variant `{tag}.{variant}` has no payload; use `{tag}.{variant}`{{}}")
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
            Self::InvalidStructLiteralTarget { actual } => {
                format!("struct value literals require a struct type, got `{actual}`")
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
            } => {
                format!("field `{field}` expects `{expected}` but got `{actual}`")
            }
            Self::MissingStructField { structure, field } => {
                format!("struct value literal for `{structure}` is missing field `{field}`")
            }
            Self::MissingTargetField { field } => {
                format!("Target has no field `{field}`")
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
            Self::DuplicatePatternBinding { name } => {
                format!("match pattern binds `{name}` more than once")
            }
            Self::UnreachableMatchArm { reason } => {
                format!("unreachable match arm: {reason}")
            }
            Self::UnknownTargetVariant { target, variant } => {
                format!("{target} has no variant `{variant}`")
            }
            Self::TargetVariantUnexpectedCapture { variant } => {
                format!("`.{variant}` has no payload; target selector variants cannot capture")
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
            Self::IntPatternMismatch { value, actual } => {
                format!("match pattern `{value}` is not compatible with `{actual}`")
            }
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
            Self::BreakOutsideLoop => "`break` is only valid inside loops".to_string(),
            Self::ContinueOutsideLoop => "`continue` is only valid inside loops".to_string(),
            Self::GiveOutsideCatch => "`give` is only valid inside `catch` blocks".to_string(),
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
            Self::ReturnStackAllocatedReference { allocator } => {
                format!("cannot return `{allocator}`-allocated reference values")
            }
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
                format!("`{keyword}` cannot transfer control from inside a `defer` block")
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
        let mut line = 1usize;
        let mut column = 1usize;

        for ch in self.text[..clamped].chars() {
            if ch == '\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }

        SourceLocation { line, column }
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
                    path = source.path,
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
            Diagnostic::target_unavailable(None).message,
            "@target is only available when the compiler has an explicit build target"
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
            Diagnostic::unknown_target_field("cpu", None).message,
            "@target() has no field `cpu`; expected `kind`, `arch`, `os`, or `triple`"
        );
        assert_eq!(
            Diagnostic::comptime_field_access_unsupported(None).message,
            "comptime field access is only supported on `@target()` or module values"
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
            Diagnostic::comptime_match_payload_capture_unsupported(None).message,
            "comptime matches do not support payload captures"
        );
        assert_eq!(
            Diagnostic::comptime_match_pattern_unsupported(None).message,
            "comptime matches currently support only `_`, integers, booleans, strings, and enum-like `.<name>` patterns"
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
