use ysa_diagnostics::Diagnostic;
use ysa_syntax::{
    BinaryOpSyntax, BindingSyntax, BlockSyntax, ExprSyntax, FieldSyntax, ItemSyntax,
    MatchPatternSyntax, MatchSyntax, ModuleSyntax, ParamSyntax, PlaceSyntax, ProcSyntax,
    StmtSyntax, StructMemberSyntax, StructSyntax, StructValueFieldSyntax, TypeSyntax, parse,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormatError {
    Parse(Vec<Diagnostic>),
}

pub fn format_source(source: &str) -> Result<String, FormatError> {
    let parsed = parse(source);
    if !parsed.diagnostics.is_empty() {
        return Err(FormatError::Parse(parsed.diagnostics));
    }

    Ok(format_module(&parsed.module))
}

pub fn format_module(module: &ModuleSyntax) -> String {
    let mut out = String::new();

    for (index, item) in module.items.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        match item {
            ItemSyntax::Struct(item) => format_struct(&mut out, item),
            ItemSyntax::Proc(item) => format_proc(&mut out, item),
        }
    }

    out
}

fn format_struct(out: &mut String, item: &StructSyntax) {
    format_struct_with_indent(out, item, 0);
}

fn format_struct_with_indent(out: &mut String, item: &StructSyntax, indent: usize) {
    format_note(out, &item.note, indent);
    out.push_str(&" ".repeat(indent));
    out.push_str(&item.name);
    out.push_str(" :: struct {\n");
    for member in &item.members {
        format_struct_member(out, member, indent + 4);
    }
    out.push_str(&" ".repeat(indent));
    out.push('}');
    out.push('\n');
}

fn format_struct_member(out: &mut String, member: &StructMemberSyntax, indent: usize) {
    match member {
        StructMemberSyntax::Field(field) => {
            out.push_str(&" ".repeat(indent));
            format_field(out, field);
            out.push_str(",\n");
        }
        StructMemberSyntax::Item(ItemSyntax::Struct(item)) => {
            format_struct_with_indent(out, item, indent);
        }
        StructMemberSyntax::Item(ItemSyntax::Proc(item)) => {
            format_proc_with_indent(out, item, indent);
        }
    }
}

fn format_field(out: &mut String, field: &FieldSyntax) {
    out.push_str(&field.name);
    out.push_str(" : ");
    format_type(out, &field.ty);
}

fn format_proc(out: &mut String, item: &ProcSyntax) {
    format_proc_with_indent(out, item, 0);
}

fn format_proc_with_indent(out: &mut String, item: &ProcSyntax, indent: usize) {
    format_note(out, &item.note, indent);
    out.push_str(&" ".repeat(indent));
    out.push_str(&item.name);
    if item.comptime {
        out.push_str(" :: comptime proc");
    } else {
        out.push_str(" :: proc");
    }
    format_params(out, &item.params, item.params_trailing_comma);
    if let Some(ty) = &item.return_type {
        out.push(' ');
        format_type(out, ty);
    }
    out.push_str(" {\n");
    format_block(out, &item.body, indent + 4);
    out.push_str(&" ".repeat(indent));
    out.push('}');
    out.push('\n');
}

fn format_params(out: &mut String, params: &[ParamSyntax], trailing_comma: bool) {
    if params.is_empty() {
        out.push_str("()");
        return;
    }

    if !trailing_comma {
        out.push('(');
        for (index, param) in params.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            format_param(out, param);
        }
        out.push(')');
        return;
    }

    if params.len() == 1 {
        out.push_str("(\n");
        out.push_str("    ");
        format_param(out, &params[0]);
        out.push_str(",\n");
        out.push(')');
        return;
    }

    out.push_str("(\n");
    for param in params {
        out.push_str("    ");
        format_param(out, param);
        out.push_str(",\n");
    }
    out.push(')');
}

fn format_param(out: &mut String, param: &ParamSyntax) {
    out.push_str(&param.name);
    out.push_str(": ");
    if param.mutable {
        out.push_str("mut ");
    }
    format_type(out, &param.ty);
}

fn format_block(out: &mut String, block: &BlockSyntax, indent: usize) {
    for statement in &block.statements {
        let has_note = matches!(statement, StmtSyntax::Binding(binding) if binding.note.is_some());
        if !has_note {
            out.push_str(&" ".repeat(indent));
        }
        format_stmt(out, statement, indent);
        out.push('\n');
    }
}

