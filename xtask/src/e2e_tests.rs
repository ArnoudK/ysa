use std::path::PathBuf;

use ysa_diagnostics::{Diagnostic, DiagnosticKind, Severity};

use super::{E2eCase, E2eExpectation, contains_error_diagnostic, discover_cases, select_cases};
use crate::support::TempDir;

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
fn discovery_rejects_orphaned_sources_and_expectations() {
    let corpus = TempDir::new("ysa-e2e-discovery")
        .unwrap_or_else(|error| panic!("temporary corpus must be created: {error}"));
    let suite = corpus.path().join("suite");
    write(&suite.join("case.ysa"), "main :: proc() i32 { return 0 }\n");
    write(&suite.join("case.toml"), "");
    write(&suite.join("_support/helper.ysa"), "");
    write(&corpus.path().join("fixtures/data/input.txt"), "");
    let cases = discover_cases(corpus.path())
        .unwrap_or_else(|error| panic!("paired cases must be discovered: {error}"));
    assert_eq!(cases.len(), 1);

    write(&suite.join("helper.ysa"), "");
    let Err(error) = discover_cases(corpus.path()) else {
        panic!("a source without an expectation must be rejected");
    };
    assert!(error.contains("has no expectation"), "{error}");
    std::fs::remove_file(suite.join("helper.ysa"))
        .unwrap_or_else(|error| panic!("orphan source must be removable: {error}"));

    write(&suite.join("stale.toml"), "");
    let Err(error) = discover_cases(corpus.path()) else {
        panic!("an expectation without a source must be rejected");
    };
    assert!(error.contains("no matching `.ysa` source"), "{error}");
}

fn write(path: &std::path::Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .unwrap_or_else(|error| panic!("failed to create {}: {error}", parent.display()));
    }
    std::fs::write(path, contents)
        .unwrap_or_else(|error| panic!("failed to write {}: {error}", path.display()));
}

fn test_case(suite: &str, name: &str) -> E2eCase {
    E2eCase {
        suite: suite.to_string(),
        name: name.to_string(),
        source_path: PathBuf::from(format!("{suite}/{name}.ysa")),
        expectation: E2eExpectation::default(),
    }
}
