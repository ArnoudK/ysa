use super::helpers::*;

fn execute(source: &str, profile: BuildProfile, link_mode: LinkMode) -> std::process::Output {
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
    let artifact = build_native_executable(path.to_str().required(), &options).required();
    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .output()
        .required();
    fs::remove_dir_all(directory).required();
    output
}

#[test]
fn native_assertion_reports_values_and_unicode_location_in_dev_and_release() {
    let source = "check :: proc(index: i32, count: u64) void {\n    match \"日本\" { _ => { @assert(@intCast(i64, index) + @intCast(i64, index) > @intCast(i64, count), \"index must exceed count\") } }\n}\nmain :: proc() i32 {\n    check(-12, 8)\n    return 0\n}";
    for profile in [BuildProfile::Dev, BuildProfile::Release] {
        let output = execute(source, profile, LinkMode::Libc);
        let report = String::from_utf8(output.stderr).required();
        assert_eq!(output.status.code(), Some(134), "{report}");
        for fragment in [
            "main.ysa:2:25: assertion failed in check",
            "  @intCast(i64, index) + @intCast(i64, index) > @intCast(i64, count)\n",
            "message: index must exceed count",
            "partial trace",
        ] {
            assert!(report.contains(fragment), "missing {fragment}: {report}");
        }
        assert_eq!(
            report
                .lines()
                .filter(|line| line.starts_with("  index:") || line.starts_with("  count:"))
                .collect::<Vec<_>>(),
            [
                "  index: i32 = -12 (at 2:47)",
                "  index: i32 = -12 (at 2:70)",
                "  count: u64 = 8 (at 2:93)",
            ],
            "{report}"
        );
    }
}

/// Sealed allocation fails through the allocator error path, so callers recover with `catch`
/// instead of aborting, in every profile.
#[test]
fn sealed_std_init_allocator_rejects_late_allocation() {
    let source = r#"
        std :: @import("std")
        main :: proc() i32 {
            phase : mut std.mem.InitPhase = std.mem.init_phase()
            backing :: std.mem.CBytesAllocator.{}
            phase_alloc : mut std.mem.InitAllocator = std.mem.init_allocator(backing.allocator(), ^phase)
            values :: phase_alloc.allocator().alloc(u8, 1) catch |_| { return 1 }
            values[0] = 42
            copy : mut std.mem.InitAllocator = phase_alloc
            phase_alloc.seal()
            @assert(values[0] == 42)
            late :: copy.allocator().alloc(u8, 1) catch |_| { return 7 }
            return @intCast(i32, late.len)
        }
    "#;
    for profile in [BuildProfile::Dev, BuildProfile::Release] {
        let output = execute(source, profile, LinkMode::Libc);
        let report = String::from_utf8(output.stderr).required();
        assert_eq!(output.status.code(), Some(7), "{profile:?}: {report}");
    }
}

#[test]
fn sealed_std_init_allocator_rejects_growth_through_allocator_interface() {
    let source = r#"
        std :: @import("std")
        main :: proc() i32 {
            phase : mut std.mem.InitPhase = std.mem.init_phase()
            backing :: std.mem.CBytesAllocator.{}
            phase_alloc : mut std.mem.InitAllocator = std.mem.init_allocator(backing.allocator(), ^phase)
            allocator : std.mem.Allocator = phase_alloc.allocator()
            numbers : mut std.vec.Vec(u8) = std.vec.Vec(u8).init()
            numbers.append(allocator, 41) catch |_| { return 1 }
            phase_alloc.seal()
            numbers.append(allocator, 42) catch |_| { return 7 }
            return 0
        }
    "#;
    for profile in [BuildProfile::Dev, BuildProfile::Release] {
        let output = execute(source, profile, LinkMode::Libc);
        let report = String::from_utf8(output.stderr).required();
        assert_eq!(output.status.code(), Some(7), "{profile:?}: {report}");
    }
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
    let output = execute(source, BuildProfile::Release, LinkMode::Libc);
    let report = String::from_utf8(output.stderr).required();
    assert_eq!(output.status.code(), Some(134), "{report}");
    assert!(report.contains("value: i32 = 46"), "{report}");
    assert!(report.contains("message: private helpers"), "{report}");
}

#[test]
fn native_assertion_marks_skipped_values_and_bypasses_defer() {
    let source = r#"
        stop :: proc() bool {
            @assert(false, "must not execute")
            return true
        }
        main :: proc() i32 {
            defer { @assert(false, "must not clean up") }
            present : ?bool = Some(false)
            @assert(present orelse stop(), "expected failure")
            return 0
        }
    "#;
    let output = execute(source, BuildProfile::Dev, LinkMode::Libc);
    let report = String::from_utf8(output.stderr).required();
    assert_eq!(output.status.code(), Some(134), "{report}");
    assert!(
        report.contains("stop(): bool = <not evaluated> (at 9:36)"),
        "{report}"
    );
    assert!(report.contains("present: ?bool = Some(false)"), "{report}");
    assert!(report.contains("expected failure"), "{report}");
    assert!(!report.contains("must not"), "{report}");
}

