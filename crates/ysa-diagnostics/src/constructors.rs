use super::{
    AssignmentTargetReason, CallableKind, Diagnostic, DiagnosticKind, ForSourceKind,
    ProcSyntaxAction, Severity, SliceRangeBound, Span, TypeMismatchGuidance,
};

impl Diagnostic {
    /// Creates a structured diagnostic for an invalid flags declaration or operation.
    #[must_use]
    pub fn invalid_flags(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidFlags {
                message: message.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for an invalid native export declaration.
    #[must_use]
    pub fn invalid_export(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidExport {
                message: message.into(),
            },
            span,
        )
    }
    /// Creates a structured diagnostic for malformed MIR.
    #[must_use]
    pub fn invalid_mir(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidMir {
                message: message.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for parse error.
    #[must_use]
    pub fn parse_error(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ParseError {
                message: message.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for return type mismatch.
    #[must_use]
    pub fn return_type_mismatch(
        expected: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::return_type_mismatch_with_guidance(expected, actual, None, span)
    }

    /// Creates a structured diagnostic for return type mismatch with guidance.
    #[must_use]
    pub fn return_type_mismatch_with_guidance(
        expected: impl Into<String>,
        actual: impl Into<String>,
        guidance: Option<TypeMismatchGuidance>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ReturnTypeMismatch {
                expected: expected.into(),
                actual: actual.into(),
                guidance,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for binding type mismatch.
    #[must_use]
    pub fn binding_type_mismatch(
        binding: impl Into<String>,
        expected: impl Into<String>,
        actual: impl Into<String>,
        guidance: Option<TypeMismatchGuidance>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BindingTypeMismatch {
                binding: binding.into(),
                expected: expected.into(),
                actual: actual.into(),
                guidance,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for assignment type mismatch.
    #[must_use]
    pub fn assignment_type_mismatch(
        expected: impl Into<String>,
        actual: impl Into<String>,
        guidance: Option<TypeMismatchGuidance>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AssignmentTypeMismatch {
                expected: expected.into(),
                actual: actual.into(),
                guidance,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for orelse fallback type mismatch.
    #[must_use]
    pub fn orelse_fallback_type_mismatch(
        expected: impl Into<String>,
        actual: impl Into<String>,
        guidance: Option<TypeMismatchGuidance>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OrElseFallbackTypeMismatch {
                expected: expected.into(),
                actual: actual.into(),
                guidance,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for call argument type mismatch.
    #[must_use]
    pub fn call_argument_type_mismatch(
        parameter: impl Into<String>,
        expected: impl Into<String>,
        actual: impl Into<String>,
        guidance: Option<TypeMismatchGuidance>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::CallArgumentTypeMismatch {
                parameter: parameter.into(),
                expected: expected.into(),
                actual: actual.into(),
                guidance,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing container member.
    #[must_use]
    pub fn missing_container_member(
        container: impl Into<String>,
        member: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingContainerMember {
                container: container.into(),
                member: member.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for protocol constraint requires type param.
    #[must_use]
    pub fn protocol_constraint_requires_type_param(
        protocol: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ProtocolConstraintRequiresTypeParam {
                protocol: protocol.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown protocol.
    #[must_use]
    pub fn unknown_protocol(protocol: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownProtocol {
                protocol: protocol.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for const requires comptime value.
    #[must_use]
    pub fn const_requires_comptime_value(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ConstRequiresComptimeValue { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for runtime only value use.
    #[must_use]
    pub fn runtime_only_value_use(
        context: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::RuntimeOnlyValueUse {
                context: context.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for builtin argument count mismatch.
    #[must_use]
    pub fn builtin_argument_count_mismatch(
        builtin: impl Into<String>,
        expected: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BuiltinArgumentCountMismatch {
                builtin: builtin.into(),
                expected: expected.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for builtin argument expectation mismatch.
    #[must_use]
    pub fn builtin_argument_expectation_mismatch(
        builtin: impl Into<String>,
        expectation: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BuiltinArgumentExpectationMismatch {
                builtin: builtin.into(),
                expectation: expectation.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for create alloc cannot create gc allocator.
    #[must_use]
    pub fn create_alloc_cannot_create_gc_allocator(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::CreateAllocCannotCreateGcAllocator,
            span,
        )
    }

    /// Creates a structured diagnostic for null requires pointer type.
    #[must_use]
    pub fn null_requires_pointer_type(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NullRequiresPointerType {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for builtin conversion not allowed.
    #[must_use]
    pub fn builtin_conversion_not_allowed(
        builtin: impl Into<String>,
        actual: impl Into<String>,
        target: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BuiltinConversionNotAllowed {
                builtin: builtin.into(),
                actual: actual.into(),
                target: target.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for allocator cannot allocate comptime only.
    #[must_use]
    pub fn allocator_cannot_allocate_comptime_only(
        builtin: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AllocatorCannotAllocateComptimeOnly {
                builtin: builtin.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for allocator unsupported operation.
    #[must_use]
    pub fn allocator_unsupported_operation(
        builtin: impl Into<String>,
        allocator: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AllocatorUnsupportedOperation {
                builtin: builtin.into(),
                allocator: allocator.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for allocator value mismatch.
    #[must_use]
    pub fn allocator_value_mismatch(
        builtin: impl Into<String>,
        allocator: impl Into<String>,
        value_allocator: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AllocatorValueMismatch {
                builtin: builtin.into(),
                allocator: allocator.into(),
                value_allocator: value_allocator.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for allocator free unsupported.
    #[must_use]
    pub fn allocator_free_unsupported(supported: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AllocatorFreeUnsupported {
                supported: supported.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for allocator free requires pointer or slice.
    #[must_use]
    pub fn allocator_free_requires_pointer_or_slice(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AllocatorFreeRequiresPointerOrSlice,
            span,
        )
    }

    /// Creates a structured diagnostic for this requires type container.
    #[must_use]
    pub fn this_requires_type_container(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ThisRequiresTypeContainer,
            span,
        )
    }

    /// Creates a structured diagnostic for invalid import path.
    #[must_use]
    pub fn invalid_import_path(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::InvalidImportPath, span)
    }

    /// Creates a structured diagnostic for top level main reserved.
    #[must_use]
    pub fn top_level_main_reserved(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::TopLevelMainReserved, span)
    }

    /// Creates a structured diagnostic for top level main not unique.
    #[must_use]
    pub fn top_level_main_not_unique(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::TopLevelMainNotUnique, span)
    }

    /// Creates a structured diagnostic for top level main cannot be comptime.
    #[must_use]
    pub fn top_level_main_cannot_be_comptime(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TopLevelMainCannotBeComptime,
            span,
        )
    }

    /// Creates a structured diagnostic for top level main cannot have comptime parameters.
    #[must_use]
    pub fn top_level_main_cannot_have_comptime_parameters(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TopLevelMainCannotHaveComptimeParameters,
            span,
        )
    }

    /// Creates a structured diagnostic for top level main return not runtime.
    #[must_use]
    pub fn top_level_main_return_not_runtime(
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TopLevelMainReturnNotRuntime {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for struct field stack allocated reference.
    #[must_use]
    pub fn struct_field_stack_allocated_reference(
        allocator: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::StructFieldStackAllocatedReference {
                allocator: allocator.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for proc return stack allocated reference.
    #[must_use]
    pub fn proc_return_stack_allocated_reference(
        allocator: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ProcReturnStackAllocatedReference {
                allocator: allocator.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for proc param stack allocated reference.
    #[must_use]
    pub fn proc_param_stack_allocated_reference(
        allocator: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ProcParamStackAllocatedReference {
                allocator: allocator.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for expected proc head at index.
    #[must_use]
    pub fn expected_proc_head_at_index(index: u32, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ExpectedProcHeadAtIndex { index },
            span,
        )
    }

    /// Creates a structured diagnostic for proc syntax incomplete.
    #[must_use]
    pub fn proc_syntax_incomplete(
        action: ProcSyntaxAction,
        proc_name: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ProcSyntaxIncomplete {
                action,
                proc_name: proc_name.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic when declaration collection and source syntax disagree.
    #[must_use]
    pub fn declaration_syntax_not_registered(
        declaration_kind: impl Into<String>,
        name: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::DeclarationSyntaxNotRegistered {
                declaration_kind: declaration_kind.into(),
                name: name.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for specialization not reified.
    #[must_use]
    pub fn specialization_not_reified(
        specialization: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::SpecializationNotReified {
                specialization: specialization.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing source generic proc.
    #[must_use]
    pub fn missing_source_generic_proc(
        source: impl Into<String>,
        specialization: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingSourceGenericProc {
                source: source.into(),
                specialization: specialization.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for specialization request did not produce proc.
    #[must_use]
    pub fn specialization_request_did_not_produce_proc(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::SpecializationRequestDidNotProduceProc,
            span,
        )
    }

    /// Creates a structured diagnostic for recursive struct layout.
    #[must_use]
    pub fn recursive_struct_layout(struct_name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::RecursiveStructLayout {
                struct_name: struct_name.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing struct layout decl.
    #[must_use]
    pub fn missing_struct_layout_decl(struct_name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingStructLayoutDecl {
                struct_name: struct_name.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unsupported c layout field.
    #[must_use]
    pub fn unsupported_c_layout_field(
        struct_name: impl Into<String>,
        field_name: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnsupportedCLayoutField {
                struct_name: struct_name.into(),
                field_name: field_name.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unsupported native c extern signature.
    #[must_use]
    pub fn unsupported_native_c_extern_signature(
        reason: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnsupportedNativeCExternSignature {
                reason: reason.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for native build js module unsupported.
    #[must_use]
    pub fn native_build_js_module_unsupported(
        module: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NativeBuildJsModuleUnsupported {
                module: module.into(),
            },
            span,
        )
    }

    /// Creates a diagnostic for an invalid source-declared native link file.
    #[must_use]
    pub fn native_link_file_invalid(
        path: impl Into<String>,
        reason: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NativeLinkFileInvalid {
                path: path.into(),
                reason: reason.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for generated declaration canonical path conflict.
    #[must_use]
    pub fn generated_declaration_canonical_path_conflict(
        path: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedDeclarationCanonicalPathConflict { path: path.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for generated struct id conflict.
    #[must_use]
    pub fn generated_struct_id_conflict(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedStructIdConflict,
            span,
        )
    }

    /// Creates a structured diagnostic for generated const decl id conflict.
    #[must_use]
    pub fn generated_const_decl_id_conflict(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedConstDeclIdConflict,
            span,
        )
    }

    /// Creates a structured diagnostic for generated proc decl id conflict.
    #[must_use]
    pub fn generated_proc_decl_id_conflict(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedProcDeclIdConflict,
            span,
        )
    }

    /// Creates a structured diagnostic for generated specialization missing instantiation key.
    #[must_use]
    pub fn generated_specialization_missing_instantiation_key(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedSpecializationMissingInstantiationKey,
            span,
        )
    }

    /// Creates a structured diagnostic for generated specialization path mismatch.
    #[must_use]
    pub fn generated_specialization_path_mismatch(
        actual: impl Into<String>,
        expected: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedSpecializationPathMismatch {
                actual: actual.into(),
                expected: expected.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for generated specialization has comptime params.
    #[must_use]
    pub fn generated_specialization_has_comptime_params(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedSpecializationHasComptimeParams,
            span,
        )
    }

    /// Creates a structured diagnostic for generated specialization unsubstituted type params.
    #[must_use]
    pub fn generated_specialization_unsubstituted_type_params(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedSpecializationUnsubstitutedTypeParams,
            span,
        )
    }

    /// Creates a structured diagnostic for generated specialization decl conflict.
    #[must_use]
    pub fn generated_specialization_decl_conflict(
        path: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedSpecializationDeclConflict { path: path.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for generated specialization canonical path conflict.
    #[must_use]
    pub fn generated_specialization_canonical_path_conflict(
        path: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedSpecializationCanonicalPathConflict { path: path.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for generated specialization decl id conflict.
    #[must_use]
    pub fn generated_specialization_decl_id_conflict(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedSpecializationDeclIdConflict,
            span,
        )
    }

    /// Creates a structured diagnostic for generated member target container missing.
    #[must_use]
    pub fn generated_member_target_container_missing(
        container_id: u32,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedMemberTargetContainerMissing { container_id },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown comptime proc.
    #[must_use]
    pub fn unknown_comptime_proc(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownComptimeProc { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for comptime arguments could not resolve.
    #[must_use]
    pub fn comptime_arguments_could_not_resolve(
        call: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ComptimeArgumentsCouldNotResolve { call: call.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for comptime proc could not evaluate.
    #[must_use]
    pub fn comptime_proc_could_not_evaluate(call: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ComptimeProcCouldNotEvaluate { call: call.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for comptime proc return type required.
    #[must_use]
    pub fn comptime_proc_return_type_required(
        call: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ComptimeProcReturnTypeRequired {
                call: call.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for comptime match no arm.
    #[must_use]
    pub fn comptime_match_no_arm(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::ComptimeMatchNoArm, span)
    }

    /// Creates a structured diagnostic for legacy link system library builtin.
    #[must_use]
    pub fn legacy_link_system_library_builtin(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::LegacyLinkSystemLibraryBuiltin,
            span,
        )
    }

    /// Creates a structured diagnostic for link expects comptime expression.
    #[must_use]
    pub fn link_expects_comptime_expression(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::LinkExpectsComptimeExpression,
            span,
        )
    }

    /// Creates a structured diagnostic for link result type mismatch.
    #[must_use]
    pub fn link_result_type_mismatch(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::LinkResultTypeMismatch,
            span,
        )
    }

    /// Creates a structured diagnostic for target unavailable.
    #[must_use]
    pub fn target_unavailable(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::TargetUnavailable, span)
    }

    /// Creates a structured diagnostic for compile error.
    #[must_use]
    pub fn compile_error(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::CompileError {
                message: message.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown comptime builtin.
    #[must_use]
    pub fn unknown_comptime_builtin(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownComptimeBuiltin { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown target field.
    #[must_use]
    pub fn unknown_target_field(field: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownTargetField {
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for comptime field access unsupported.
    #[must_use]
    pub fn comptime_field_access_unsupported(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ComptimeFieldAccessUnsupported,
            span,
        )
    }

    /// Creates a structured diagnostic for unknown module.
    #[must_use]
    pub fn unknown_module(module: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownModule {
                module: module.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for module member missing.
    #[must_use]
    pub fn module_member_missing(
        module: impl Into<String>,
        member: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ModuleMemberMissing {
                module: module.into(),
                member: member.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for comptime equality type mismatch.
    #[must_use]
    pub fn comptime_equality_type_mismatch(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ComptimeEqualityTypeMismatch,
            span,
        )
    }

    /// Creates a structured diagnostic for anonymous struct nested item unsupported.
    #[must_use]
    pub fn anonymous_struct_nested_item_unsupported(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AnonymousStructNestedItemUnsupported,
            span,
        )
    }

    /// Creates a structured diagnostic for unknown builtin type constructor.
    #[must_use]
    pub fn unknown_builtin_type_constructor(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownBuiltinTypeConstructor { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for mem copy destination requires mutable slice.
    #[must_use]
    pub fn mem_copy_destination_requires_mutable_slice(
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemCopyDestinationRequiresMutableSlice {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for mem copy destination requires mutable.
    #[must_use]
    pub fn mem_copy_destination_requires_mutable(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemCopyDestinationRequiresMutable,
            span,
        )
    }

    /// Creates a structured diagnostic for mem copy source requires slice.
    #[must_use]
    pub fn mem_copy_source_requires_slice(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemCopySourceRequiresSlice {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for mem copy slice storage mismatch.
    #[must_use]
    pub fn mem_copy_slice_storage_mismatch(
        builtin: impl Into<String>,
        destination: impl Into<String>,
        source: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemCopySliceStorageMismatch {
                builtin: builtin.into(),
                destination: destination.into(),
                source: source.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for builtin integer argument type mismatch.
    #[must_use]
    pub fn builtin_integer_argument_type_mismatch(
        builtin: impl Into<String>,
        argument: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BuiltinIntegerArgumentTypeMismatch {
                builtin: builtin.into(),
                argument: argument.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for builtin integer argument negative.
    #[must_use]
    pub fn builtin_integer_argument_negative(
        builtin: impl Into<String>,
        argument: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BuiltinIntegerArgumentNegative {
                builtin: builtin.into(),
                argument: argument.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for mem copy overlap.
    #[must_use]
    pub fn mem_copy_overlap(builtin: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemCopyOverlap {
                builtin: builtin.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for mem set destination requires mutable slice.
    #[must_use]
    pub fn mem_set_destination_requires_mutable_slice(
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemSetDestinationRequiresMutableSlice {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for mem set destination requires mutable.
    #[must_use]
    pub fn mem_set_destination_requires_mutable(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemSetDestinationRequiresMutable,
            span,
        )
    }

    /// Creates a structured diagnostic for mem set value type mismatch.
    #[must_use]
    pub fn mem_set_value_type_mismatch(
        expected: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemSetValueTypeMismatch {
                expected: expected.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown binding.
    #[must_use]
    pub fn unknown_binding(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownBinding { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for non pointer dereference.
    #[must_use]
    pub fn non_pointer_dereference(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NonPointerDereference {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for invalid unary negation.
    #[must_use]
    pub fn invalid_unary_negation(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::InvalidUnaryNegation, span)
    }

    /// Creates a structured diagnostic for logical not requires bool.
    #[must_use]
    pub fn logical_not_requires_bool(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::LogicalNotRequiresBool {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for array element type mismatch.
    #[must_use]
    pub fn array_element_type_mismatch(
        expected: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ArrayElementTypeMismatch {
                expected: expected.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for option some argument count mismatch.
    #[must_use]
    pub fn option_some_argument_count_mismatch(actual: usize, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OptionSomeArgumentCountMismatch { actual },
            span,
        )
    }

    /// Creates a structured diagnostic for try error type mismatch.
    #[must_use]
    pub fn try_error_type_mismatch(
        actual_error: impl Into<String>,
        return_error: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TryErrorTypeMismatch {
                actual_error: actual_error.into(),
                return_error: return_error.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for try requires error union return.
    #[must_use]
    pub fn try_requires_error_union_return(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TryRequiresErrorUnionReturn,
            span,
        )
    }

    /// Creates a structured diagnostic for try requires error union.
    #[must_use]
    pub fn try_requires_error_union(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TryRequiresErrorUnion {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for orelse requires option.
    #[must_use]
    pub fn orelse_requires_option(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OrElseRequiresOption {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for catch requires error union.
    #[must_use]
    pub fn catch_requires_error_union(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::CatchRequiresErrorUnion {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for catch block must give or return.
    #[must_use]
    pub fn catch_block_must_give_or_return(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::CatchBlockMustGiveOrReturn,
            span,
        )
    }

    /// Creates a structured diagnostic for allocator policy needs context.
    #[must_use]
    pub fn allocator_policy_needs_context(policy: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AllocatorPolicyNeedsContext {
                policy: policy.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown inferred member.
    #[must_use]
    pub fn unknown_inferred_member(member: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownInferredMember {
                member: member.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for address of non place.
    #[must_use]
    pub fn address_of_non_place(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::AddressOfNonPlace, span)
    }

    /// Creates a structured diagnostic for invalid index type.
    #[must_use]
    pub fn invalid_index_type(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidIndexType {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for invalid slice range bound.
    #[must_use]
    pub fn invalid_slice_range_bound(
        bound: SliceRangeBound,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidSliceRangeBound {
                bound,
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for non slice range target.
    #[must_use]
    pub fn non_slice_range_target(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NonSliceRangeTarget {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for invalid tag construction.
    #[must_use]
    pub fn invalid_tag_construction(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidTagConstruction,
            span,
        )
    }

    /// Creates a structured diagnostic for tag struct literal construction.
    #[must_use]
    pub fn tag_struct_literal_construction(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TagStructLiteralConstruction,
            span,
        )
    }

    /// Creates a diagnostic for an operation requiring an opaque representation.
    #[must_use]
    pub fn opaque_operation(
        name: impl Into<String>,
        operation: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OpaqueOperation {
                name: name.into(),
                operation: operation.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown tag variant.
    #[must_use]
    pub fn unknown_tag_variant(
        tag: impl Into<String>,
        variant: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownTagVariant {
                tag: tag.into(),
                variant: variant.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for tag variant unexpected payload.
    #[must_use]
    pub fn tag_variant_unexpected_payload(
        tag: impl Into<String>,
        variant: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TagVariantUnexpectedPayload {
                tag: tag.into(),
                variant: variant.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for tag variant payload type mismatch.
    #[must_use]
    pub fn tag_variant_payload_type_mismatch(
        tag: impl Into<String>,
        variant: impl Into<String>,
        expected: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TagVariantPayloadTypeMismatch {
                tag: tag.into(),
                variant: variant.into(),
                expected: expected.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for tag variant missing payload.
    #[must_use]
    pub fn tag_variant_missing_payload(
        tag: impl Into<String>,
        variant: impl Into<String>,
        expected: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TagVariantMissingPayload {
                tag: tag.into(),
                variant: variant.into(),
                expected: expected.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for invalid struct literal target.
    #[must_use]
    pub fn invalid_struct_literal_target(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidStructLiteralTarget {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown struct type.
    #[must_use]
    pub fn unknown_struct_type(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownStructType { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for duplicate struct field.
    #[must_use]
    pub fn duplicate_struct_field(field: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::DuplicateStructField {
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown struct field.
    #[must_use]
    pub fn unknown_struct_field(
        structure: impl Into<String>,
        field: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownStructField {
                structure: structure.into(),
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for struct field type mismatch.
    #[must_use]
    pub fn struct_field_type_mismatch(
        field: impl Into<String>,
        expected: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::StructFieldTypeMismatch {
                field: field.into(),
                expected: expected.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing struct field.
    #[must_use]
    pub fn missing_struct_field(
        structure: impl Into<String>,
        field: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingStructField {
                structure: structure.into(),
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing target field.
    #[must_use]
    pub fn missing_target_field(field: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingTargetField {
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing tag value field.
    #[must_use]
    pub fn missing_tag_value_field(
        tag: impl Into<String>,
        field: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingTagValueField {
                tag: tag.into(),
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing slice field.
    #[must_use]
    pub fn missing_slice_field(field: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingSliceField {
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing unknown array field.
    #[must_use]
    pub fn missing_unknown_array_field(field: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingUnknownArrayField {
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing string field.
    #[must_use]
    pub fn missing_string_field(field: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingStringField {
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for nullable field access.
    #[must_use]
    pub fn nullable_field_access(
        nullable: impl Into<String>,
        field: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NullableFieldAccess {
                nullable: nullable.into(),
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for nullable dereference.
    #[must_use]
    pub fn nullable_dereference(nullable_pointer: bool, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NullableDereference { nullable_pointer },
            span,
        )
    }

    /// Creates a structured diagnostic for module value field.
    #[must_use]
    pub fn module_value_field(field: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ModuleValueField {
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing type field.
    #[must_use]
    pub fn missing_type_field(
        ty: impl Into<String>,
        field: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingTypeField {
                ty: ty.into(),
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for not container.
    #[must_use]
    pub fn not_container(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NotContainer { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown container.
    #[must_use]
    pub fn unknown_container(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownContainer { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for non indexable type.
    #[must_use]
    pub fn non_indexable_type(
        actual: impl Into<String>,
        assignment_target: bool,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NonIndexableType {
                actual: actual.into(),
                assignment_target,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for duplicate match arm.
    #[must_use]
    pub fn duplicate_match_arm(pattern: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::DuplicateMatchArm {
                pattern: pattern.into(),
            },
            span,
        )
    }

    /// Creates a diagnostic for a repeated binding in one recursive match pattern.
    #[must_use]
    pub fn duplicate_pattern_binding(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::DuplicatePatternBinding { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for a match arm covered by a previous arm.
    #[must_use]
    pub fn unreachable_match_arm(reason: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnreachableMatchArm {
                reason: reason.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown target variant.
    #[must_use]
    pub fn unknown_target_variant(
        target: impl Into<String>,
        variant: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownTargetVariant {
                target: target.into(),
                variant: variant.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for target variant unexpected capture.
    #[must_use]
    pub fn target_variant_unexpected_capture(
        variant: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TargetVariantUnexpectedCapture {
                variant: variant.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for invalid variant pattern.
    #[must_use]
    pub fn invalid_variant_pattern(
        variant: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidVariantPattern {
                variant: variant.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown error variant.
    #[must_use]
    pub fn unknown_error_variant(variant: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownErrorVariant {
                variant: variant.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for tag variant pattern unexpected capture.
    #[must_use]
    pub fn tag_variant_pattern_unexpected_capture(
        tag: impl Into<String>,
        variant: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TagVariantPatternUnexpectedCapture {
                tag: tag.into(),
                variant: variant.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for tag variant pattern missing capture.
    #[must_use]
    pub fn tag_variant_pattern_missing_capture(
        tag: impl Into<String>,
        variant: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TagVariantPatternMissingCapture {
                tag: tag.into(),
                variant: variant.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for option none pattern mismatch.
    #[must_use]
    pub fn option_none_pattern_mismatch(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OptionNonePatternMismatch {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for option some pattern mismatch.
    #[must_use]
    pub fn option_some_pattern_mismatch(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OptionSomePatternMismatch {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for int pattern mismatch.
    #[must_use]
    pub fn int_pattern_mismatch(
        value: i128,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::IntPatternMismatch {
                value,
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for an empty or reversed match range.
    #[must_use]
    pub fn invalid_match_range(range: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidMatchRange {
                range: range.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for bool pattern mismatch.
    #[must_use]
    pub fn bool_pattern_mismatch(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BoolPatternMismatch {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for string pattern mismatch.
    #[must_use]
    pub fn string_pattern_mismatch(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::StringPatternMismatch {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for non exhaustive match.
    #[must_use]
    pub fn non_exhaustive_match(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::NonExhaustiveMatch, span)
    }

    /// Creates a structured diagnostic for invalid for binding count.
    #[must_use]
    pub fn invalid_for_binding_count(source: ForSourceKind, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidForBindingCount { source },
            span,
        )
    }

    /// Creates a structured diagnostic for invalid for source.
    #[must_use]
    pub fn invalid_for_source(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidForSource {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for for range bounds incompatible.
    #[must_use]
    pub fn for_range_bounds_incompatible(
        start: impl Into<String>,
        end: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ForRangeBoundsIncompatible {
                start: start.into(),
                end: end.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for for range requires integer bounds.
    #[must_use]
    pub fn for_range_requires_integer_bounds(
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ForRangeRequiresIntegerBounds {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for for range bounds incompatible with type.
    #[must_use]
    pub fn for_range_bounds_incompatible_with_type(
        start: impl Into<String>,
        end: impl Into<String>,
        range: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ForRangeBoundsIncompatibleWithType {
                start: start.into(),
                end: end.into(),
                range: range.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for ordered comparison requires numeric.
    #[must_use]
    pub fn ordered_comparison_requires_numeric(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OrderedComparisonRequiresNumeric,
            span,
        )
    }

    /// Creates a structured diagnostic for float operator requires float.
    #[must_use]
    pub fn float_operator_requires_float(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::FloatOperatorRequiresFloat,
            span,
        )
    }

    /// Creates a structured diagnostic for integer arithmetic requires integer.
    #[must_use]
    pub fn integer_arithmetic_requires_integer(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::IntegerArithmeticRequiresInteger,
            span,
        )
    }

    /// Creates a structured diagnostic for operator operands untyped.
    #[must_use]
    pub fn operator_operands_untyped(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OperatorOperandsUntyped,
            span,
        )
    }

    /// Creates a structured diagnostic for operator operands incompatible.
    #[must_use]
    pub fn operator_operands_incompatible(
        left: impl Into<String>,
        right: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OperatorOperandsIncompatible {
                left: left.into(),
                right: right.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for wrapping or bitwise requires integer.
    #[must_use]
    pub fn wrapping_or_bitwise_requires_integer(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::WrappingOrBitwiseRequiresInteger,
            span,
        )
    }

    /// Creates a structured diagnostic for comparison operands untyped.
    #[must_use]
    pub fn comparison_operands_untyped(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ComparisonOperandsUntyped,
            span,
        )
    }

    /// Creates a structured diagnostic for comparison operands incompatible.
    #[must_use]
    pub fn comparison_operands_incompatible(
        left: impl Into<String>,
        right: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ComparisonOperandsIncompatible {
                left: left.into(),
                right: right.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for float comparison requires float.
    #[must_use]
    pub fn float_comparison_requires_float(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::FloatComparisonRequiresFloat,
            span,
        )
    }

    /// Creates a structured diagnostic for plain comparison does not compare floats.
    #[must_use]
    pub fn plain_comparison_does_not_compare_floats(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::PlainComparisonDoesNotCompareFloats,
            span,
        )
    }

    /// Creates a structured diagnostic for comparison requires integer or bool.
    #[must_use]
    pub fn comparison_requires_integer_or_bool(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ComparisonRequiresIntegerOrBool,
            span,
        )
    }

    /// Creates a structured diagnostic for const int divide by zero.
    #[must_use]
    pub fn const_int_divide_by_zero(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::ConstIntDivideByZero, span)
    }

    /// Creates a structured diagnostic for const int modulo by zero.
    #[must_use]
    pub fn const_int_modulo_by_zero(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::ConstIntModuloByZero, span)
    }

    /// Creates a structured diagnostic for float operation in const int.
    #[must_use]
    pub fn float_operation_in_const_int(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::FloatOperationInConstInt,
            span,
        )
    }

    /// Creates a structured diagnostic for const int operation overflow or invalid.
    #[must_use]
    pub fn const_int_operation_overflow_or_invalid(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ConstIntOperationOverflowOrInvalid,
            span,
        )
    }

    /// Creates a structured diagnostic for invalid assignment target.
    #[must_use]
    pub fn invalid_assignment_target(
        root: impl Into<String>,
        reason: AssignmentTargetReason,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidAssignmentTarget {
                root: root.into(),
                reason,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for while condition type mismatch.
    #[must_use]
    pub fn while_condition_type_mismatch(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::WhileConditionTypeMismatch {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for a non-boolean match guard.
    #[must_use]
    pub fn match_guard_type_mismatch(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MatchGuardTypeMismatch {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for break outside loop.
    #[must_use]
    pub fn break_outside_loop(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::BreakOutsideLoop, span)
    }

    /// Creates a structured diagnostic for continue outside loop.
    #[must_use]
    pub fn continue_outside_loop(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::ContinueOutsideLoop, span)
    }

    /// Creates a structured diagnostic for give outside catch.
    #[must_use]
    pub fn give_outside_catch(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::GiveOutsideCatch, span)
    }

    /// Creates a structured diagnostic for give type mismatch.
    #[must_use]
    pub fn give_type_mismatch(
        expected: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::give_type_mismatch_with_guidance(expected, actual, None, span)
    }

    /// Creates a structured diagnostic for give type mismatch with guidance.
    #[must_use]
    pub fn give_type_mismatch_with_guidance(
        expected: impl Into<String>,
        actual: impl Into<String>,
        guidance: Option<TypeMismatchGuidance>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GiveTypeMismatch {
                expected: expected.into(),
                actual: actual.into(),
                guidance,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for return stack allocated reference.
    #[must_use]
    pub fn return_stack_allocated_reference(
        allocator: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ReturnStackAllocatedReference {
                allocator: allocator.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unhandled error union expression.
    #[must_use]
    pub fn unhandled_error_union_expression(ty: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnhandledErrorUnionExpression { ty: ty.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for call argument count mismatch.
    #[must_use]
    pub fn call_argument_count_mismatch(
        callable: CallableKind,
        name: Option<String>,
        expected: usize,
        actual: usize,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::CallArgumentCountMismatch {
                callable,
                name,
                expected,
                actual,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for runtime generic requires type args.
    #[must_use]
    pub fn runtime_generic_requires_type_args(
        proc_name: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::RuntimeGenericRequiresTypeArgs {
                proc_name: proc_name.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing module member.
    #[must_use]
    pub fn missing_module_member(
        module: Option<String>,
        member: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingModuleMember {
                module,
                member: member.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for a private cross-module declaration use.
    #[must_use]
    pub fn private_declaration(
        module: impl Into<String>,
        declaration: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::PrivateDeclaration {
                module: module.into(),
                declaration: declaration.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for protocol missing method.
    #[must_use]
    pub fn protocol_missing_method(
        ty: impl Into<String>,
        protocol: impl Into<String>,
        method: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ProtocolMissingMethod {
                ty: ty.into(),
                protocol: protocol.into(),
                method: method.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for protocol method signature mismatch.
    #[must_use]
    pub fn protocol_method_signature_mismatch(
        ty: impl Into<String>,
        protocol: impl Into<String>,
        method: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ProtocolMethodSignatureMismatch {
                ty: ty.into(),
                protocol: protocol.into(),
                method: method.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing return.
    #[must_use]
    pub fn missing_return(expected: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingReturn {
                expected: expected.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unreachable code.
    #[must_use]
    pub fn unreachable_code(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::UnreachableCode, span)
    }

    /// Creates a structured diagnostic for discarded value.
    #[must_use]
    pub fn discarded_value(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::DiscardedValue {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for control flow in defer.
    #[must_use]
    pub fn control_flow_in_defer(keyword: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ControlFlowInDefer {
                keyword: keyword.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for invalid shift count.
    #[must_use]
    pub fn invalid_shift_count(count: i64, width: u32, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidShiftCount { count, width },
            span,
        )
    }

    /// Creates a structured diagnostic for from kind.
    #[must_use]
    pub fn from_kind(severity: Severity, kind: DiagnosticKind, span: Option<Span>) -> Self {
        let message = kind.render();
        Self {
            severity,
            kind,
            message,
            span,
            source_path: None,
        }
    }
}
