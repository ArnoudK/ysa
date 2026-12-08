use ysa_diagnostics::Diagnostic;
use ysa_diagnostics::Span;
use ysa_syntax::syntax_visit::{SyntaxVisitor, walk_expr, walk_type};
use ysa_syntax::{
    AsmOperandDirection, AsmStatementSyntax, BinaryOpSyntax, BindingSyntax, BlockSyntax,
    ConstSyntax, DirectiveSyntax, ErrorSyntax, ExprSyntax, FieldSyntax, FlagsSyntax,
    ForSourceSyntax, ForSyntax, ItemSyntax, MatchPatternSyntax, MatchSyntax, ModuleSyntax, Note,
    ParamSyntax, PlaceProjectionSyntax, PlaceSyntax, ProcSyntax, ProtocolSyntax, StmtSyntax,
    StructMemberSyntax, StructSyntax, StructValueFieldSyntax, TagSyntax, TypeSyntax, UnionSyntax,
    WhileSyntax, comment_spans, parse,
};

/// Failure returned when source cannot be formatted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormatError {
    /// Formatting failed; contains source-located syntax or preservation diagnostics.
    Parse(Vec<Diagnostic>),
}

/// Parses and canonically formats a complete YSA source file.
///
/// # Errors
///
/// Returns located diagnostics for invalid syntax or comments that cannot be preserved.
pub fn format_source(source: &str) -> Result<String, FormatError> {
    let parsed = parse(source);
    if !parsed.diagnostics.is_empty() {
        return Err(FormatError::Parse(parsed.diagnostics));
    }

    format_module(&parsed.module)
}

/// Canonically formats an already parsed syntax module.
///
/// # Errors
///
/// Returns a located diagnostic for invalid types or comments that cannot be preserved.
pub fn format_module(module: &ModuleSyntax) -> Result<String, FormatError> {
    let mut validation = SourceSyntaxValidation {
        diagnostics: Vec::new(),
    };
    validation.visit_module(module);
    if !validation.diagnostics.is_empty() {
        return Err(FormatError::Parse(validation.diagnostics));
    }
    let mut out = String::new();

    for (index, item) in module.items.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        format_item(&mut out, item, 0, false);
    }

    let original_comments = comment_spans(&module.source);
    let formatted_comments = comment_spans(&out);
    for (index, span) in original_comments.iter().enumerate() {
        let original = module.source[span.start + 1..span.end].trim();
        let preserved = formatted_comments
            .get(index)
            .is_some_and(|formatted| out[formatted.start + 1..formatted.end].trim() == original);
        if !preserved {
            return Err(FormatError::Parse(vec![Diagnostic::parse_error(
                "cannot format this comment without discarding it",
                Some(*span),
            )]));
        }
    }
    Ok(out)
}

struct SourceSyntaxValidation {
    diagnostics: Vec<Diagnostic>,
}

impl<'a> SyntaxVisitor<'a> for SourceSyntaxValidation {
    fn visit_type(&mut self, ty: &'a TypeSyntax) {
        match ty {
            TypeSyntax::Invalid { span } | TypeSyntax::Resolved { span, .. } => {
                self.diagnostics.push(Diagnostic::parse_error(
                    "cannot format a type that has no valid source syntax",
                    Some(*span),
                ));
            }
            _ => walk_type(self, ty),
        }
    }

    fn visit_expr(&mut self, expr: &'a ExprSyntax) {
        match expr {
            ExprSyntax::Invalid(span) => {
                self.diagnostics.push(Diagnostic::parse_error(
                    "cannot format an expression that has no valid source syntax",
                    Some(*span),
                ));
            }
            _ => walk_expr(self, expr),
        }
    }
}

