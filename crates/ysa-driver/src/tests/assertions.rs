use super::helpers::*;

fn execute(
    source: &str,
    profile: BuildProfile,
    link_mode: LinkMode,
    test: Option<&str>,
) -> std::process::Output {
    let directory = unique_temp_dir("ysa-assertion-test").required();
    fs::create_dir_all(&directory).required();
    let path = directory.join("main.ysa");
    fs::write(&path, source).required();
    let options = NativeBuildOptions {
        target: native_e2e_target(),
        profile,
        link_mode,
        output_path: Some(directory.join("assertion")),
        ..NativeBuildOptions::default()
    };
    let artifact = match test {
        Some(name) => {
            crate::build_native_test_executable(path.to_str().required(), source, name, &options)
        }
        None => build_native_executable(path.to_str().required(), &options),
    }
    .required();
    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    fs::remove_dir_all(directory).required();
    output
}

#[test]
fn native_assertion_reports_values_in_dev_and_release() {
    let source = "check :: proc(index: i32, count: u64) void {\n    @assert(@intCast(i64, index) > @intCast(i64, count), \"index must exceed count\")\n}\nmain :: proc() i32 { check(-12, 8) return 0 }";
    for profile in [BuildProfile::Dev, BuildProfile::Release] {
        let output = execute(source, profile, LinkMode::Libc, None);
        let report = String::from_utf8(output.stderr).required();
        assert_eq!(output.status.code(), Some(134), "{report}");
        for fragment in [
            "main.ysa:2:5: assertion failed in check",
            "index: i32 = -12",
            "count: u64 = 8",
            "message: index must exceed count",
            "partial trace",
        ] {
            assert!(report.contains(fragment), "missing {fragment}: {report}");
        }
    }
}

#[test]
fn native_assertion_uses_character_columns_after_unicode() {
    let source = "main :: proc() i32 { text : string = \"日本\" @assert(false) return 0 }";
    let offset = source.find("@assert").required();
    let column = source[..offset].chars().count() + 1;
    let output = execute(source, BuildProfile::Dev, LinkMode::Libc, None);
    let report = String::from_utf8(output.stderr).required();
    assert_eq!(output.status.code(), Some(134), "{report}");
    assert!(
        report.contains(&format!("main.ysa:1:{column}: assertion failed")),
        "{report}"
    );
}

#[test]
fn native_assertion_helpers_do_not_reuse_application_symbols() {
    let source = r#"
        user_writer :: proc() i32 { return 12 }
        user_integer :: proc() i32 { return 34 }
        @export(.c, "__ysa_assert_write", user_writer)
        @export(.c, "__ysa_assert_integer", user_integer)
        main :: proc() i32 {
            value : i32 = user_writer() + user_integer()
            @assert(value == 0, "private helpers")
            return 0
        }
    "#;
    let output = execute(source, BuildProfile::Release, LinkMode::Libc, None);
    let report = String::from_utf8(output.stderr).required();
    assert_eq!(output.status.code(), Some(134), "{report}");
    assert!(report.contains("value: i32 = 46"), "{report}");
    assert!(report.contains("message: private helpers"), "{report}");
}

#[test]
fn native_assertion_preserves_lazy_evaluation_and_captures_read_values() {
    let source = r#"
        bump :: proc(value: ^mut i32) bool { value^ = value^ + 1 return true }
        main :: proc() i32 {
            count : mut i32 = 0
            present : ?bool = Some(true)
            @assert(present orelse bump(^count))
            @assert(bump(^count))
            @assert(count == 1)
            @assert(count == change(^count), "single read")
            return 0
        }
    "#;
    // The first three assertions prove skipped calls and single evaluation.
    // This final predicate must fail after reading count=1, even though bump changes it to 2.
    let source = format!(
        "change :: proc(value: ^mut i32) i32 {{ value^ = value^ + 1 return value^ }}\n{source}"
    );
    let output = execute(&source, BuildProfile::Release, LinkMode::Libc, None);
    let report = String::from_utf8(output.stderr).required();
    assert_eq!(output.status.code(), Some(134), "{report}");
    assert!(report.contains("count: i32 = 1"), "{report}");
    assert!(report.contains("change(^count): i32 = 2"), "{report}");
    assert!(report.contains("message: single read"), "{report}");
}

