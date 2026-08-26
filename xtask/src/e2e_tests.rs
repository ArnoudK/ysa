use std::path::PathBuf;

use ysa_diagnostics::{Diagnostic, DiagnosticKind, Severity};

use super::{
    E2eCase, E2eExpectation, contains_error_diagnostic, discover_repository_cases, select_cases,
};

#[test]
fn compile_error_cases_require_error_severity() {
    let warning = Diagnostic::from_kind(
        Severity::Warning,
        DiagnosticKind::ParseError {
            message: "warning".to_string(),
        },
        None,
    );
    let error = Diagnostic::parse_error("error", None);

    assert!(!contains_error_diagnostic(&[warning]));
    assert!(contains_error_diagnostic(&[error]));
}

#[test]
fn select_cases_keeps_requested_order_without_duplicates() {
    let cases = [
        test_case("main_return", "exit_0"),
        test_case("main_return", "return_42"),
        test_case("error", "error_basic"),
    ];
    let selected = select_cases(
        &cases,
        &[
            "error/error_basic",
            "main_return/exit_0",
            "error/error_basic",
        ],
    )
    .unwrap_or_else(|error| panic!("test case selection must succeed: {error}"));
    let names = selected
        .into_iter()
        .map(|case| format!("{}/{}", case.suite, case.name))
        .collect::<Vec<_>>();
    assert_eq!(names, vec!["error/error_basic", "main_return/exit_0"]);
}

#[test]
fn repository_cases_include_supported_applications() {
    let cases = discover_repository_cases()
        .unwrap_or_else(|error| panic!("application cases must be discoverable: {error}"));
    for name in [
        "build_tool",
        "concurrent_data_processor",
        "file_indexer",
        "http_server_builds",
    ] {
        assert!(
            cases
                .iter()
                .any(|case| case.suite == "apps" && case.name == name),
            "missing application case `{name}`"
        );
    }
}

fn test_case(suite: &str, name: &str) -> E2eCase {
    E2eCase {
        suite: suite.to_string(),
        name: name.to_string(),
        source_path: PathBuf::from(format!("{suite}/{name}.ysa")),
        expectation: E2eExpectation::default(),
    }
}