fn format_item(out: &mut String, item: &ItemSyntax, indent: usize, public: bool) {
    match item {
        ItemSyntax::Public { item, .. } => format_item(out, item, indent, true),
        ItemSyntax::Test(item) => {
            out.push_str(&" ".repeat(indent));
            out.push_str("test ");
            format_string_literal(out, &item.display_name);
            out.push_str(" {\n");
            format_block(out, &item.body, indent + 4);
            out.push_str(&" ".repeat(indent));
            out.push_str("}\n");
        }
        ItemSyntax::Directive(item) => {
            out.push_str(&" ".repeat(indent));
            format_directive(out, item);
        }
        ItemSyntax::Struct(item) => format_struct_with_indent(out, item, indent, public),
        ItemSyntax::Tag(item) => format_tag_with_indent(out, item, indent, public),
        ItemSyntax::Union(item) => format_union_with_indent(out, item, indent, public),
        ItemSyntax::Flags(item) => format_flags_with_indent(out, item, indent, public),
        ItemSyntax::Error(item) => format_error_with_indent(out, item, indent, public),
        ItemSyntax::Protocol(item) => format_protocol_with_indent(out, item, indent, public),
        ItemSyntax::Opaque(item) => {
            format_note(out, item.note.as_ref(), indent);
            format_decl_start(out, indent, public, &item.name);
            out.push_str(" :: opaque\n");
        }
        ItemSyntax::Const(item) => format_const(out, item, indent, public),
        ItemSyntax::Proc(item) => format_proc_with_indent(out, item, indent, public),
    }
}

fn format_flags_with_indent(out: &mut String, item: &FlagsSyntax, indent: usize, public: bool) {
    format_note(out, item.note.as_ref(), indent);
    format_decl_start(out, indent, public, &item.name);
    out.push_str(" :: flags(");
    format_type(out, &item.backing);
    out.push_str(") {\n");
    for member in &item.members {
        out.push_str(&" ".repeat(indent + 4));
        out.push_str(&member.name);
        out.push_str(",\n");
    }
    out.push_str(&" ".repeat(indent));
    out.push_str("}\n");
}

fn format_decl_start(out: &mut String, indent: usize, public: bool, name: &str) {
    out.push_str(&" ".repeat(indent));
    if public {
        out.push_str("pub ");
    }
    out.push_str(name);
}

fn format_directive(out: &mut String, item: &DirectiveSyntax) {
    format_expr(out, &item.expr);
    out.push('\n');
}

fn format_tag_with_indent(out: &mut String, item: &TagSyntax, indent: usize, public: bool) {
    format_note(out, item.note.as_ref(), indent);
    format_decl_start(out, indent, public, &item.name);
    out.push_str(" :: tag {\n");
    for variant in &item.variants {
        out.push_str(&" ".repeat(indent + 4));
        format_field(out, variant);
        out.push_str(",\n");
    }
    out.push_str(&" ".repeat(indent));
    out.push('}');
    out.push('\n');
}

fn format_union_with_indent(out: &mut String, item: &UnionSyntax, indent: usize, public: bool) {
    format_note(out, item.note.as_ref(), indent);
    format_decl_start(out, indent, public, &item.name);
    out.push_str(" :: union {\n");
    for field in &item.fields {
        out.push_str(&" ".repeat(indent + 4));
        format_field(out, field);
        out.push_str(",\n");
    }
    out.push_str(&" ".repeat(indent));
    out.push('}');
    out.push('\n');
}

fn format_const(out: &mut String, item: &ConstSyntax, indent: usize, public: bool) {
    format_note(out, item.note.as_ref(), indent);
    format_decl_start(out, indent, public, &item.name);
    out.push_str(" :: ");
    format_expr(out, &item.value);
    out.push('\n');
}

fn format_error_with_indent(out: &mut String, item: &ErrorSyntax, indent: usize, public: bool) {
    format_note(out, item.note.as_ref(), indent);
    format_decl_start(out, indent, public, &item.name);
    out.push_str(" :: error {\n");
    for variant in &item.variants {
        out.push_str(&" ".repeat(indent + 4));
        out.push_str(&variant.name);
        out.push_str(",\n");
    }
    out.push_str(&" ".repeat(indent));
    out.push('}');
    out.push('\n');
}

fn format_struct_with_indent(out: &mut String, item: &StructSyntax, indent: usize, public: bool) {
    format_note(out, item.note.as_ref(), indent);
    format_decl_start(out, indent, public, &item.name);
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
        StructMemberSyntax::Item(item) => format_item(out, item, indent, false),
    }
}