#[test]
fn native_assertion_marks_skipped_values_and_bypasses_defer() {
    let source = r#"
        stop :: proc() bool { @assert(false, "must not execute") return true }
        main :: proc() i32 {
            defer { @assert(false, "must not clean up") }
            present : ?bool = Some(false)
            @assert(present orelse stop(), "expected failure")
            return 0
        }
    "#;
    let output = execute(source, BuildProfile::Dev, LinkMode::Libc, None);
    let report = String::from_utf8(output.stderr).required();
    assert_eq!(output.status.code(), Some(134), "{report}");
    assert!(
        report.contains("stop(): bool = <not evaluated>"),
        "{report}"
    );
    assert!(report.contains("present: ?bool = Some(false)"), "{report}");
    assert!(report.contains("expected failure"), "{report}");
    assert!(!report.contains("must not"), "{report}");
}

#[test]
fn native_assertion_test_selection_preserves_original_spans() {
    let source = "test \"unicode 日本\" { unused :: @import(\"./missing.ysa\") @assert(false, \"unselected\") }\ntest \"x\" { @assert(false, \"selected\") }\n";
    let output = execute(source, BuildProfile::Dev, LinkMode::Libc, Some("x"));
    let report = String::from_utf8(output.stderr).required();
    assert_eq!(output.status.code(), Some(134), "{report}");
    assert!(
        report.contains("main.ysa:2:12: assertion failed"),
        "{report}"
    );
    assert!(report.contains("message: selected"), "{report}");
    assert!(!report.contains("unselected"), "{report}");
}

#[test]
fn native_assertion_test_selection_is_part_of_the_object_cache_key() {
    let directory = unique_temp_dir("ysa-assertion-cache").required();
    fs::create_dir_all(&directory).required();
    fs::write(
        directory.join("build.ysa"),
        r#"
        std :: @import("std")
        build :: comptime proc(config: std.build.Config) std.build.Graph {
            _ = config
            return std.build.Graph.{ name: "assertion_cache", executables: [] }
        }
    "#,
    )
    .required();
    let path = directory.join("checks.ysa");
    let source = "test \"first\" { @assert(false, \"first\") }\ntest \"second\" { @assert(false, \"second\") }\n";
    fs::write(&path, source).required();
    let options = NativeBuildOptions {
        target: native_e2e_target(),
        output_path: Some(directory.join("assertion")),
        ..NativeBuildOptions::default()
    };
    for (name, line) in [("first", 1), ("second", 2), ("first", 1)] {
        let artifact =
            crate::build_native_test_executable(path.to_str().required(), source, name, &options)
                .required();
        let output = Command::new(&artifact.execution_plan.program)
            .args(&artifact.execution_plan.args)
            .output()
            .required();
        let report = String::from_utf8(output.stderr).required();
        assert_eq!(output.status.code(), Some(134), "{report}");
        assert!(report.contains(&format!("checks.ysa:{line}:")), "{report}");
        assert!(report.contains(&format!("message: {name}")), "{report}");
    }
    fs::remove_dir_all(directory).required();
}

#[test]
fn native_assertion_kernel_reporting_needs_no_libc() {
    if native_e2e_target().os() != ysa_target::TargetOs::Linux {
        return;
    }
    let output = execute(
        "main :: proc() i32 { @assert(false, \"without libc\") return 0 }",
        BuildProfile::Release,
        LinkMode::Kernel,
        None,
    );
    assert_eq!(output.status.code(), Some(134));
    assert!(
        String::from_utf8(output.stderr)
            .required()
            .contains("message: without libc")
    );
}

#[test]
fn assertion_comptime_failure_reaches_driver_and_lsp_queries() {
    let source = r#"
        Checked :: comptime proc(size: i32) type {
            @assert(size > 0, "size must be positive")
            return struct { value: i32 }
        }
        main :: proc(item: Checked(0)) i32 { return item.value }
    "#;
    let output = crate::compile_text("assert-comptime.ysa", source).required();
    for diagnostics in [
        output.diagnostics,
        output.db.full_diagnostics(output.source_id),
    ] {
        let assertion = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.message.contains("size = 0"))
            .required();
        assert!(
            assertion.message.contains("size must be positive"),
            "{assertion:?}"
        );
        assert_eq!(
            assertion.span.required().start,
            source.find("@assert").required()
        );
        assert_eq!(
            assertion.source_path.as_deref(),
            Some("assert-comptime.ysa")
        );
    }
}