fn format_stmt(out: &mut String, statement: &StmtSyntax, indent: usize) {
    match statement {
        StmtSyntax::Binding(statement) => {
            format_note(out, &statement.note, indent);
            if statement.note.is_some() {
                out.push_str(&" ".repeat(indent));
            }
            format_binding(out, statement)
        }
        StmtSyntax::Assign(statement) => {
            format_place(out, &statement.target);
            out.push_str(" = ");
            format_expr(out, &statement.value);
        }
        StmtSyntax::Match(statement) => format_match(out, statement, indent),
        StmtSyntax::Return(Some(expr)) => {
            out.push_str("return ");
            format_expr(out, expr);
        }
        StmtSyntax::Return(None) => out.push_str("return"),
        StmtSyntax::Expr(expr) => format_expr(out, expr),
    }
}

fn format_binding(out: &mut String, binding: &BindingSyntax) {
    out.push_str(&binding.name);
    match (&binding.ty, binding.mutable) {
        (None, false) => out.push_str(" :: "),
        (None, true) => out.push_str(" := "),
        (Some(ty), false) => {
            out.push_str(" : ");
            format_type(out, ty);
            out.push_str(" : ");
        }
        (Some(ty), true) => {
            out.push_str(" : mut ");
            format_type(out, ty);
            out.push_str(" : ");
        }
    }
    format_expr(out, &binding.value);
}

fn format_match(out: &mut String, match_stmt: &MatchSyntax, indent: usize) {
    out.push_str("match ");
    format_expr(out, &match_stmt.value);
    out.push_str(" {\n");
    for arm in &match_stmt.arms {
        out.push_str(&" ".repeat(indent + 4));
        format_match_pattern(out, &arm.pattern);
        out.push_str(" => {\n");
        format_block(out, &arm.block, indent + 8);
        out.push_str(&" ".repeat(indent + 4));
        out.push_str("}\n");
    }
    out.push_str(&" ".repeat(indent));
    out.push('}');
}

fn format_match_pattern(out: &mut String, pattern: &MatchPatternSyntax) {
    match pattern {
        MatchPatternSyntax::Wildcard(_) => out.push('_'),
        MatchPatternSyntax::Int(value, _) => out.push_str(&value.to_string()),
        MatchPatternSyntax::Bool(value, _) => out.push_str(if *value { "true" } else { "false" }),
        MatchPatternSyntax::String(value, _) => {
            out.push('"');
            out.push_str(value);
            out.push('"');
        }
    }
}

fn format_place(out: &mut String, place: &PlaceSyntax) {
    out.push_str(&place.root);
    for field in &place.fields {
        out.push('.');
        out.push_str(field);
    }
}

fn format_expr(out: &mut String, expr: &ExprSyntax) {
    match expr {
        ExprSyntax::Int(value) => out.push_str(&value.to_string()),
        ExprSyntax::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
        ExprSyntax::String(value, _) => {
            out.push('"');
            out.push_str(value);
            out.push('"');
        }
        ExprSyntax::StructType(fields, _) => {
            out.push_str("struct {\n");
            for field in fields {
                out.push_str("    ");
                format_field(out, field);
                out.push_str(",\n");
            }
            out.push('}');
        }
        ExprSyntax::StructValue(ty, fields, _) => {
            format_type(out, ty);
            out.push_str(".{\n");
            for field in fields {
                out.push_str("    ");
                format_struct_value_field(out, field);
                out.push_str(",\n");
            }
            out.push('}');
        }
        ExprSyntax::Name(name) => out.push_str(&name.name),
        ExprSyntax::Builtin(name) => {
            out.push('@');
            out.push_str(&name.name);
        }
        ExprSyntax::Field(base, field) => {
            format_expr(out, base);
            out.push('.');
            out.push_str(&field.name);
        }
        ExprSyntax::Call(callee, args) => {
            format_expr(out, callee);
            out.push('(');
            for (index, arg) in args.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                format_expr(out, arg);
            }
            out.push(')');
        }
        ExprSyntax::Neg(expr, _) => {
            out.push('-');
            format_expr(out, expr);
        }
        ExprSyntax::Binary(lhs, op, rhs, _) => {
            format_expr(out, lhs);
            out.push(' ');
            out.push_str(match op {
                BinaryOpSyntax::Add => "+",
                BinaryOpSyntax::Sub => "-",
                BinaryOpSyntax::Mul => "*",
                BinaryOpSyntax::Div => "/",
                BinaryOpSyntax::Rem => "%",
                BinaryOpSyntax::AddWrap => "+%",
                BinaryOpSyntax::SubWrap => "-%",
                BinaryOpSyntax::MulWrap => "*%",
                BinaryOpSyntax::BitAnd => "bAnd",
                BinaryOpSyntax::BitOr => "bOr",
                BinaryOpSyntax::BitXor => "bXor",
                BinaryOpSyntax::BitShl => "bShl",
                BinaryOpSyntax::BitShr => "bShr",
            });
            out.push(' ');
            format_expr(out, rhs);
        }
    }
}

