use super::helpers::*;
use crate::comptime::DirectComptimeEvaluation;
use crate::*;

pub(super) fn evaluate(source: &str, args: Vec<ComptimeValue>) -> DirectComptimeEvaluation {
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let key = ModuleKey::SourcePath("cleanup-comptime.ysa".into());
    let typed = analyze_with_module_key(&parsed.module, key.clone());
    assert!(typed.diagnostics.is_empty(), "{:?}", typed.diagnostics);
    let declared = build_declared_module(&parsed.module, standalone_source_module_id(), key);
    let proc_syntax = parsed
        .module
        .items
        .iter()
        .find_map(|item| match item {
            syntax::ItemSyntax::Proc(proc) if proc.name == "Check" => Some(proc),
            _ => None,
        })
        .required();
    let proc_head = declared
        .source_heads
        .iter()
        .find_map(|head| match head {
            DeclHead::Proc(proc) if proc.name == "Check" => Some(proc.as_ref()),
            _ => None,
        })
        .required();
    evaluate_comptime_proc_with_modules(
        ComptimeModuleInput {
            module: &parsed.module,
            declared: &declared,
        },
        &[],
        &test_module_roots(),
        proc_syntax,
        proc_head,
        args,
    )
}

#[test]
fn comptime_cleanup_shares_reverse_order_and_respects_successful_inner_scopes() {
    let source = r#"
        Failure :: error { bad }
        outcome :: comptime proc() Failure!i32 { return Failure.bad }
        consume :: comptime proc(value: i32) i32 {
            @compileError("callee must not run after failed argument")
            return value
        }
        Check :: comptime proc(fail: bool) Failure!i32 {
            first : bool = false
            second : bool = false
            entered : bool = false
            defer {
                @assert(first)
                @assert(second)
                @assert(entered)
            }
            defer {
                @assert(second)
                @assert(entered)
                first = true
            }
            errdefer {
                @assert(not second)
                second = true
            }
            match fail {
                true => {
                    errdefer { entered = true }
                    return Failure.bad
                }
                false => {
                    errdefer { @compileError("successful scope must discard errdefer") }
                    defer { entered = true }
                    second = true
                }
            }
            return 7
        }
    "#;
    for (fail, exit) in [
        (false, "return Failure.bad"),
        (true, "return Failure.bad"),
        (true, "return outcome()"),
        (true, "return try outcome()"),
        (true, "return consume(try outcome())"),
    ] {
        let source = source.replace(
            "                    return Failure.bad",
            &format!("                    {exit}"),
        );
        let result = evaluate(&source, vec![ComptimeValue::Bool(fail)]);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        match result.value.required() {
            ComptimeValue::ErrorUnion {
                is_error: false,
                value,
                ..
            } if !fail => assert_eq!(value.as_integer(), Some(7)),
            ComptimeValue::ErrorUnion {
                is_error: true,
                value,
                ..
            } if fail => {
                assert!(matches!(*value, ComptimeValue::Variant { ref name, .. } if name == "bad"));
            }
            actual => panic!("unexpected return for fail={fail}: {actual:?}"),
        }
    }
}

#[test]
fn comptime_cleanup_retains_return_values_and_handles_void_exits() {
    for (return_type, exit, expected) in [
        ("bool", "return changed", ComptimeValue::Bool(false)),
        ("void", "return", ComptimeValue::Unit),
        ("void", "", ComptimeValue::Unit),
    ] {
        let source = format!(
            r"
            Check :: comptime proc() {return_type} {{
                changed : bool = false
                defer {{
                    @assert(changed)
                    defer {{ @assert(changed) }}
                }}
                defer {{ changed = true }}
                {exit}
            }}
        "
        );
        let result = evaluate(&source, Vec::new());
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        assert_eq!(result.value, Some(expected));
    }
}

/// Every way out of a comptime `catch` block, selected by `Check`'s mode.
const CATCH_EXITS: &str = r#"
        Failure :: error { bad }
        fetch :: comptime proc(fail: bool) Failure!i32 {
            match fail {
                true => { return Failure.bad }
                false => { return 42 }
            }
        }
        Check :: comptime proc(mode: i32) Failure!i32 {
            expected_error : bool = false
            match mode {
                2 => { expected_error = true }
                5 => { expected_error = true }
                6 => { expected_error = true }
                _ => {}
            }
            inner_saw : bool = false
            outer_error : bool = false
            defer {
                @assert(inner_saw)
                @assert(outer_error == expected_error)
            }
            errdefer { outer_error = true }
            match mode {
                0 => {
                    inner_saw = true
                    return fetch(false) catch |_| {
                        @compileError("successful value must skip catch")
                        give 0
                    }
                }
                1 => {
                    result :: fetch(true) catch |failure| {
                        errdefer { @compileError("give is a successful scope exit") }
                        defer { inner_saw = true }
                        match failure { .bad => { give 17 } }
                    }
                    @assert(inner_saw)
                    return result
                }
                2 => {
                    return fetch(true) catch |_| {
                        defer { @assert(inner_saw) }
                        errdefer { inner_saw = true }
                        return Failure.bad
                    }
                }
                3 => {
                    snapshot : i32 = 5
                    result :: fetch(true) catch |_| {
                        defer {
                            snapshot = 9
                            inner_saw = true
                        }
                        give snapshot
                    }
                    @assert(snapshot == 9)
                    @assert(inner_saw)
                    return result
                }
                4 => {
                    result :: fetch(true) catch {
                        defer { inner_saw = true }
                        nested :: fetch(true) catch |_| { give 9 }
                        give nested
                    }
                    return result
                }
                5 => {
                    return fetch(true) catch |_| {
                        defer { @assert(inner_saw) }
                        errdefer { inner_saw = true }
                        give try fetch(true)
                    }
                }
                _ => {
                    errdefer { inner_saw = true }
                    @assert(try fetch(true) > 0)
                    return 0
                }
            }
        }
    "#;