#[test]
fn native_assertion_formats_bounded_aggregates_and_exact_numbers() {
    let source = r#"
        Record :: struct { text: string, number: i64 }
        Choice :: tag { empty: void, value: i32 }
        observe :: proc(record: Record, choice: Choice, number: f64, limit: u64) bool { return false }
        main :: proc() i32 {
            record : Record = Record.{text: "quoted\"\n", number: -9223372036854775807 - 1}
            choice : Choice = Choice.value{7}
            number : f64 = 1.5
            limit : u64 = 9223372036854775807
            limit = limit * 2 + 1
            @assert(observe(record, choice, number, limit))
            return 0
        }
    "#;
    let output = execute(source, BuildProfile::Release, LinkMode::Libc, None);
    let report = String::from_utf8(output.stderr).required();
    assert_eq!(output.status.code(), Some(134), "{report}");
    for fragment in [
        "text: \"quoted\\x22\\x0a\"",
        "number: -9223372036854775808",
        "value: 7",
        "number: f64 = 0x1.8000000000000p0",
        "limit: u64 = 18446744073709551615",
    ] {
        assert!(report.contains(fragment), "missing {fragment}: {report}");
    }
}

#[test]
fn assertion_rejects_bad_arguments() {
    for (body, expected) in [
        ("@assert()".to_owned(), "@assert"),
        ("@assert(1)".to_owned(), "boolean condition"),
        ("@assert(true, 3)".to_owned(), "compile-time string"),
        ("@assert(true, \"message\", false)".to_owned(), "@assert"),
    ] {
        let source = format!("main :: proc() i32 {{ {body} return 0 }}");
        let output = crate::compile_text("invalid-assert.ysa", source).required();
        assert!(
            output.diagnostics.iter().any(
                |diagnostic| diagnostic.span.is_some() && diagnostic.message.contains(expected)
            ),
            "{:?}",
            output.diagnostics
        );
        assert!(output.mir.is_none());
    }
}

#[test]
fn assertion_rejects_excessive_captures() {
    let params = (0..65)
        .map(|index| format!("p{index}: i32"))
        .collect::<Vec<_>>()
        .join(", ");
    let args = vec!["x"; 65].join(", ");
    let source = format!(
        "check :: proc({params}) bool {{ return true }} main :: proc() i32 {{ x : i32 = 1 @assert(check({args})) return 0 }}"
    );
    let output = crate::compile_text("invalid-assert.ysa", source).required();
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.span.is_some()
                && diagnostic.message.contains("64 captured expressions")),
        "{:?}",
        output.diagnostics
    );
    assert!(output.mir.is_none());
}

#[test]
fn assertion_imported_comptime_failure_keeps_its_defining_source() {
    let directory = unique_temp_dir("ysa-imported-assertion").required();
    fs::create_dir_all(&directory).required();
    let helper = directory.join("helper.ysa");
    let root = directory.join("main.ysa");
    let source = "pub Checked :: comptime proc(size: i32) type {\n    @assert(size > 0, \"size must be positive\")\n    return struct { value: i32 }\n}\n";
    fs::write(&helper, source).required();
    fs::write(&root, "helper :: @import(\"./helper.ysa\")\nmain :: proc(value: helper.Checked(0)) i32 { return value.value }").required();
    let output = compile_path(root.to_str().required()).required();
    let assertion = output
        .diagnostics
        .iter()
        .find(|d| d.message.contains("size = 0"))
        .required();
    assert_eq!(assertion.source_path.as_deref(), helper.to_str());
    assert_eq!(
        assertion.span.required().start,
        source.find("@assert").required()
    );
    assert!(output.mir.is_none());
    fs::remove_dir_all(directory).required();
}

#[test]
fn native_assertion_in_imported_generated_method_keeps_original_source() {
    let directory = unique_temp_dir("ysa-generated-assertion").required();
    fs::create_dir_all(&directory).required();
    let helper = directory.join("helper.ysa");
    let root = directory.join("main.ysa");
    fs::write(&helper, "pub Box :: comptime proc(T: type) type {\n    return struct {\n        value: T,\n        check :: proc(self: @This()) void {\n            @assert(self.value == 0, \"generated method\")\n        }\n    }\n}\n").required();
    fs::write(&root, "helper :: @import(\"./helper.ysa\")\nmain :: proc() i32 { item : helper.Box(i32) = helper.Box(i32).{value: 9} item.check() return 0 }").required();
    let artifact = build_native_executable(
        root.to_str().required(),
        &NativeBuildOptions {
            target: native_e2e_target(),
            output_path: Some(directory.join("assertion")),
            ..NativeBuildOptions::default()
        },
    )
    .required();
    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    let report = String::from_utf8(output.stderr).required();
    assert_eq!(output.status.code(), Some(134), "{report}");
    assert!(
        report.contains("helper.ysa:5:13: assertion failed"),
        "{report}"
    );
    assert!(report.contains("self.value: i32 = 9"), "{report}");
    fs::remove_dir_all(directory).required();
}