fn format_field(out: &mut String, field: &FieldSyntax) {
    out.push_str(&field.name);
    out.push_str(" : ");
    format_type(out, &field.ty);
}

fn format_protocol_with_indent(
    out: &mut String,
    item: &ProtocolSyntax,
    indent: usize,
    public: bool,
) {
    format_note(out, item.note.as_ref(), indent);
    format_decl_start(out, indent, public, &item.name);
    out.push_str(" :: protocol {\n");
    for method in &item.methods {
        format_proc_signature_with_indent(out, method, indent + 4, false);
        out.push('\n');
    }
    out.push_str(&" ".repeat(indent));
    out.push('}');
    out.push('\n');
}

fn format_proc_with_indent(out: &mut String, item: &ProcSyntax, indent: usize, public: bool) {
    format_proc_signature_with_indent(out, item, indent, public);
    out.push_str(" {\n");
    format_block(out, &item.body, indent + 4);
    out.push_str(&" ".repeat(indent));
    out.push('}');
    out.push('\n');
}

fn format_proc_signature_with_indent(
    out: &mut String,
    item: &ProcSyntax,
    indent: usize,
    public: bool,
) {
    format_note(out, item.note.as_ref(), indent);
    format_decl_start(out, indent, public, &item.name);
    if item.comptime {
        out.push_str(" :: comptime proc");
    } else {
        out.push_str(" :: proc");
    }
    format_params(out, &item.params, item.params_trailing_comma, indent);
    if let Some(ty) = &item.return_type {
        out.push(' ');
        format_type(out, ty);
    }
}

fn format_params(out: &mut String, params: &[ParamSyntax], trailing_comma: bool, indent: usize) {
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

    out.push_str("(\n");
    for param in params {
        out.push_str(&" ".repeat(indent + 4));
        format_param(out, param);
        out.push_str(",\n");
    }
    out.push_str(&" ".repeat(indent));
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
            format_note(out, statement.note.as_ref(), indent);
            if statement.note.is_some() {
                out.push_str(&" ".repeat(indent));
            }
            format_binding(out, statement);
        }
        StmtSyntax::Assign(statement) => {
            format_place(out, &statement.target);
            out.push_str(" = ");
            format_expr(out, &statement.value);
        }
        StmtSyntax::Match(statement) => format_match(out, statement, indent),
        StmtSyntax::For(statement) => format_for(out, statement, indent),
        StmtSyntax::While(statement) => format_while(out, statement, indent),
        StmtSyntax::Asm(asm) => {
            out.push_str("@asm(\n");
            out.push_str(&" ".repeat(indent + 4));
            out.push_str("[\n");
            for line in &asm.template_lines {
                out.push_str(&" ".repeat(indent + 8));
                format_string_literal(out, line);
                out.push_str(",\n");
            }
            out.push_str(&" ".repeat(indent + 4));
            out.push_str("],\n");
            out.push_str(&" ".repeat(indent + 4));
            out.push_str("[\n");
            for operand in &asm.operands {
                out.push_str(&" ".repeat(indent + 8));
                match operand.direction {
                    AsmOperandDirection::In => out.push_str("in"),
                    AsmOperandDirection::Out => out.push_str("out"),
                    AsmOperandDirection::InOut => out.push_str("inout"),
                }
                out.push_str(" (");
                format_string_literal(out, &operand.register);
                out.push_str(") ");
                format_expr(out, &operand.value);
                out.push_str(",\n");
            }
            out.push_str(&" ".repeat(indent + 4));
            out.push_str("],\n");
            out.push_str(&" ".repeat(indent + 4));
            out.push_str("[\n");
            for (clobber, _) in &asm.clobbers {
                out.push_str(&" ".repeat(indent + 8));
                format_string_literal(out, clobber);
                out.push_str(",\n");
            }
            out.push_str(&" ".repeat(indent + 4));
            out.push_str("],\n");
            format_asm_options(out, asm, indent);
            out.push_str(&" ".repeat(indent));
            out.push(')');
        }
        StmtSyntax::Defer {
            block, error_only, ..
        } => format_defer(out, block, *error_only, indent),
        StmtSyntax::Break { label, .. } => {
            out.push_str("break");
            if let Some((name, _)) = label {
                out.push_str(" :");
                out.push_str(name);
            }
        }
        StmtSyntax::Continue { label, .. } => {
            out.push_str("continue");
            if let Some((name, _)) = label {
                out.push_str(" :");
                out.push_str(name);
            }
        }
        StmtSyntax::Give(expr) => {
            out.push_str("give ");
            format_expr(out, expr);
        }
        StmtSyntax::Return {
            value: Some(expr), ..
        } => {
            out.push_str("return ");
            format_expr(out, expr);
        }
        StmtSyntax::Return { value: None, .. } => out.push_str("return"),
        StmtSyntax::Discard { value, .. } => {
            out.push_str("_ = ");
            format_expr(out, value);
        }
        StmtSyntax::Expr(expr) => format_expr(out, expr),
    }
}

