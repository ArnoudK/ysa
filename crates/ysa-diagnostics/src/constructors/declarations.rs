//! Declaration, module, specialization, and native-linking diagnostics.

use crate::{Diagnostic, DiagnosticKind, ProcSyntaxAction, Severity, Span};

impl Diagnostic {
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
    /// Creates a structured diagnostic for invalid import path.
    pub fn invalid_import_path(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::InvalidImportPath, span)
    }

    /// Creates a structured diagnostic for top level main reserved.
    #[must_use]
    /// Creates a structured diagnostic for top level main reserved.
    pub fn top_level_main_reserved(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::TopLevelMainReserved, span)
    }

    /// Creates a structured diagnostic for top level main not unique.
    #[must_use]
    /// Creates a structured diagnostic for top level main not unique.
    pub fn top_level_main_not_unique(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::TopLevelMainNotUnique, span)
    }

    /// Creates a structured diagnostic for top level main cannot be comptime.
    #[must_use]
    /// Creates a structured diagnostic for top level main cannot be comptime.
    pub fn top_level_main_cannot_be_comptime(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TopLevelMainCannotBeComptime,
            span,
        )
    }

    /// Creates a structured diagnostic for top level main cannot have comptime parameters.
    #[must_use]
    /// Creates a structured diagnostic for top level main cannot have comptime parameters.
    pub fn top_level_main_cannot_have_comptime_parameters(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TopLevelMainCannotHaveComptimeParameters,
            span,
        )
    }

    /// Creates a structured diagnostic for top level main return not runtime.
    #[must_use]
    /// Creates a structured diagnostic for top level main return not runtime.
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
    /// Creates a structured diagnostic for struct field stack allocated reference.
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
    /// Creates a structured diagnostic for proc return stack allocated reference.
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
    /// Creates a structured diagnostic for proc param stack allocated reference.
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
    /// Creates a structured diagnostic for expected proc head at index.
    pub fn expected_proc_head_at_index(index: u32, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ExpectedProcHeadAtIndex { index },
            span,
        )
    }

    /// Creates a structured diagnostic for proc syntax incomplete.
    #[must_use]
    /// Creates a structured diagnostic for proc syntax incomplete.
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
    /// Creates a structured diagnostic when declaration collection and source syntax disagree.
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
    /// Creates a structured diagnostic for specialization not reified.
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
    /// Creates a structured diagnostic for missing source generic proc.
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
    /// Creates a structured diagnostic for specialization request did not produce proc.
    pub fn specialization_request_did_not_produce_proc(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::SpecializationRequestDidNotProduceProc,
            span,
        )
    }

    /// Creates a structured diagnostic for recursive struct layout.
    #[must_use]
    /// Creates a structured diagnostic for recursive struct layout.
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
    /// Creates a structured diagnostic for missing struct layout decl.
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
    /// Creates a structured diagnostic for unsupported c layout field.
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
    /// Creates a structured diagnostic for unsupported native c extern signature.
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
    /// Creates a structured diagnostic for native build js module unsupported.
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
    /// Creates a diagnostic for an invalid source-declared native link file.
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
    /// Creates a structured diagnostic for generated declaration canonical path conflict.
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
    /// Creates a structured diagnostic for generated struct id conflict.
    pub fn generated_struct_id_conflict(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedStructIdConflict,
            span,
        )
    }

    /// Creates a structured diagnostic for generated const decl id conflict.
    #[must_use]
    /// Creates a structured diagnostic for generated const decl id conflict.
    pub fn generated_const_decl_id_conflict(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedConstDeclIdConflict,
            span,
        )
    }

    /// Creates a structured diagnostic for generated proc decl id conflict.
    #[must_use]
    /// Creates a structured diagnostic for generated proc decl id conflict.
    pub fn generated_proc_decl_id_conflict(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedProcDeclIdConflict,
            span,
        )
    }

    /// Creates a structured diagnostic for generated specialization missing instantiation key.
    #[must_use]
    /// Creates a structured diagnostic for generated specialization missing instantiation key.
    pub fn generated_specialization_missing_instantiation_key(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedSpecializationMissingInstantiationKey,
            span,
        )
    }

    /// Creates a structured diagnostic for generated specialization path mismatch.
    #[must_use]
    /// Creates a structured diagnostic for generated specialization path mismatch.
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
    /// Creates a structured diagnostic for generated specialization has comptime params.
    pub fn generated_specialization_has_comptime_params(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedSpecializationHasComptimeParams,
            span,
        )
    }

    /// Creates a structured diagnostic for generated specialization unsubstituted type params.
    #[must_use]
    /// Creates a structured diagnostic for generated specialization unsubstituted type params.
    pub fn generated_specialization_unsubstituted_type_params(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedSpecializationUnsubstitutedTypeParams,
            span,
        )
    }

    /// Creates a structured diagnostic for generated specialization decl conflict.
    #[must_use]
    /// Creates a structured diagnostic for generated specialization decl conflict.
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
    /// Creates a structured diagnostic for generated specialization canonical path conflict.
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
    /// Creates a structured diagnostic for generated specialization decl id conflict.
    pub fn generated_specialization_decl_id_conflict(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GeneratedSpecializationDeclIdConflict,
            span,
        )
    }

    /// Creates a structured diagnostic for generated member target container missing.
    #[must_use]
    /// Creates a structured diagnostic for generated member target container missing.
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
    /// Creates a structured diagnostic for unknown comptime proc.
    pub fn unknown_comptime_proc(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownComptimeProc { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for comptime arguments could not resolve.
    #[must_use]
    /// Creates a structured diagnostic for comptime arguments could not resolve.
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
    /// Creates a structured diagnostic for comptime proc could not evaluate.
    pub fn comptime_proc_could_not_evaluate(call: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ComptimeProcCouldNotEvaluate { call: call.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for comptime proc return type required.
    #[must_use]
    /// Creates a structured diagnostic for comptime proc return type required.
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
    /// Creates a structured diagnostic for comptime match no arm.
    pub fn comptime_match_no_arm(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::ComptimeMatchNoArm, span)
    }

    /// Creates a structured diagnostic for legacy link system library builtin.
    #[must_use]
    /// Creates a structured diagnostic for legacy link system library builtin.
    pub fn legacy_link_system_library_builtin(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::LegacyLinkSystemLibraryBuiltin,
            span,
        )
    }

    /// Creates a structured diagnostic for link expects comptime expression.
    #[must_use]
    /// Creates a structured diagnostic for link expects comptime expression.
    pub fn link_expects_comptime_expression(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::LinkExpectsComptimeExpression,
            span,
        )
    }

    /// Creates a structured diagnostic for link result type mismatch.
    #[must_use]
    /// Creates a structured diagnostic for link result type mismatch.
    pub fn link_result_type_mismatch(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::LinkResultTypeMismatch,
            span,
        )
    }

    /// Creates a structured diagnostic for compile error.
    #[must_use]
    /// Creates a structured diagnostic for unknown module.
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
    /// Creates a structured diagnostic for module member missing.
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
    /// Creates a structured diagnostic for comptime equality type mismatch.
    pub fn comptime_equality_type_mismatch(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ComptimeEqualityTypeMismatch,
            span,
        )
    }

    /// Creates a structured diagnostic for anonymous struct nested item unsupported.
    #[must_use]
    /// Creates a structured diagnostic for anonymous struct nested item unsupported.
    pub fn anonymous_struct_nested_item_unsupported(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AnonymousStructNestedItemUnsupported,
            span,
        )
    }

    /// Creates a structured diagnostic for unknown builtin type constructor.
    #[must_use]
    /// Creates a structured diagnostic for unknown builtin type constructor.
    pub fn unknown_builtin_type_constructor(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownBuiltinTypeConstructor { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for mem copy destination requires mutable slice.
    #[must_use]
    /// Creates a structured diagnostic for missing module member.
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
    /// Creates a structured diagnostic for a private cross-module declaration use.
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
    /// Creates a structured diagnostic for protocol missing method.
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
    /// Creates a structured diagnostic for protocol method signature mismatch.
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
}
