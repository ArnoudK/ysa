use std::fmt::Debug;

use crate::format_source;

trait Required<T> {
    fn required(self) -> T;
}

trait RequiredSpan {
    fn required_span(self) -> ysa_diagnostics::Span;
}

impl RequiredSpan for Option<ysa_diagnostics::Span> {
    fn required_span(self) -> ysa_diagnostics::Span {
        match self {
            Some(span) => span,
            None => panic!("diagnostic must carry a source location"),
        }
    }
}

impl<T, E: Debug> Required<T> for Result<T, E> {
    fn required(self) -> T {
        match self {
            Ok(value) => value,
            Err(error) => panic!("test operation failed: {error:?}"),
        }
    }
}

#[test]
fn formats_current_language_surface() {
    let source = r"
main::proc(input:mut Vec2,)i64{
value::1
typed:i64:value
counter:=1
return value
}

Vec2::struct{
y:i64,
x:i64,
}
";

    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "main :: proc(\n    input: mut Vec2,\n) i64 {\n    value :: 1\n    typed : i64 : value\n    counter := 1\n    return value\n}\n\nVec2 :: struct {\n    y: i64,\n    x: i64,\n}\n"
    );
}

#[test]
fn preserves_definition_notes() {
    let source = r"
; note
main :: proc () {
    ; local note
    value :: 1
    return value
}
";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "; note\nmain :: proc() {\n    ; local note\n    value :: 1\n    return value\n}\n"
    );
}

#[test]
fn formats_public_opaque_handles() {
    let formatted = format_source("; native handle\npub Handle::opaque\n").required();
    assert_eq!(formatted, "; native handle\npub Handle :: opaque\n");
}

#[test]
fn formats_native_export_symbol_controls() {
    let formatted = format_source(
        "@export(.c,\"ysa_value\",value,[.weak,.hidden,.section(\".text.value\"),.alias(\"ysa_alias\")])\n",
    )
    .required();
    assert_eq!(
        formatted,
        "@export(.c, \"ysa_value\", value, [.weak, .hidden, .section(\".text.value\"), .alias(\"ysa_alias\")])\n"
    );
}

#[test]
fn formats_nested_struct_members() {
    let source = r"
Vec2::struct{
x:i64,
zero::proc()Vec2{
return value
}
}
";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "Vec2 :: struct {\n    x: i64,\n    zero :: proc() Vec2 {\n        return value\n    }\n}\n"
    );
}

#[test]
fn formats_nested_tag_members() {
    let source = r"
Node::struct{
Kind::tag{
leaf:void,
bare,
value:u32,
}
}
";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "Node :: struct {\n    Kind :: tag {\n        leaf,\n        bare,\n        value: u32,\n    }\n}\n"
    );
}

#[test]
fn formats_tag_representations() {
    let source = "Style::tag( u32 ){body,title,}\n";
    let formatted = format_source(source).required();
    assert_eq!(formatted, "Style :: tag(u32) {\n    body,\n    title,\n}\n");
    assert_eq!(format_source(&formatted).required(), formatted);
}

#[test]
fn formats_const_items_and_nested_const_members() {
    let source = r"
Name::@This()

Bar::struct{
Foo::42
}
";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "Name :: @This()\n\nBar :: struct {\n    Foo :: 42\n}\n"
    );
}

#[test]
fn formats_declaration_level_tests() {
    assert_eq!(
        format_source("test \"works\"{check(true)}").required(),
        "test \"works\" {\n    check(true)\n}\n"
    );
}

#[test]
fn formats_recursive_match_patterns_and_guards() {
    let source = "main::proc(value:?Message)i32{match value{Some(.payload|{code:item}|)if item==7=>{return item}_=>{return 0}}}";
    assert_eq!(
        format_source(source).required(),
        "main :: proc(value: ?Message) i32 {\n    match value {\n        Some(.payload |{ code: item }|) if item == 7 => { return item }\n        _ => { return 0 }\n    }\n}\n"
    );
}

#[test]
fn formats_escaped_string_literals() {
    let source = "main::proc(){\nvalue::\"line\\n\\\"quoted\\\"\"\n}\n";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "main :: proc() {\n    value :: \"line\\n\\\"quoted\\\"\"\n}\n"
    );
}

#[test]
fn formats_control_characters_as_byte_escapes() {
    let source = "main :: proc() {\n    value :: \"\\x1b[1m\\u{1F600}\\x41\"\n}\n";
    assert_eq!(
        format_source(source).required(),
        "main :: proc() {\n    value :: \"\\x1b[1m\u{1F600}A\"\n}\n"
    );
}