fn format_binding(out: &mut String, binding: &BindingSyntax) {
    out.push_str(&binding.name);
    match (&binding.ty, binding.reassignable, binding.mutable) {
        (None, false, false) => out.push_str(" :: "),
        (None, true, false) | (None, _, true) => out.push_str(" := "),
        (Some(ty), false, false) => {
            out.push_str(" : ");
            format_type(out, ty);
            out.push_str(" : ");
        }
        (Some(ty), true, false) => {
            out.push_str(" : ");
            format_type(out, ty);
            out.push_str(" = ");
        }
        (Some(ty), _, true) => {
            out.push_str(" : mut ");
            format_type(out, ty);
            out.push_str(" = ");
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
        if let Some(guard) = &arm.guard {
            out.push_str(" if ");
            format_expr(out, guard);
        }
        out.push_str(" => {\n");
        format_block(out, &arm.block, indent + 8);
        out.push_str(&" ".repeat(indent + 4));
        out.push_str("}\n");
    }
    out.push_str(&" ".repeat(indent));
    out.push('}');
}

fn format_for(out: &mut String, for_stmt: &ForSyntax, indent: usize) {
    out.push_str("for ");
    format_loop_label(out, for_stmt.label.as_ref());
    match &for_stmt.source {
        ForSourceSyntax::Expr(expr) => format_expr(out, expr),
        ForSourceSyntax::Range {
            start,
            end,
            inclusive,
        } => {
            format_expr(out, start);
            out.push_str(if *inclusive { "..=" } else { "..<" });
            format_expr(out, end);
        }
    }
    out.push_str(" |");
    for (index, binding) in for_stmt.bindings.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str(&binding.name);
    }
    out.push_str("| {\n");
    format_block(out, &for_stmt.body, indent + 4);
    out.push_str(&" ".repeat(indent));
    out.push('}');
}

fn format_loop_label(out: &mut String, label: Option<&(String, Span)>) {
    if let Some((name, _)) = label {
        out.push(':');
        out.push_str(name);
        out.push(' ');
    }
}

fn format_while(out: &mut String, while_stmt: &WhileSyntax, indent: usize) {
    out.push_str("while ");
    format_loop_label(out, while_stmt.label.as_ref());
    format_expr(out, &while_stmt.condition);
    out.push_str(" {\n");
    format_block(out, &while_stmt.body, indent + 4);
    out.push_str(&" ".repeat(indent));
    out.push('}');
}

/// Writes the optional `@asm` option array. The array is omitted when empty.
fn format_asm_options(out: &mut String, asm: &AsmStatementSyntax, indent: usize) {
    if !asm.noreturn && !asm.contract.trusted() {
        return;
    }
    out.push_str(&" ".repeat(indent + 4));
    out.push('[');
    if asm.noreturn {
        out.push_str(".noreturn");
    }
    if asm.contract.trusted() {
        if asm.noreturn {
            out.push_str(", ");
        }
        out.push_str(".non_recursive");
    }
    out.push_str("],\n");
}

