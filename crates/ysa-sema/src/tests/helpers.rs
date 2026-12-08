pub use std::sync::{Arc, LazyLock};

pub use ysa_diagnostics::{
    AssignmentTargetReason, BorrowConflict, CallableKind, Diagnostic, DiagnosticKind,
    ForSourceKind, SliceRangeBound, TypeMismatchGuidance, VoidValueUse,
};

/// Parses source that must be free of syntax errors, so a test cannot pass on
/// a module the parser only partly understood. Tests of parse errors call
/// `ysa_syntax::parse` directly.
pub fn parse(source: &str) -> ysa_syntax::ParseResult {
    let parsed = ysa_syntax::parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    parsed
}

/// Parses and analyzes source that must be free of syntax errors.
pub fn analyze_source(source: &str) -> AnalysisResult {
    analyze(&parse(source).module)
}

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

/// Roots of a test compilation: this compiler build's standard library and no packages.
pub fn test_module_roots() -> crate::ModuleRoots {
    crate::ModuleRoots::new(crate::StdRoot::locate())
}

pub fn standalone_source_module_id() -> ModuleId {
    *TEST_SOURCE_MODULE_ID
}

pub fn aggregate(name: &str) -> Type {
    Type::Aggregate(crate::AggregateType::unresolved(name.to_string()))
}

pub fn assert_diagnostics(diagnostics: &[Diagnostic], expected: &[DiagnosticKind]) {
    for kind in expected {
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.kind == *kind && diagnostic.span.is_some()),
            "missing located {kind:?}: {diagnostics:?}"
        );
    }
}