#[test]
fn comptime_catch_give_and_propagation_preserve_scope_state_and_cleanup() {
    for (mode, expected) in [
        (0, Some(42)),
        (1, Some(17)),
        (2, None),
        (3, Some(5)),
        (4, Some(9)),
        (5, None),
        (6, None),
    ] {
        let result = evaluate(CATCH_EXITS, vec![ComptimeValue::integer(mode)]);
        assert!(
            result.diagnostics.is_empty(),
            "mode={mode}: {:?}",
            result.diagnostics
        );
        let ComptimeValue::ErrorUnion {
            is_error, value, ..
        } = result.value.required()
        else {
            panic!("expected an error union");
        };
        assert_eq!(is_error, expected.is_none(), "mode={mode}");
        if let Some(expected) = expected {
            assert_eq!(value.as_integer(), Some(expected));
        }
    }
}

#[test]
fn comptime_error_union_types_survive_local_and_field_reassignment() {
    let source = r"
        Failure :: error { bad }
        State :: struct { result: Failure!i32 }
        Check :: comptime proc() i32 {
            pending : Failure!i32 = 1
            pending = Failure.bad
            first :: pending catch |_| { give 7 }
            @assert(first == 7)
            pending = 9
            second :: pending catch |_| { give 0 }
            @assert(second == 9)
            state : mut State = State.{ result: 42 }
            state.result = Failure.bad
            field :: state.result catch |_| { give 17 }
            @assert(field == 17)
            state.result = 42
            return state.result catch |_| { give 0 }
        }
    ";
    let result = evaluate(source, Vec::new());
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert_eq!(
        result.value.as_ref().and_then(ComptimeValue::as_integer),
        Some(42)
    );
}

#[test]
fn comptime_generated_struct_values_reuse_their_field_types() {
    let source = r"
        Failure :: error { bad }
        Record :: comptime proc() type { return struct { value: Failure!i32 } }
        make :: comptime proc(number: i32) Record() { return Record().{ value: number } }
        Check :: comptime proc() i32 {
            first :: make(1)
            first_number :: first.value catch |_| { give 0 }
            @assert(first_number == 1)
            second : mut Record() = make(2)
            second.value = Failure.bad
            return second.value catch |_| { give 7 }
        }
    ";
    let result = evaluate(source, Vec::new());
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert_eq!(
        result.value.as_ref().and_then(ComptimeValue::as_integer),
        Some(7)
    );
}

#[test]
fn comptime_nested_error_unions_keep_the_inner_error_as_a_successful_payload() {
    let source = r"
        Outer :: error { stopped }
        Inner :: error { bad }
        inner :: comptime proc() Inner!i32 { return Inner.bad }
        outer :: comptime proc() Outer!Inner!i32 { return inner() }
        Check :: comptime proc() i32 {
            pending : Inner!i32 = outer() catch |_| { give inner() }
            return pending catch |_| { give 7 }
        }
    ";
    let result = evaluate(source, Vec::new());
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert_eq!(
        result.value.as_ref().and_then(ComptimeValue::as_integer),
        Some(7)
    );
}

#[test]
fn failed_comptime_assertions_do_not_unwind_cleanup() {
    let source = r#"
        Check :: comptime proc() void {
            defer { @compileError("cleanup must not execute") }
            @assert(false, "stop here")
        }
    "#;
    let result = evaluate(source, Vec::new());
    assert!(result.value.is_none());
    assert_eq!(result.diagnostics.len(), 1, "{:?}", result.diagnostics);
    let diagnostic = &result.diagnostics[0];
    assert!(diagnostic.message.contains("stop here"), "{diagnostic:?}");
    assert!(!diagnostic.message.contains("cleanup must not execute"));
    assert_eq!(
        diagnostic.source_path.as_deref(),
        Some("cleanup-comptime.ysa")
    );
    assert!(source[diagnostic.span.required().start..].starts_with("@assert("));
}