#[test]
fn formats_slice_and_pointer_types() {
    let source = r#"
main::proc(input:[]mut i64,unknown:[*]mut u8,inline:[3]i32,ptr:^f32,)string{
view:[]mut u8:input
values:[3]i32:[1,2,3]
head:^i32:ptr
return "ok"
}
"#;
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "main :: proc(\n    input: []mut i64,\n    unknown: [*]mut u8,\n    inline: [3]i32,\n    ptr: ^f32,\n) string {\n    view : []mut u8 : input\n    values : [3]i32 : [1, 2, 3]\n    head : ^i32 : ptr\n    return \"ok\"\n}\n"
    );
}

#[test]
fn formats_negative_integer_literals() {
    let source = r"
main::proc()i32{
value:i32:-12
return value
}
";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "main :: proc() i32 {\n    value : i32 : -12\n    return value\n}\n"
    );
}

#[test]
fn formats_for_loops() {
    let source = r"
main::proc(args:[]string,)i32{
sum:=0
for 0..<10|index|{
sum=sum+index
}
for args|index,item|{
sum=sum+index
sum=sum+item.len
}
return sum
}
";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "main :: proc(\n    args: []string,\n) i32 {\n    sum := 0\n    for 0..<10 |index| {\n        sum = sum + index\n    }\n    for args |index, item| {\n        sum = sum + index\n        sum = sum + item.len\n    }\n    return sum\n}\n"
    );
}

#[test]
fn formats_while_loops_and_pointer_ops() {
    let source = r"
main::proc(ptr:^mut i32,)i32{
running:=true
while running{
ptr^=7
running=false
}
return ptr^
}
";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "main :: proc(\n    ptr: ^mut i32,\n) i32 {\n    running := true\n    while running {\n        ptr^ = 7\n        running = false\n    }\n    return ptr^\n}\n"
    );
}

#[test]
fn formats_asm_operands_with_quoted_registers_and_is_stable() {
    let source = concat!(
        "pub main :: proc() i64 {\n",
        "    a : mut i64 = 6\n",
        "    b : mut i64 = 7\n",
        "    sum : mut i64 = 0\n",
        "    @asm([\"movq $1, $0; addq $2, $0\"], [out (\"rax\") sum,\n",
        "        in (\"rdi\") a, in (\"rsi\") b], [\"memory\"])\n",
        "    return sum - a - b\n",
        "}\n",
    );
    let formatted = format_source(source).required();
    for clause in [
        "@asm(",
        "[",
        "\"movq $1, $0; addq $2, $0\",",
        "],",
        "out (\"rax\") sum,",
        "in (\"rdi\") a,",
        "in (\"rsi\") b,",
        "[\"memory\"],",
    ] {
        assert!(
            formatted.contains(clause),
            "formatted output must contain `{clause}`:\n{formatted}"
        );
    }
    let reformatted = format_source(&formatted).required();
    assert_eq!(
        formatted, reformatted,
        "formatting asm must be stable across runs"
    );
}

#[test]
fn formats_asm_recursion_contract_option_array() {
    for (source, expected) in [
        (
            r#"main :: proc() void { @asm(["nop"], [], [], [.non_recursive]) }"#,
            "[.non_recursive],",
        ),
        (
            r#"main :: proc() void { @asm(["ud2"], [], [], [.noreturn, .non_recursive]) }"#,
            "[.noreturn, .non_recursive],",
        ),
    ] {
        let formatted = format_source(source).required();
        assert!(formatted.contains(expected), "{formatted}");
        assert_eq!(format_source(&formatted).required(), formatted);
    }
}

#[test]
fn nested_expression_blocks_keep_their_enclosing_indentation() {
    let source = "main::proc(){while true {value::read() catch |_| {\ngive Item.{\nfield:3}}}}";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "main :: proc() {\n    while true {\n        value :: read() catch |_| {\n            give Item.{\n                field: 3,\n            }\n        }\n    }\n}\n"
    );
    assert_eq!(format_source(&formatted).required(), formatted);

    let source =
        "Box::comptime proc() type {return struct {value:i32,read::proc() i32 {return 0}}}";
    let formatted = format_source(source).required();
    assert!(formatted.contains("    return struct {\n        value: i32,\n        read :: proc() i32 {\n            return 0\n        }\n    }"), "{formatted}");
    assert_eq!(format_source(&formatted).required(), formatted);
}