fn format_defer(out: &mut String, block: &BlockSyntax, error_only: bool, indent: usize) {
    out.push_str(if error_only {
        "errdefer {\n"
    } else {
        "defer {\n"
    });
    format_block(out, block, indent + 4);
    out.push_str(&" ".repeat(indent));
    out.push('}');
}

fn format_match_pattern(out: &mut String, pattern: &MatchPatternSyntax) {
    match pattern {
        MatchPatternSyntax::Wildcard(_) => out.push('_'),
        MatchPatternSyntax::Binding(name, _) => out.push_str(name),
        MatchPatternSyntax::Int(value, _) => out.push_str(&value.to_string()),
        MatchPatternSyntax::IntRange {
            start,
            end,
            inclusive,
            ..
        } => {
            out.push_str(&start.to_string());
            out.push_str(if *inclusive { "..=" } else { "..<" });
            out.push_str(&end.to_string());
        }
        MatchPatternSyntax::Bool(value, _) => out.push_str(if *value { "true" } else { "false" }),
        MatchPatternSyntax::String(value, _) => format_string_literal(out, value),
        MatchPatternSyntax::TagVariant { name, payload, .. } => {
            out.push('.');
            out.push_str(name);
            if let Some(payload) = payload {
                out.push_str(" |");
                format_match_pattern(out, payload);
                out.push('|');
            }
        }
        MatchPatternSyntax::OptionNone(_) => out.push_str("None"),
        MatchPatternSyntax::OptionSome { payload, .. } => {
            out.push_str("Some(");
            format_match_pattern(out, payload);
            out.push(')');
        }
        MatchPatternSyntax::Struct { fields, .. } => {
            out.push_str("{ ");
            for (index, field) in fields.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str(&field.name);
                out.push_str(": ");
                format_match_pattern(out, &field.pattern);
            }
            out.push_str(" }");
        }
    }
}

fn format_string_literal(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            _ => out.push(ch),
        }
    }
    out.push('"');
}

fn format_place(out: &mut String, place: &PlaceSyntax) {
    out.push_str(&place.root);
    for projection in &place.projections {
        match projection {
            PlaceProjectionSyntax::Deref(_) => out.push('^'),
            PlaceProjectionSyntax::Field(field, _) => {
                out.push('.');
                out.push_str(field);
            }
            PlaceProjectionSyntax::Index(index, _) => {
                out.push('[');
                format_expr(out, index);
                out.push(']');
            }
        }
    }
}

fn current_line_indent(out: &str) -> usize {
    let start = out.rfind('\n').map_or(0, |index| index + 1);
    out[start..]
        .bytes()
        .take_while(|byte| *byte == b' ')
        .count()
}