fn format_struct_value_field(out: &mut String, field: &StructValueFieldSyntax) {
    out.push_str(&field.name);
    out.push_str(": ");
    format_expr(out, &field.value);
}

fn format_type(out: &mut String, ty: &TypeSyntax) {
    match ty {
        TypeSyntax::Named { name, .. } => out.push_str(name),
        TypeSyntax::Call { callee, args, .. } => {
            out.push_str(callee);
            out.push('(');
            for (index, arg) in args.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                format_expr(out, arg);
            }
            out.push(')');
        }
        TypeSyntax::Slice { element, .. } => {
            out.push_str("[]");
            format_type(out, element);
        }
        TypeSyntax::Pointer { pointee, .. } => {
            out.push('^');
            format_type(out, pointee);
        }
    }
}

fn format_note(out: &mut String, note: &Option<Vec<String>>, indent: usize) {
    let Some(note) = note else {
        return;
    };
    let prefix = " ".repeat(indent);
    for line in note {
        out.push_str(&prefix);
        out.push(';');
        if !line.is_empty() {
            out.push(' ');
            out.push_str(line);
        }
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::format_source;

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
main::proc(input:[]i64,ptr:^f32,)string{
view:[]u8:input
head:^i32:ptr
return "ok"
}
"#;
        let formatted = format_source(source).unwrap();
        assert_eq!(
            formatted,
            "main :: proc(\n    input: []i64,\n    ptr: ^f32,\n) string {\n    view : []u8 : input\n    head : ^i32 : ptr\n    return \"ok\"\n}\n"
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
    fn formats_binary_operators() {
        let source = r#"
main::proc()i32{
value:i32:1+2*3
mask:i32:value bAnd 7
wrap:i32:value+%1
return value
}
"#;
        let formatted = format_source(source).unwrap();
        assert_eq!(
            formatted,
            "main :: proc() i32 {\n    value : i32 : 1 + 2 * 3\n    mask : i32 : value bAnd 7\n    wrap : i32 : value +% 1\n    return value\n}\n"
        );
    }

    #[test]
    fn formats_type_functions_and_type_calls() {
        let source = r#"
ArrayList::comptime proc(T:type)type{
return struct{
items:[]T,
len:usize,
}
}

main::proc(list:ArrayList(i32))usize{
return list.len
}
"#;
        let formatted = format_source(source).unwrap();
        assert_eq!(
            formatted,
            "ArrayList :: comptime proc(T: type) type {\n    return struct {\n    items : []T,\n    len : usize,\n}\n}\n\nmain :: proc(list: ArrayList(i32)) usize {\n    return list.len\n}\n"
        );
    }

    #[test]
    fn formats_mixed_comptime_type_call_arguments() {
        let source = r#"
main::proc(arr:Array(i32,4))usize{
return arr.len
}
"#;
        let formatted = format_source(source).unwrap();
        assert_eq!(
            formatted,
            "main :: proc(arr: Array(i32, 4)) usize {\n    return arr.len\n}\n"
        );
    }

    #[test]
    fn formats_typed_struct_value_literals() {
        let source = r#"
main::proc()i32{
point:Vec2:Vec2.{y:2,x:1,}
return point.x
}
"#;
        let formatted = format_source(source).unwrap();
        assert_eq!(
            formatted,
            "main :: proc() i32 {\n    point : Vec2 : Vec2.{\n    y: 2,\n    x: 1,\n}\n    return point.x\n}\n"
        );
    }

    #[test]
    fn formats_match_statements() {
        let source = r#"
main::proc(value:bool)i32{
match value{
true=>{
return 1
}
_=>{
return 0
}
}
}
"#;
        let formatted = format_source(source).unwrap();
        assert_eq!(
            formatted,
            "main :: proc(value: bool) i32 {\n    match value {\n        true => {\n            return 1\n        }\n        _ => {\n            return 0\n        }\n    }\n}\n"
        );
    }
}