#[test]
fn preserves_cleanup_modes() {
    let source = "main::proc(){defer{\ncleanup()}\nerrdefer{rollback()}}";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "main :: proc() {\n    defer {\n        cleanup()\n    }\n    errdefer { rollback() }\n}\n"
    );
    assert_eq!(format_source(&formatted).required(), formatted);
}

#[test]
fn formats_logical_operators_on_one_line() {
    let source =
        "check :: proc(flag: bool) bool {\n    return flag or false and\n        not flag\n}\n";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "check :: proc(flag: bool) bool {\n    return flag or false and not flag\n}\n"
    );
    assert_eq!(format_source(&formatted).required(), formatted);
}

#[test]
fn keeps_parameters_on_one_line_unless_the_list_ends_with_a_comma() {
    let inline = "add :: proc(a: i32, b: i32) i32 {\n    return a + b\n}\n";
    assert_eq!(format_source(inline).required(), inline);
    let trailing = "add :: proc(a: i32, b: i32,) i32 {\n    return a + b\n}\n";
    assert_eq!(
        format_source(trailing).required(),
        "add :: proc(\n    a: i32,\n    b: i32,\n) i32 {\n    return a + b\n}\n"
    );
}

#[test]
fn comments_stay_before_the_code_that_follows_them() {
    let canonical = "\
; file header

; main note
main :: proc(flag: bool) {
    ; before a statement
    value :: Pair.{
        ; the left side
        left: 1,
        right: 2,
        ; after the last field
    }
    match flag {
        ; the common case
        true => {
            ; inside an arm
            return
        }
        false => {}
    }
    ; at the end of the body
}

Pair :: struct {
    ; left half
    left: i32,
    right: i32,
}
; end of file
";
    let unindented: String = canonical
        .lines()
        .flat_map(|line| [line.trim_start(), "\n"])
        .collect();
    let spread = unindented.replace("\n\n", "\n\n\n\n");
    assert_eq!(format_source(&spread).required(), canonical);
    assert_eq!(format_source(canonical).required(), canonical);
}

#[test]
fn comments_after_code_or_inside_expressions_are_located_errors() {
    for (source, comment) in [
        ("main :: proc() {} ; trailing\n", "; trailing"),
        (
            "main :: proc() {\n    call(\n        ; inside\n        1,\n    )\n}\n",
            "; inside",
        ),
        ("add :: proc(\n    ; first\n    a: i32,\n) {}\n", "; first"),
    ] {
        let Err(crate::FormatError::Parse(diagnostics)) = format_source(source) else {
            panic!("a comment that cannot stay in place must be reported: {source}");
        };
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        let span = diagnostics[0].span.required_span();
        assert_eq!(&source[span.start..span.end], comment);
        assert!(
            diagnostics[0]
                .message
                .contains("cannot format this comment")
        );
    }
}

#[test]
fn blank_lines_collapse_to_one_and_never_open_or_close_a_block() {
    let source = "a :: 1\nb :: 2\n\n\n\nmain :: proc() {\n\n    x :: 1\n\n\n    y :: 2\n\n}\n";
    assert_eq!(
        format_source(source).required(),
        "a :: 1\nb :: 2\n\nmain :: proc() {\n    x :: 1\n\n    y :: 2\n}\n"
    );
}

#[test]
fn short_blocks_and_struct_values_keep_the_line_layout_they_were_written_with() {
    let canonical = "\
check :: proc(flag: bool) Pair {
    match flag {
        true => { return Pair.{left: 1, right: 2} }
        false => {
            return Pair.{
                left: 2,
                right: 1,
            }
        }
    }
    value :: read() catch |_| { return Pair.{} }
    defer { cleanup() }
    return value
}
";
    assert_eq!(format_source(canonical).required(), canonical);
    assert_eq!(
        format_source(
            "main :: proc() {\n    match a {\n        _ => { match b { _ => {} } }\n    }\n}\n"
        )
        .required(),
        "main :: proc() {\n    match a {\n        _ => {\n            match b {\n                _ => {}\n            }\n        }\n    }\n}\n"
    );
}

#[test]
fn semicolons_inside_strings_are_not_comments() {
    assert_eq!(
        format_source("value::\"; string content\"\n").required(),
        "value :: \"; string content\"\n"
    );
}