#[expect(
    clippy::too_many_lines,
    reason = "exhaustive syntax formatting table keeps every expression variant visibly covered"
)]
fn format_expr(out: &mut String, expr: &ExprSyntax) {
    match expr {
        ExprSyntax::Invalid(_) => {
            unreachable!("formatter validates source expressions before rendering")
        }
        ExprSyntax::Int(value, _) => out.push_str(&value.to_string()),
        ExprSyntax::Float(bits, _) => {
            let literal = f64::from_bits(*bits).to_string();
            out.push_str(&literal);
            if !literal.contains('.') {
                out.push_str(".0");
            }
        }
        ExprSyntax::Bool(value, _) => out.push_str(if *value { "true" } else { "false" }),
        ExprSyntax::String(value, _) => format_string_literal(out, value),
        ExprSyntax::ArrayValue(values, _) => {
            out.push('[');
            for (index, value) in values.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                format_expr(out, value);
            }
            out.push(']');
        }
        ExprSyntax::StructType(members, _) => {
            let indent = current_line_indent(out);
            out.push_str("struct {\n");
            for member in members {
                format_struct_member(out, member, indent + 4);
            }
            out.push_str(&" ".repeat(indent));
            out.push('}');
        }
        ExprSyntax::StructValue(ty, fields, _) => {
            let indent = current_line_indent(out);
            format_type(out, ty);
            out.push_str(".{\n");
            for field in fields {
                out.push_str(&" ".repeat(indent + 4));
                format_struct_value_field(out, field);
                out.push_str(",\n");
            }
            out.push_str(&" ".repeat(indent));
            out.push('}');
        }
        ExprSyntax::FlagsValue(ty, members, _) => {
            format_type(out, ty);
            out.push_str(".{");
            for (index, member) in members.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str(&member.name);
            }
            out.push('}');
        }
        ExprSyntax::Type(ty) => format_type(out, ty),
        ExprSyntax::Name(name) => out.push_str(&name.name),
        ExprSyntax::InferredMember(name) => {
            out.push('.');
            out.push_str(&name.name);
        }
        ExprSyntax::Builtin(name) => {
            out.push('@');
            out.push_str(&name.name);
        }
        ExprSyntax::AddressOf(expr, _) => {
            out.push('^');
            format_expr(out, expr);
        }
        ExprSyntax::Not(expr, _) => {
            out.push_str("not ");
            format_expr(out, expr);
        }
        ExprSyntax::Deref(expr, _) => {
            format_expr(out, expr);
            out.push('^');
        }
        ExprSyntax::Field(base, field) => {
            format_expr(out, base);
            out.push('.');
            out.push_str(&field.name);
        }
        ExprSyntax::Index(base, index, _) => {
            format_expr(out, base);
            out.push('[');
            format_expr(out, index);
            out.push(']');
        }
        ExprSyntax::SliceRange {
            base, start, end, ..
        } => {
            format_expr(out, base);
            out.push('[');
            format_expr(out, start);
            out.push_str("..");
            if let Some(end) = end {
                format_expr(out, end);
            }
            out.push(']');
        }
        ExprSyntax::TagValue(callee, value, _) => {
            format_expr(out, callee);
            out.push('{');
            if let Some(value) = value {
                format_expr(out, value);
            }
            out.push('}');
        }
        ExprSyntax::Call(callee, args, _) => {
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
        ExprSyntax::Try(expr, _) => {
            out.push_str("try ");
            format_expr(out, expr);
        }
        ExprSyntax::OrElse(expr, fallback, _) => {
            format_expr(out, expr);
            out.push_str(" orelse ");
            format_expr(out, fallback);
        }
        ExprSyntax::Logical(lhs, op, rhs, _) => {
            format_expr(out, lhs);
            out.push(' ');
            out.push_str(op.keyword());
            out.push(' ');
            format_expr(out, rhs);
        }
        ExprSyntax::Catch {
            expr,
            binding,
            block,
            ..
        } => {
            let indent = current_line_indent(out);
            format_expr(out, expr);
            out.push_str(" catch");
            if let Some(binding) = binding {
                out.push_str(" |");
                match binding {
                    ysa_syntax::OptionPatternBindingSyntax::Wildcard(_) => out.push('_'),
                    ysa_syntax::OptionPatternBindingSyntax::Name(name, _) => out.push_str(name),
                }
                out.push('|');
            }
            out.push_str(" {\n");
            format_block(out, block, indent + 4);
            out.push_str(&" ".repeat(indent));
            out.push('}');
        }
        ExprSyntax::Neg(expr, _) => {
            out.push('-');
            format_expr(out, expr);
        }
        ExprSyntax::Group(inner, _) => {
            out.push('(');
            format_expr(out, inner);
            out.push(')');
        }
        ExprSyntax::Binary(lhs, op, rhs, _) => {
            format_expr(out, lhs);
            out.push(' ');
            out.push_str(match op {
                BinaryOpSyntax::Eq => "==",
                BinaryOpSyntax::Lt => "<",
                BinaryOpSyntax::Le => "<=",
                BinaryOpSyntax::Gt => ">",
                BinaryOpSyntax::Ge => ">=",
                BinaryOpSyntax::Add => "+",
                BinaryOpSyntax::Sub => "-",
                BinaryOpSyntax::Mul => "*",
                BinaryOpSyntax::Div => "/",
                BinaryOpSyntax::Rem => "%",
                BinaryOpSyntax::FloatAdd => "+.",
                BinaryOpSyntax::FloatSub => "-.",
                BinaryOpSyntax::FloatMul => "*.",
                BinaryOpSyntax::FloatDiv => "/.",
                BinaryOpSyntax::FloatRem => "%.",
                BinaryOpSyntax::FloatEq => "==.",
                BinaryOpSyntax::FloatLt => "<.",
                BinaryOpSyntax::FloatLe => "<=.",
                BinaryOpSyntax::FloatGt => ">.",
                BinaryOpSyntax::FloatGe => ">=.",
                BinaryOpSyntax::AddWrap => "+%",
                BinaryOpSyntax::SubWrap => "-%",
                BinaryOpSyntax::MulWrap => "*%",
                BinaryOpSyntax::AddSat => "+|",
                BinaryOpSyntax::SubSat => "-|",
                BinaryOpSyntax::MulSat => "*|",
                BinaryOpSyntax::BitAnd => "bAnd",
                BinaryOpSyntax::BitOr => "bOr",
                BinaryOpSyntax::BitXor => "bXor",
                BinaryOpSyntax::BitShl => "bShl",
                BinaryOpSyntax::BitShr => "bShr",
                BinaryOpSyntax::BitRotL => "bRotL",
                BinaryOpSyntax::BitRotR => "bRotR",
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

#[expect(
    clippy::too_many_lines,
    reason = "exhaustive syntax formatting table keeps every type variant visibly covered"
)]
fn format_type(out: &mut String, ty: &TypeSyntax) {
    match ty {
        TypeSyntax::Resolved { .. } | TypeSyntax::Invalid { .. } => {
            unreachable!("formatter validates source types before rendering")
        }
        TypeSyntax::Builtin { kind, .. } => out.push_str(kind.name()),
        TypeSyntax::Named { name, .. } => out.push_str(name),
        TypeSyntax::Path { segments, .. } => {
            for (index, segment) in segments.iter().enumerate() {
                if index > 0 {
                    out.push('.');
                }
                out.push_str(&segment.name);
            }
        }
        TypeSyntax::Call { callee, args, .. } => {
            for (index, segment) in callee.iter().enumerate() {
                if index > 0 {
                    out.push('.');
                }
                out.push_str(&segment.name);
            }
            out.push('(');
            for (index, arg) in args.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                format_expr(out, arg);
            }
            out.push(')');
        }
        TypeSyntax::BuiltinCall { builtin, args, .. } => {
            out.push('@');
            out.push_str(&builtin.name);
            out.push('(');
            for (index, arg) in args.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                format_expr(out, arg);
            }
            out.push(')');
        }
        TypeSyntax::Slice {
            element,
            zero_terminated,
            mutable,
            ..
        } => {
            if *zero_terminated {
                out.push_str("[:0]");
            } else {
                out.push_str("[]");
            }
            if *mutable {
                out.push_str("mut ");
            }
            format_type(out, element);
        }
        TypeSyntax::UnknownArray {
            element,
            zero_terminated,
            mutable,
            ..
        } => {
            if *zero_terminated {
                out.push_str("[*:0]");
            } else {
                out.push_str("[*]");
            }
            if *mutable {
                out.push_str("mut ");
            }
            format_type(out, element);
        }
        TypeSyntax::FixedArray { len, element, .. } => {
            out.push('[');
            out.push_str(&len.to_string());
            out.push(']');
            format_type(out, element);
        }
        TypeSyntax::Option { inner, .. } => {
            out.push('?');
            format_type(out, inner);
        }
        TypeSyntax::ErrorUnion { error, payload, .. } => {
            format_type(out, error);
            out.push('!');
            format_type(out, payload);
        }
        TypeSyntax::Pointer {
            pointee, mutable, ..
        } => {
            out.push('^');
            if *mutable {
                out.push_str("mut ");
            }
            format_type(out, pointee);
        }
        TypeSyntax::Proc {
            params,
            params_trailing_comma,
            return_type,
            ..
        } => {
            out.push_str("proc");
            format_params(
                out,
                params,
                *params_trailing_comma,
                current_line_indent(out),
            );
            if let Some(ty) = return_type {
                out.push(' ');
                format_type(out, ty);
            }
        }
    }
}

fn format_note(out: &mut String, note: Option<&Note>, indent: usize) {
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
