use crate::format_source;

#[test]
fn formats_current_language_surface() {
    let source = r#"
main::proc(input:mut Vec2,)isize{
value::1
typed:isize:value
counter:=1
return value
}

Vec2::struct{
y:isize,
x:isize,
}
"#;

    let formatted = format_source(source).unwrap();
    assert_eq!(
        formatted,
        "main :: proc(\n    input: mut Vec2,\n) isize {\n    value :: 1\n    typed : isize : value\n    counter := 1\n    return value\n}\n\nVec2 :: struct {\n    y : isize,\n    x : isize,\n}\n"
    );
}

#[test]
fn preserves_definition_notes() {
    let source = r#"
; note
main :: proc () {
    ; local note
    value :: 1
    return value
}
"#;
    let formatted = format_source(source).unwrap();
    assert_eq!(
        formatted,
        "; note\nmain :: proc() {\n    ; local note\n    value :: 1\n    return value\n}\n"
    );
}

#[test]
fn formats_nested_struct_members() {
    let source = r#"
Vec2::struct{
x:isize,
zero::proc()Vec2{
return value
}
}
"#;
    let formatted = format_source(source).unwrap();
    assert_eq!(
        formatted,
        "Vec2 :: struct {\n    x : isize,\n    zero :: proc() Vec2 {\n        return value\n    }\n}\n"
    );
}

#[test]
fn formats_nested_tag_members() {
    let source = r#"
Node::struct{
Kind::tag{
leaf:void,
}
}
"#;
    let formatted = format_source(source).unwrap();
    assert_eq!(
        formatted,
        "Node :: struct {\n    Kind :: tag {\n        leaf : void,\n    }\n}\n"
    );
}

#[test]
fn formats_const_items_and_nested_const_members() {
    let source = r#"
Name::@This()

Bar::struct{
Foo::42
}
"#;
    let formatted = format_source(source).unwrap();
    assert_eq!(
        formatted,
        "Name :: @This()\n\nBar :: struct {\n    Foo :: 42\n}\n"
    );
}

#[test]
fn formats_import_calls() {
    let source = r#"
main::proc(){
std::@import("std")
debug::std.debug
}
"#;
    let formatted = format_source(source).unwrap();
    assert_eq!(
        formatted,
        "main :: proc() {\n    std :: @import(\"std\")\n    debug :: std.debug\n}\n"
    );
}

#[test]
fn formats_slice_and_pointer_types() {
    let source = r#"
main::proc(input:[]mut i64,ptr:^f32,)string{
view:[](.c_alloc)mut u8:input
head:^i32:ptr
return "ok"
}
"#;
    let formatted = format_source(source).unwrap();
    assert_eq!(
        formatted,
        "main :: proc(\n    input: []mut i64,\n    ptr: ^f32,\n) string {\n    view : [](.c_alloc)mut u8 : input\n    head : ^i32 : ptr\n    return \"ok\"\n}\n"
    );
}

#[test]
fn formats_negative_integer_literals() {
    let source = r#"
main::proc()i32{
value:i32:-12
return value
}
"#;
    let formatted = format_source(source).unwrap();
    assert_eq!(
        formatted,
        "main :: proc() i32 {\n    value : i32 : -12\n    return value\n}\n"
    );
}

#[test]
fn formats_for_loops() {
    let source = r#"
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
"#;
    let formatted = format_source(source).unwrap();
    assert_eq!(
        formatted,
        "main :: proc(\n    args: []string,\n) i32 {\n    sum := 0\n    for 0..<10 |index| {\n        sum = sum + index\n    }\n    for args |index, item| {\n        sum = sum + index\n        sum = sum + item.len\n    }\n    return sum\n}\n"
    );
}

#[test]
fn formats_while_loops_and_pointer_ops() {
    let source = r#"
main::proc(ptr:^mut i32,)i32{
running:=true
while running{
ptr^=7
running=false
}
return ptr^
}
"#;
    let formatted = format_source(source).unwrap();
    assert_eq!(
        formatted,
        "main :: proc(\n    ptr: ^mut i32,\n) i32 {\n    running := true\n    while running {\n        ptr^ = 7\n        running = false\n    }\n    return ptr^\n}\n"
    );
}
