pub use std::sync::{Arc, LazyLock};

pub use ysa_diagnostics::{
    AssignmentTargetReason, CallableKind, Diagnostic, DiagnosticKind, ForSourceKind,
    SliceRangeBound, TypeMismatchGuidance,
};
pub use ysa_syntax::parse;

use crate::*;

pub use ysa_target::Target;

pub(crate) trait RequiredTestValue<T> {
    fn required(self) -> T;
    fn required_with(self, context: &str) -> T;
}

impl<T> RequiredTestValue<T> for Option<T> {
    fn required(self) -> T {
        self.required_with("required test value was absent")
    }

    fn required_with(self, context: &str) -> T {
        let Some(value) = self else {
            panic!("{context}");
        };
        value
    }
}

impl<T, E: std::fmt::Debug> RequiredTestValue<T> for Result<T, E> {
    fn required(self) -> T {
        self.required_with("required test result was an error")
    }

    fn required_with(self, context: &str) -> T {
        match self {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error:?}"),
        }
    }
}

pub static TEST_SOURCE_MODULE_ID: LazyLock<ModuleId> =
    LazyLock::new(|| builtin_module_registry().next_module_id());

pub fn standalone_source_module_id() -> ModuleId {
    *TEST_SOURCE_MODULE_ID
}

pub fn aggregate(name: &str) -> Type {
    Type::Aggregate(crate::AggregateType::unresolved(name.to_string()))
}

pub fn assert_invalid_extern_builtin_diagnostics(diagnostics: &[Diagnostic]) {
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinArgumentCountMismatch { builtin, expected }
                if builtin == "@extern"
                    && expected == "3 arguments plus explicit GC and callback-lifetime policies when applicable"
                    && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinArgumentExpectationMismatch {
                builtin,
                expectation,
            } if builtin == "@extern"
                && expectation == "an `Abi` as its first argument"
                && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinArgumentExpectationMismatch {
                builtin,
                expectation,
            } if builtin == "@extern"
                && expectation == "a string literal as its second argument"
                && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinArgumentExpectationMismatch {
                builtin,
                expectation,
            } if builtin == "@extern"
                && expectation == "a proc type as its third argument"
                && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
}

pub fn assert_invalid_link_import_builtin_diagnostics(diagnostics: &[Diagnostic]) {
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinArgumentCountMismatch { builtin, expected }
                if builtin == "@target" && expected == "no arguments" && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinArgumentExpectationMismatch {
                builtin,
                expectation,
            } if builtin == "@systemLibrary"
                && expectation == "a string literal"
                && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinArgumentExpectationMismatch {
                builtin,
                expectation,
            } if builtin == "@jsModule"
                && expectation == "a string literal"
                && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinArgumentExpectationMismatch {
                builtin,
                expectation,
            } if builtin == "@linkSet"
                && expectation == "`Link` or `LinkSet` arguments, got `untyped int`"
                && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinArgumentExpectationMismatch {
                builtin,
                expectation,
            } if builtin == "@import"
                && expectation == "a string literal"
                && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
}

pub fn assert_invalid_try_catch_orelse_diagnostics(diagnostics: &[Diagnostic]) {
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::OptionSomeArgumentCountMismatch { actual }
                if *actual == 0 && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::TryErrorTypeMismatch {
                actual_error,
                return_error,
            } if actual_error == "OtherError" && return_error == "MyError" && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::TryRequiresErrorUnionReturn if diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::TryRequiresErrorUnion { actual }
                if actual == "untyped int" && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::OrElseRequiresOption { actual }
                if actual == "untyped int" && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::CatchRequiresErrorUnion { actual }
                if actual == "untyped int" && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::CatchBlockMustGiveOrReturn if diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
}

pub fn assert_invalid_mem_copy_diagnostics(diagnostics: &[Diagnostic]) {
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::MemCopyDestinationRequiresMutableSlice { actual }
                if actual == "untyped int" && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::MemCopyDestinationRequiresMutable if diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::MemCopySourceRequiresSlice { actual }
                if actual == "untyped int" && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::MemCopySliceStorageMismatch {
                builtin,
                destination,
                source,
            } if builtin == "@memCopy"
                && destination == "[]mut i32"
                && source == "[]mut u8"
                && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinIntegerArgumentTypeMismatch {
                builtin,
                argument,
                actual,
            } if builtin == "@memCopyN"
                && argument == "count"
                && actual == "bool"
                && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
}

pub fn assert_invalid_mem_set_diagnostics(diagnostics: &[Diagnostic]) {
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinIntegerArgumentNegative { builtin, argument }
                if builtin == "@memCopyN" && argument == "count" && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::MemSetDestinationRequiresMutableSlice { actual }
                if actual == "untyped int" && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::MemSetDestinationRequiresMutable if diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::MemSetValueTypeMismatch { expected, actual }
                if expected == "i32" && actual == "bool" && diagnostic.span.is_some()
        )),
        "{diagnostics:?}"
    );
}