#[test]
fn native_assertion_test_selection_preserves_spans_and_separates_cached_objects() {
    let directory = unique_temp_dir("ysa-assertion-cache").required();
    fs::create_dir_all(&directory).required();
    fs::write(
        directory.join("build.ysa"),
        r#"
        std :: @import("std")
        build :: comptime proc(config: std.build.Config) std.build.Graph {
            graph : mut std.build.Graph = std.build.graph("assertion_cache", config)
            graph.executables = []
            return graph
        }
    "#,
    )
    .required();
    let path = directory.join("checks.ysa");
    let source = "test \"unselected 日本\" {\n    unused :: @import(\"./missing.ysa\")\n    @assert(false, \"unselected\")\n}\ntest \"first\" { @assert(false, \"first\") }\ntest \"second\" { @assert(false, \"second\") }\n";
    fs::write(&path, source).required();
    let options = NativeBuildOptions {
        target: native_e2e_target(),
        output_path: Some(directory.join("assertion")),
        ..NativeBuildOptions::default()
    };
    for (name, line, column) in [("first", 5, 16), ("second", 6, 17), ("first", 5, 16)] {
        let artifact =
            crate::build_native_test_executable(path.to_str().required(), source, name, &options)
                .required();
        let output = Command::new(&artifact.execution_plan.program)
            .args(&artifact.execution_plan.args)
            .output()
            .required();
        let report = String::from_utf8(output.stderr).required();
        assert_eq!(output.status.code(), Some(134), "{report}");
        assert!(
            report.contains(&format!("checks.ysa:{line}:{column}: assertion failed")),
            "{report}"
        );
        assert!(report.contains(&format!("message: {name}")), "{report}");
        assert!(!report.contains("unselected"), "{report}");
    }
    fs::remove_dir_all(directory).required();
}

#[test]
fn native_assertion_kernel_reporting_needs_no_libc() {
    if native_e2e_target().os() != ysa_target::TargetOs::Linux {
        return;
    }
    let output = execute(
        "main :: proc() i32 {\n    @assert(false, \"without libc\")\n    return 0\n}",
        BuildProfile::Release,
        LinkMode::Kernel,
    );
    assert_eq!(output.status.code(), Some(134));
    assert!(
        String::from_utf8(output.stderr)
            .required()
            .contains("message: without libc")
    );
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
    let output = execute(source, BuildProfile::Release, LinkMode::Libc);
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
        ("@assert()", "@assert"),
        ("@assert(1)", "boolean condition"),
        ("@assert(true, 3)", "compile-time string"),
        ("@assert(true, \"message\", false)", "@assert"),
    ] {
        let source = format!("main :: proc() i32 {{\n    {body}\n    return 0\n}}");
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
        "check :: proc({params}) bool {{ return true }}\nmain :: proc() i32 {{\n    x : i32 = 1\n    @assert(check({args}))\n    return 0\n}}"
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
fn assertion_imported_comptime_failure_reaches_driver_and_editor_at_its_source() {
    let directory = unique_temp_dir("ysa-imported-assertion").required();
    fs::create_dir_all(&directory).required();
    let helper = directory.join("helper.ysa");
    let root = directory.join("main.ysa");
    let source = "pub Checked :: comptime proc(size: i32) type {\n    @assert(size > 0, \"size must be positive\")\n    return struct { value: i32 }\n}\n";
    fs::write(&helper, source).required();
    fs::write(&root, "helper :: @import(\"./helper.ysa\")\nmain :: proc(value: helper.Checked(0)) i32 { return value.value }").required();
    let output = compile_path(root.to_str().required()).required();
    assert_eq!(
        output.db.full_diagnostics(output.source_id),
        output.diagnostics
    );
    let assertion = output
        .diagnostics
        .iter()
        .find(|d| d.message.contains("size = 0"))
        .required();
    assert!(
        assertion.message.contains("size must be positive"),
        "{assertion:?}"
    );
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
    fs::write(&root, "helper :: @import(\"./helper.ysa\")\nmain :: proc() i32 {\n    item : helper.Box(i32) = helper.Box(i32).{value: 9}\n    item.check()\n    return 0\n}").required();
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
    assert!(report.contains("self.value: i32 = 9 (at 5:21)"), "{report}");
    fs::remove_dir_all(directory).required();
}

#[test]
fn native_slice_from_null_pointer_reports_source() {
    let source = r"
        main :: proc() i32 {
            bytes :: @sliceFromPtr(@null([*]mut u8), 1)
            return @intCast(i32, bytes.len)
        }
    ";
    let output = execute(source, BuildProfile::Dev, LinkMode::Libc);
    let report = String::from_utf8(output.stderr).required();
    assert_eq!(output.status.code(), Some(134), "{report}");
    assert!(
        report.contains("non-empty slice requires a non-null pointer"),
        "{report}"
    );
    assert!(
        report.contains(":3:13: checked operation failed"),
        "{report}"
    );
}
