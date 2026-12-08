use super::comptime_cleanup::evaluate;
use super::helpers::*;
use crate::*;

#[test]
fn comptime_loop_sources_keep_boundaries_captures_and_iteration_state() {
    let source = r#"
        Check :: comptime proc(values: []i64, expected: i64, position: u64) i64 {
            last : i64 = 0
            latest_index : u64 = 0
            active : bool = true
            while active {
                defer { active = false }
                last = 1
            }
            for 2..<4 |number| { last = number }
            @assert(last == 3)
            for 4..=4 |single| { last = single }
            for 8..<7 |unused| { @compileError("descending range must be empty") }
            for 9..=8 |unused_inclusive| { @compileError("descending range must be empty") }
            minimum : i64 = -9223372036854775807 - 1
            for minimum..<minimum |empty| { @compileError("minimum range must be empty") }
            for 9223372036854775807..=9223372036854775807 |edge| {
                @assert(edge == 9223372036854775807)
            }
            for values |item| { defer { last = item } }
            for values |index, another| {
                latest_index = index
                last = another
            }
            @assert(last == expected)
            @assert(latest_index == position)
            return last
        }
    "#;
    for (values, expected, position) in [(vec![], 4, 0), (vec![5, 6], 6, 1)] {
        let result = evaluate(
            source,
            vec![
                ComptimeValue::Array(values.into_iter().map(ComptimeValue::integer).collect()),
                ComptimeValue::integer(expected),
                ComptimeValue::integer(position),
            ],
        );
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        assert_eq!(
            result.value.as_ref().and_then(ComptimeValue::as_integer),
            Some(expected)
        );
    }
}

#[test]
fn comptime_labeled_exits_unwind_every_scope_before_reaching_the_target() {
    let source = r#"
        Check :: comptime proc(stop_early: bool) i64 {
            choice : i64 = 0
            outer_cleaned : bool = false
            inner_cleaned : bool = false
            for :outer 0..<3 |row| {
                defer {
                    @assert(inner_cleaned)
                    outer_cleaned = true
                }
                errdefer { @compileError("loop exits are successful scope exits") }
                inner_cleaned = false
                while true {
                    defer { inner_cleaned = true }
                    errdefer { @compileError("loop exits are successful scope exits") }
                    match row {
                        0 => { continue :outer }
                        1 => {
                            choice = row
                            match stop_early {
                                true => { break :outer }
                                false => { continue :outer }
                            }
                        }
                        _ => { break }
                    }
                }
                @assert(row == 2)
                choice = row
            }
            @assert(outer_cleaned)
            @assert(inner_cleaned)
            return choice
        }
    "#;
    for (stop_early, expected) in [(true, 1), (false, 2)] {
        let result = evaluate(source, vec![ComptimeValue::Bool(stop_early)]);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        assert_eq!(
            result.value.as_ref().and_then(ComptimeValue::as_integer),
            Some(expected)
        );
    }
}

#[test]
fn comptime_loops_preserve_give_return_and_error_cleanup() {
    let source = r"
        Failure :: error { bad }
        fail :: comptime proc() Failure!i64 { return Failure.bad }
        Check :: comptime proc(mode: i32) Failure!i64 {
            cleaned : bool = false
            inner_error : bool = false
            outer_error : bool = false
            expected_error :: mode > 0
            defer {
                @assert(cleaned)
                @assert(outer_error == expected_error)
            }
            errdefer { outer_error = true }
            value :: fail() catch |failure| {
                for 0..<1 |number| {
                    snapshot : i64 = number
                    defer {
                        @assert(inner_error == expected_error)
                        cleaned = true
                        snapshot = 9
                    }
                    errdefer { inner_error = true }
                    match mode {
                        0 => { give snapshot }
                        1 => { return failure }
                        _ => { return try fail() }
                    }
                }
                give 7
            }
            return value
        }
    ";
    for mode in 0..3 {
        let result = evaluate(source, vec![ComptimeValue::integer(mode)]);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ComptimeValue::ErrorUnion {
            is_error, value, ..
        } = result.value.required()
        else {
            panic!("expected typed error union");
        };
        assert_eq!(is_error, mode != 0);
        if mode == 0 {
            assert_eq!(value.as_integer(), Some(0));
        }
    }
}

#[test]
fn comptime_resource_limits_are_located_aborts_without_cleanup() {
    for (body, expected, location) in [
        (
            "while true { continue }",
            "exceeds 100000 loop iterations",
            "while",
        ),
        ("Check()", "exceeds 32 active procedure calls", "Check()"),
        (
            "for 0..<50001 |outer| { for 0..<1 |inner| {} }",
            "exceeds 100000 loop iterations",
            "for",
        ),
        (
            "walk()\n                walk()",
            "exceeds 100000 loop iterations",
            "for",
        ),
    ] {
        let source = format!(
            r#"
            walk :: comptime proc() void {{ for 0..<50001 |index| {{}} }}
            Check :: comptime proc() void {{
                defer {{ @compileError("cleanup must not execute") }}
                {body}
            }}
        "#
        );
        let result = evaluate(&source, Vec::new());
        assert!(result.value.is_none());
        assert_eq!(result.diagnostics.len(), 1, "{:?}", result.diagnostics);
        let diagnostic = &result.diagnostics[0];
        assert!(diagnostic.message.contains(expected), "{diagnostic:?}");
        assert_eq!(
            diagnostic.source_path.as_deref(),
            Some("cleanup-comptime.ysa")
        );
        let span = diagnostic.span.required();
        assert_eq!(&source[span.start..span.end], location);
    }
}