#[test]
fn numeric_literals_keep_the_spelling_they_were_written_with() {
    for literal in [
        "0xFF_80_00",
        "0b1010_0101",
        "0o755",
        "1_000_000",
        "007",
        "12345.125",
        "1_000.000_1",
        "0.000000000000000000000000000000000000000000000000000001",
    ] {
        let source = format!("value :: {literal}\n");
        assert_eq!(format_source(&source).required(), source);
    }
    let source = "pick :: proc(value: u8) u8 {\n    match value {\n        0x00 ..< 0x20 => { return 0 }\n        0b1 => { return 1 }\n        _ => { return 2 }\n    }\n}\n";
    let formatted = format_source(source).required();
    assert!(formatted.contains("0x00..<0x20 =>"), "{formatted}");
    assert!(formatted.contains("0b1 =>"), "{formatted}");
}

#[test]
fn proc_types_keep_mutability_trailing_commas_and_an_omitted_return_type() {
    let source = "Box :: struct {\n    use :: proc(callback: proc(value: mut i32,),) {}\n}\n";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "Box :: struct {\n    use :: proc(\n        callback: proc(\n            value: mut i32,\n        ),\n    ) {}\n}\n"
    );
    assert_eq!(format_source(&formatted).required(), formatted);
}

#[test]
fn asm_strings_are_escaped_and_round_trip() {
    let source = r#"main :: proc() { @asm(["say \"hello\"\\path\n"], [], ["reg\"name"]) }"#;
    let formatted = format_source(source).required();
    let parsed = ysa_syntax::parse(&formatted);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert!(
        formatted.contains(r#""say \"hello\"\\path\n""#),
        "{formatted}"
    );
    assert!(formatted.contains(r#""reg\"name""#), "{formatted}");
    assert_eq!(format_source(&formatted).required(), formatted);
}

#[test]
fn invalid_expressions_are_never_formatted() {
    let source = "main :: proc() {\n    x := foo.\n    f(a, , b)\n}\n";
    let Err(crate::FormatError::Parse(diagnostics)) = format_source(source) else {
        panic!("source with parse errors must not be formatted");
    };
    assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");

    let parsed = ysa_syntax::parse(source);
    let Err(crate::FormatError::Parse(diagnostics)) = crate::format_module(&parsed.module) else {
        panic!("invalid expressions must not be rendered as source");
    };
    assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.message.contains("no valid source syntax"))
    );
}

#[test]
fn parsed_modules_with_invalid_types_return_a_located_error() {
    let mut parsed = ysa_syntax::parse("main :: proc(value: i32) {}\n");
    let module = std::sync::Arc::make_mut(&mut parsed.module);
    let ysa_syntax::ItemSyntax::Proc(proc) = &mut module.items[0] else {
        panic!("expected proc");
    };
    let span = proc.params[0].name_span;
    proc.params[0].ty = ysa_syntax::TypeSyntax::Invalid { span };
    let Err(crate::FormatError::Parse(diagnostics)) = crate::format_module(module) else {
        panic!("invalid types must not be rendered as source");
    };
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].span, Some(span));
}

#[test]
fn keeps_written_groups_and_drops_their_inner_line_breaks() {
    let source = "check :: proc(a: i32, b: i32) i32 {\n    return (a + b) * (\n        a - b\n    ) - -(a)\n}\n";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "check :: proc(a: i32, b: i32) i32 {\n    return (a + b) * (a - b) - -(a)\n}\n"
    );
    assert_eq!(format_source(&formatted).required(), formatted);
}

#[test]
fn empty_blocks_stay_on_one_line() {
    let source = "check :: proc(flag: bool) {\n    match flag {\n        true => {}\n        false => {\n        }\n    }\n    while false {}\n    defer {}\n}\n";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "check :: proc(flag: bool) {\n    match flag {\n        true => {}\n        false => {}\n    }\n    while false {}\n    defer {}\n}\n"
    );
    assert_eq!(format_source(&formatted).required(), formatted);
}

#[test]
fn not_equal_operators_keep_their_spelling() {
    assert_eq!(
        format_source("same :: 1!=2\nfloats :: 0.5!=.0.25\n").required(),
        "same :: 1 != 2\nfloats :: 0.5 !=. 0.25\n"
    );
}

#[test]
fn bare_give_stays_bare() {
    let source = "main :: proc() void {\n    close() catch |_| { give }\n}\n";
    assert_eq!(format_source(source).required(), source);
}
