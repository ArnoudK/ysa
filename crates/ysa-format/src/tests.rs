use std::fmt::Debug;

use crate::format_source;

trait Required<T> {
    fn required(self) -> T;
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
        "main :: proc(\n    input: mut Vec2,\n) i64 {\n    value :: 1\n    typed : i64 : value\n    counter := 1\n    return value\n}\n\nVec2 :: struct {\n    y : i64,\n    x : i64,\n}\n"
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
        "Vec2 :: struct {\n    x : i64,\n    zero :: proc() Vec2 {\n        return value\n    }\n}\n"
    );
}

#[test]
fn formats_nested_tag_members() {
    let source = r"
Node::struct{
Kind::tag{
leaf:void,
}
}
";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "Node :: struct {\n    Kind :: tag {\n        leaf : void,\n    }\n}\n"
    );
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
        "main :: proc(value: ?Message) i32 {\n    match value {\n        Some(.payload |{ code: item }|) if item == 7 => {\n            return item\n        }\n        _ => {\n            return 0\n        }\n    }\n}\n"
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
        "\"memory\",",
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
    let source = "main::proc(){while true {value::read() catch |_| {give Item.{field:3}}}}";
    let formatted = format_source(source).required();
    assert_eq!(
        formatted,
        "main :: proc() {\n    while true {\n        value :: read() catch |_| {\n            give Item.{\n                field: 3,\n            }\n        }\n    }\n}\n"
    );
    assert_eq!(format_source(&formatted).required(), formatted);

    let source =
        "Box::comptime proc() type {return struct {value:i32,read::proc() i32 {return 0}}}";
    let formatted = format_source(source).required();
    assert!(formatted.contains("    return struct {\n        value : i32,\n        read :: proc() i32 {\n            return 0\n        }\n    }"), "{formatted}");
    assert_eq!(format_source(&formatted).required(), formatted);
}

#[test]
fn preserves_cleanup_modes() {
    let source = "main::proc(){defer{cleanup()} errdefer{rollback()}}";
    let formatted = format_source(source).required();
    assert!(formatted.contains("    defer {\n        cleanup()\n    }"));
    assert!(formatted.contains("    errdefer {\n        rollback()\n    }"));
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
