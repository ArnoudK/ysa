use ysa_diagnostics::Diagnostic;
use ysa_diagnostics::Span;
use ysa_syntax::syntax_visit::{SyntaxVisitor, walk_expr, walk_type};
use ysa_syntax::{
    AsmOperandDirection, AsmStatementSyntax, BinaryOpSyntax, BindingSyntax, BlockSyntax,
    ConstSyntax, DirectiveSyntax, ErrorSyntax, ExprSyntax, FieldSyntax, FlagsSyntax,
    ForSourceSyntax, ForSyntax, ItemSyntax, MatchPatternSyntax, MatchSyntax, ModuleSyntax,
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
/// Every comment is written on its own line before the first declaration,
/// member, statement, or closing brace that follows it in the source. One
/// blank line is kept wherever the source has at least one.
///
/// # Errors
///
/// Returns a located diagnostic for invalid types, or for a comment that sits
/// anywhere else (after code on the same line, or inside an expression), since
/// keeping it would move it away from the code it describes.
pub fn format_module(module: &ModuleSyntax) -> Result<String, FormatError> {
    let mut validation = SourceSyntaxValidation {
        diagnostics: Vec::new(),
    };
    validation.visit_module(module);
    if !validation.diagnostics.is_empty() {
        return Err(FormatError::Parse(validation.diagnostics));
    }
    let mut printer = Printer {
        out: String::new(),
        source: &module.source,
        comments: comment_spans(&module.source),
        next_comment: 0,
        misplaced_comment: None,
    };
    for item in &module.items {
        printer.leading_comments(item.start(), 0);
        printer.format_item(item, 0, false);
    }
    printer.comments_before(module.source.len(), 0);
    if let Some(span) = printer.misplaced_comment {
        return Err(FormatError::Parse(vec![Diagnostic::parse_error(
            "cannot format this comment in place; put it on its own line before a declaration, member, or statement",
            Some(span),
        )]));
    }
    Ok(printer.out)
}

/// Output under construction plus the source comments still to be written.
struct Printer<'s> {
    out: String,
    source: &'s str,
    comments: Vec<Span>,
    next_comment: usize,
    /// First comment that is not on its own line directly before a boundary.
    misplaced_comment: Option<Span>,
}

/// Returns whether the whitespace directly before `position` holds a blank line.
fn blank_line_before(source: &str, position: usize) -> bool {
    source[..position]
        .bytes()
        .rev()
        .take_while(u8::is_ascii_whitespace)
        .filter(|byte| *byte == b'\n')
        .nth(1)
        .is_some()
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

impl Printer<'_> {
    /// Writes the comments before `position`, then a blank line when the
    /// source has one directly before `position`.
    fn leading_comments(&mut self, position: usize, indent: usize) {
        self.comments_before(position, indent);
        if blank_line_before(self.source, position) {
            self.blank_line();
        }
    }

    /// Writes each unwritten comment that starts before `position` on its own
    /// line at `indent`, keeping a blank line wherever the source has one.
    fn comments_before(&mut self, position: usize, indent: usize) {
        while let Some(&span) = self.comments.get(self.next_comment) {
            if span.start >= position {
                return;
            }
            self.next_comment += 1;
            let next = self
                .comments
                .get(self.next_comment)
                .map_or(position, |next| next.start.min(position));
            let line_start = self.source[..span.start]
                .rfind('\n')
                .map_or(0, |index| index + 1);
            let own_line = self.source[line_start..span.start].trim().is_empty();
            if !own_line || !self.source[span.end..next].trim().is_empty() {
                self.misplaced_comment.get_or_insert(span);
            }
            if blank_line_before(self.source, span.start) {
                self.blank_line();
            }
            self.out.push_str(&" ".repeat(indent));
            self.out
                .push_str(self.source[span.start..span.end].trim_end());
            self.out.push('\n');
        }
    }

    /// Runs `render` when the source wrote `span` on one line. Keeps the
    /// result and returns true when it also stayed on one line; otherwise
    /// removes it and returns false so the caller writes the multi-line form.
    fn single_line(&mut self, span: Span, render: impl FnOnce(&mut Self)) -> bool {
        if self.source[span.start..span.end].contains('\n') || self.has_comment_before(span.end) {
            return false;
        }
        let mark = self.out.len();
        render(self);
        if self.out[mark..].contains('\n') {
            self.out.truncate(mark);
            return false;
        }
        true
    }

    fn has_comment_before(&self, position: usize) -> bool {
        self.comments
            .get(self.next_comment)
            .is_some_and(|span| span.start < position)
    }

    /// Ends the output with a blank line, except at the start of the output
    /// or directly after an opening brace.
    fn blank_line(&mut self) {
        if self.out.is_empty() || self.out.ends_with("\n\n") || self.out.ends_with("{\n") {
            return;
        }
        self.out.push('\n');
    }

    fn format_item(&mut self, item: &ItemSyntax, indent: usize, public: bool) {
        match item {
            ItemSyntax::Public { item, .. } => self.format_item(item, indent, true),
            ItemSyntax::Test(item) => {
                self.out.push_str(&" ".repeat(indent));
                self.out.push_str("test ");
                self.format_string_literal(&item.display_name);
                self.out.push(' ');
                self.format_braced_block(&item.body, indent + 4, indent);
                self.out.push('\n');
            }
            ItemSyntax::Directive(item) => {
                self.out.push_str(&" ".repeat(indent));
                self.format_directive(item);
            }
            ItemSyntax::Struct(item) => self.format_struct_with_indent(item, indent, public),
            ItemSyntax::Tag(item) => self.format_tag_with_indent(item, indent, public),
            ItemSyntax::Union(item) => self.format_union_with_indent(item, indent, public),
            ItemSyntax::Flags(item) => self.format_flags_with_indent(item, indent, public),
            ItemSyntax::Error(item) => self.format_error_with_indent(item, indent, public),
            ItemSyntax::Protocol(item) => self.format_protocol_with_indent(item, indent, public),
            ItemSyntax::Opaque(item) => {
                self.format_decl_start(indent, public, &item.name);
                self.out.push_str(" :: opaque\n");
            }
            ItemSyntax::Const(item) => self.format_const(item, indent, public),
            ItemSyntax::Proc(item) => self.format_proc_with_indent(item, indent, public),
        }
    }

    fn format_flags_with_indent(&mut self, item: &FlagsSyntax, indent: usize, public: bool) {
        self.format_decl_start(indent, public, &item.name);
        self.out.push_str(" :: flags(");
        self.format_type(&item.backing);
        self.out.push_str(") {\n");
        for member in &item.members {
            self.leading_comments(member.span.start, indent + 4);
            self.out.push_str(&" ".repeat(indent + 4));
            self.out.push_str(&member.name);
            self.out.push_str(",\n");
        }
        self.out.push_str(&" ".repeat(indent));
        self.out.push_str("}\n");
    }

    fn format_decl_start(&mut self, indent: usize, public: bool, name: &str) {
        self.out.push_str(&" ".repeat(indent));
        if public {
            self.out.push_str("pub ");
        }
        self.out.push_str(name);
    }

    fn format_directive(&mut self, item: &DirectiveSyntax) {
        self.format_expr(&item.expr);
        self.out.push('\n');
    }

    fn format_tag_with_indent(&mut self, item: &TagSyntax, indent: usize, public: bool) {
        self.format_decl_start(indent, public, &item.name);
        self.out.push_str(" :: tag");
        if let Some(repr) = &item.repr {
            self.out.push('(');
            self.format_type(repr);
            self.out.push(')');
        }
        self.out.push_str(" {\n");
        for variant in &item.variants {
            self.leading_comments(variant.name_span.start, indent + 4);
            self.out.push_str(&" ".repeat(indent + 4));
            match &variant.ty {
                TypeSyntax::Named { name, .. } if name == "void" => {
                    self.out.push_str(&variant.name);
                }
                _ => self.format_field(variant),
            }
            self.out.push_str(",\n");
        }
        self.out.push_str(&" ".repeat(indent));
        self.out.push('}');
        self.out.push('\n');
    }

    fn format_union_with_indent(&mut self, item: &UnionSyntax, indent: usize, public: bool) {
        self.format_decl_start(indent, public, &item.name);
        self.out.push_str(" :: union {\n");
        for field in &item.fields {
            self.leading_comments(field.name_span.start, indent + 4);
            self.out.push_str(&" ".repeat(indent + 4));
            self.format_field(field);
            self.out.push_str(",\n");
        }
        self.out.push_str(&" ".repeat(indent));
        self.out.push('}');
        self.out.push('\n');
    }

    fn format_const(&mut self, item: &ConstSyntax, indent: usize, public: bool) {
        self.format_decl_start(indent, public, &item.name);
        match &item.ty {
            Some(ty) => {
                self.out.push_str(" : ");
                self.format_type(ty);
                self.out.push_str(" : ");
            }
            None => self.out.push_str(" :: "),
        }
        self.format_expr(&item.value);
        self.out.push('\n');
    }

    fn format_error_with_indent(&mut self, item: &ErrorSyntax, indent: usize, public: bool) {
        self.format_decl_start(indent, public, &item.name);
        self.out.push_str(" :: error {\n");
        for variant in &item.variants {
            self.leading_comments(variant.span.start, indent + 4);
            self.out.push_str(&" ".repeat(indent + 4));
            self.out.push_str(&variant.name);
            self.out.push_str(",\n");
        }
        self.out.push_str(&" ".repeat(indent));
        self.out.push('}');
        self.out.push('\n');
    }

    fn format_struct_with_indent(&mut self, item: &StructSyntax, indent: usize, public: bool) {
        self.format_decl_start(indent, public, &item.name);
        self.out.push_str(" :: struct {\n");
        for member in &item.members {
            self.leading_comments(member.start(), indent + 4);
            self.format_struct_member(member, indent + 4);
        }
        self.out.push_str(&" ".repeat(indent));
        self.out.push('}');
        self.out.push('\n');
    }

    fn format_struct_member(&mut self, member: &StructMemberSyntax, indent: usize) {
        match member {
            StructMemberSyntax::Field(field) => {
                self.out.push_str(&" ".repeat(indent));
                self.format_field(field);
                self.out.push_str(",\n");
            }
            StructMemberSyntax::Item(item) => self.format_item(item, indent, false),
        }
    }

    fn format_field(&mut self, field: &FieldSyntax) {
        self.out.push_str(&field.name);
        self.out.push_str(": ");
        self.format_type(&field.ty);
    }

    fn format_protocol_with_indent(&mut self, item: &ProtocolSyntax, indent: usize, public: bool) {
        self.format_decl_start(indent, public, &item.name);
        self.out.push_str(" :: protocol {\n");
        for method in &item.methods {
            self.leading_comments(method.name_span.start, indent + 4);
            self.format_proc_signature_with_indent(method, indent + 4, false);
            self.out.push('\n');
        }
        self.out.push_str(&" ".repeat(indent));
        self.out.push('}');
        self.out.push('\n');
    }

    fn format_proc_with_indent(&mut self, item: &ProcSyntax, indent: usize, public: bool) {
        self.format_proc_signature_with_indent(item, indent, public);
        self.out.push(' ');
        self.format_braced_block(&item.body, indent + 4, indent);
        self.out.push('\n');
    }

    fn format_proc_signature_with_indent(
        &mut self,
        item: &ProcSyntax,
        indent: usize,
        public: bool,
    ) {
        self.format_decl_start(indent, public, &item.name);
        if item.comptime {
            self.out.push_str(" :: comptime proc");
        } else {
            self.out.push_str(" :: proc");
        }
        self.format_params(&item.params, item.params_trailing_comma, indent);
        if let Some(ty) = &item.return_type {
            self.out.push(' ');
            self.format_type(ty);
        }
    }

    fn format_params(&mut self, params: &[ParamSyntax], trailing_comma: bool, indent: usize) {
        if params.is_empty() {
            self.out.push_str("()");
            return;
        }

        if !trailing_comma {
            self.out.push('(');
            for (index, param) in params.iter().enumerate() {
                if index > 0 {
                    self.out.push_str(", ");
                }
                self.format_param(param);
            }
            self.out.push(')');
            return;
        }

        self.out.push_str("(\n");
        for param in params {
            self.out.push_str(&" ".repeat(indent + 4));
            self.format_param(param);
            self.out.push_str(",\n");
        }
        self.out.push_str(&" ".repeat(indent));
        self.out.push(')');
    }

    fn format_param(&mut self, param: &ParamSyntax) {
        self.out.push_str(&param.name);
        self.out.push_str(": ");
        if param.mutable {
            self.out.push_str("mut ");
        }
        self.format_type(&param.ty);
    }

    /// Writes a match arm, `catch`, or cleanup block: `{ statement }` when the
    /// source wrote the block on one line and the statement stays on one
    /// line, otherwise the [`Self::format_braced_block`] layout.
    fn format_short_block(
        &mut self,
        block: &BlockSyntax,
        body_indent: usize,
        closing_indent: usize,
    ) {
        if let [statement] = block.statements.as_slice()
            && self.single_line(block.span, |printer| {
                printer.out.push_str("{ ");
                printer.format_stmt(statement, body_indent);
                printer.out.push_str(" }");
            })
        {
            return;
        }
        self.format_braced_block(block, body_indent, closing_indent);
    }

    /// Writes a block in braces: `{}` when it holds neither statements nor
    /// comments, otherwise each statement on its own line at `body_indent`
    /// and `}` at `closing_indent`.
    fn format_braced_block(
        &mut self,
        block: &BlockSyntax,
        body_indent: usize,
        closing_indent: usize,
    ) {
        let closing_brace = block.span.end - 1;
        if block.statements.is_empty() && !self.has_comment_before(closing_brace) {
            self.out.push_str("{}");
            return;
        }
        self.out.push_str("{\n");
        for statement in &block.statements {
            self.leading_comments(statement.start(), body_indent);
            self.out.push_str(&" ".repeat(body_indent));
            self.format_stmt(statement, body_indent);
            self.out.push('\n');
        }
        self.comments_before(closing_brace, body_indent);
        self.out.push_str(&" ".repeat(closing_indent));
        self.out.push('}');
    }

    fn format_stmt(&mut self, statement: &StmtSyntax, indent: usize) {
        match statement {
            StmtSyntax::Binding(statement) => self.format_binding(statement),
            StmtSyntax::Assign(statement) => {
                self.format_place(&statement.target);
                self.out.push_str(" = ");
                self.format_expr(&statement.value);
            }
            StmtSyntax::Match(statement) => self.format_match(statement, indent),
            StmtSyntax::For(statement) => self.format_for(statement, indent),
            StmtSyntax::While(statement) => self.format_while(statement, indent),
            StmtSyntax::Asm(asm) => {
                self.out.push_str("@asm(\n");
                self.out.push_str(&" ".repeat(indent + 4));
                self.out.push_str("[\n");
                for line in &asm.template_lines {
                    self.out.push_str(&" ".repeat(indent + 8));
                    self.format_string_literal(line);
                    self.out.push_str(",\n");
                }
                self.out.push_str(&" ".repeat(indent + 4));
                self.out.push_str("],\n");
                self.out.push_str(&" ".repeat(indent + 4));
                self.out.push_str("[\n");
                for operand in &asm.operands {
                    self.out.push_str(&" ".repeat(indent + 8));
                    match operand.direction {
                        AsmOperandDirection::In => self.out.push_str("in"),
                        AsmOperandDirection::Out => self.out.push_str("out"),
                        AsmOperandDirection::InOut => self.out.push_str("inout"),
                    }
                    self.out.push_str(" (");
                    self.format_string_literal(&operand.register);
                    self.out.push_str(") ");
                    self.format_expr(&operand.value);
                    self.out.push_str(",\n");
                }
                self.out.push_str(&" ".repeat(indent + 4));
                self.out.push_str("],\n");
                self.out.push_str(&" ".repeat(indent + 4));
                self.out.push('[');
                for (index, (clobber, _)) in asm.clobbers.iter().enumerate() {
                    if index > 0 {
                        self.out.push_str(", ");
                    }
                    self.format_string_literal(clobber);
                }
                self.out.push_str("],\n");
                self.format_asm_options(asm, indent);
                self.out.push_str(&" ".repeat(indent));
                self.out.push(')');
            }
            StmtSyntax::Defer {
                block, error_only, ..
            } => self.format_defer(block, *error_only, indent),
            StmtSyntax::Break { label, .. } => {
                self.out.push_str("break");
                if let Some((name, _)) = label {
                    self.out.push_str(" :");
                    self.out.push_str(name);
                }
            }
            StmtSyntax::Continue { label, .. } => {
                self.out.push_str("continue");
                if let Some((name, _)) = label {
                    self.out.push_str(" :");
                    self.out.push_str(name);
                }
            }
            StmtSyntax::Give {
                value: Some(value), ..
            } => {
                self.out.push_str("give ");
                self.format_expr(value);
            }
            StmtSyntax::Give { value: None, .. } => self.out.push_str("give"),
            StmtSyntax::Return {
                value: Some(expr), ..
            } => {
                self.out.push_str("return ");
                self.format_expr(expr);
            }
            StmtSyntax::Return { value: None, .. } => self.out.push_str("return"),
            StmtSyntax::Discard { value, .. } => {
                self.out.push_str("_ = ");
                self.format_expr(value);
            }
            StmtSyntax::Expr(expr) => self.format_expr(expr),
        }
    }

    fn format_binding(&mut self, binding: &BindingSyntax) {
        self.out.push_str(&binding.name);
        match (&binding.ty, binding.reassignable, binding.mutable) {
            (None, false, false) => self.out.push_str(" :: "),
            (None, true, false) | (None, _, true) => self.out.push_str(" := "),
            (Some(ty), false, false) => {
                self.out.push_str(" : ");
                self.format_type(ty);
                self.out.push_str(" : ");
            }
            (Some(ty), true, false) => {
                self.out.push_str(" : ");
                self.format_type(ty);
                self.out.push_str(" = ");
            }
            (Some(ty), _, true) => {
                self.out.push_str(" : mut ");
                self.format_type(ty);
                self.out.push_str(" = ");
            }
        }
        self.format_expr(&binding.value);
    }

    fn format_match(&mut self, match_stmt: &MatchSyntax, indent: usize) {
        self.out.push_str("match ");
        self.format_expr(&match_stmt.value);
        self.out.push_str(" {\n");
        for arm in &match_stmt.arms {
            self.leading_comments(arm.pattern.span().start, indent + 4);
            self.out.push_str(&" ".repeat(indent + 4));
            self.format_match_pattern(&arm.pattern);
            if let Some(guard) = &arm.guard {
                self.out.push_str(" if ");
                self.format_expr(guard);
            }
            self.out.push_str(" => ");
            self.format_short_block(&arm.block, indent + 8, indent + 4);
            self.out.push('\n');
        }
        self.out.push_str(&" ".repeat(indent));
        self.out.push('}');
    }

    fn format_for(&mut self, for_stmt: &ForSyntax, indent: usize) {
        self.out.push_str("for ");
        self.format_loop_label(for_stmt.label.as_ref());
        match &for_stmt.source {
            ForSourceSyntax::Expr(expr) => self.format_expr(expr),
            ForSourceSyntax::Range {
                start,
                end,
                inclusive,
            } => {
                self.format_expr(start);
                self.out.push_str(if *inclusive { "..=" } else { "..<" });
                self.format_expr(end);
            }
        }
        self.out.push_str(" |");
        for (index, binding) in for_stmt.bindings.iter().enumerate() {
            if index > 0 {
                self.out.push_str(", ");
            }
            self.out.push_str(&binding.name);
        }
        self.out.push_str("| ");
        self.format_braced_block(&for_stmt.body, indent + 4, indent);
    }

    fn format_loop_label(&mut self, label: Option<&(String, Span)>) {
        if let Some((name, _)) = label {
            self.out.push(':');
            self.out.push_str(name);
            self.out.push(' ');
        }
    }

    fn format_while(&mut self, while_stmt: &WhileSyntax, indent: usize) {
        self.out.push_str("while ");
        self.format_loop_label(while_stmt.label.as_ref());
        self.format_expr(&while_stmt.condition);
        self.out.push(' ');
        self.format_braced_block(&while_stmt.body, indent + 4, indent);
    }

    /// Writes the optional `@asm` option array. The array is omitted when empty.
    fn format_asm_options(&mut self, asm: &AsmStatementSyntax, indent: usize) {
        if !asm.noreturn && !asm.contract.trusted() {
            return;
        }
        self.out.push_str(&" ".repeat(indent + 4));
        self.out.push('[');
        if asm.noreturn {
            self.out.push_str(".noreturn");
        }
        if asm.contract.trusted() {
            if asm.noreturn {
                self.out.push_str(", ");
            }
            self.out.push_str(".non_recursive");
        }
        self.out.push_str("],\n");
    }

    fn format_defer(&mut self, block: &BlockSyntax, error_only: bool, indent: usize) {
        self.out
            .push_str(if error_only { "errdefer " } else { "defer " });
        self.format_short_block(block, indent + 4, indent);
    }

    /// Writes a numeric literal as its author spelled it, so the base and
    /// digit separators survive formatting.
    fn push_literal(&mut self, span: Span) {
        self.out.push_str(&self.source[span.start..span.end]);
    }

    fn format_match_pattern(&mut self, pattern: &MatchPatternSyntax) {
        match pattern {
            MatchPatternSyntax::Wildcard(_) => self.out.push('_'),
            MatchPatternSyntax::Binding(name, _) => self.out.push_str(name),
            MatchPatternSyntax::Int(_, span) => self.push_literal(*span),
            MatchPatternSyntax::IntRange { span, .. } => {
                let text = &self.source[span.start..span.end];
                self.out.extend(text.split_whitespace());
            }
            MatchPatternSyntax::Bool(value, _) => {
                self.out.push_str(if *value { "true" } else { "false" });
            }
            MatchPatternSyntax::String(value, _) => self.format_string_literal(value),
            MatchPatternSyntax::TagVariant { name, payload, .. } => {
                self.out.push('.');
                self.out.push_str(name);
                if let Some(payload) = payload {
                    self.out.push_str(" |");
                    self.format_match_pattern(payload);
                    self.out.push('|');
                }
            }
            MatchPatternSyntax::OptionNone(_) => self.out.push_str("None"),
            MatchPatternSyntax::OptionSome { payload, .. } => {
                self.out.push_str("Some(");
                self.format_match_pattern(payload);
                self.out.push(')');
            }
            MatchPatternSyntax::Struct { fields, .. } => {
                self.out.push_str("{ ");
                for (index, field) in fields.iter().enumerate() {
                    if index > 0 {
                        self.out.push_str(", ");
                    }
                    self.out.push_str(&field.name);
                    self.out.push_str(": ");
                    self.format_match_pattern(&field.pattern);
                }
                self.out.push_str(" }");
            }
        }
    }

    fn format_string_literal(&mut self, value: &str) {
        self.out.push('"');
        for ch in value.chars() {
            match ch {
                '\\' => self.out.push_str("\\\\"),
                '"' => self.out.push_str("\\\""),
                '\n' => self.out.push_str("\\n"),
                '\r' => self.out.push_str("\\r"),
                '\t' => self.out.push_str("\\t"),
                '\0' => self.out.push_str("\\0"),
                // Other control characters would be invisible in source.
                _ if ch.is_ascii_control() => {
                    const HEX: &[u8; 16] = b"0123456789abcdef";
                    let byte = u32::from(ch);
                    self.out.push_str("\\x");
                    self.out.push(char::from(HEX[(byte >> 4) as usize]));
                    self.out.push(char::from(HEX[(byte & 0xf) as usize]));
                }
                _ => self.out.push(ch),
            }
        }
        self.out.push('"');
    }

    fn format_place(&mut self, place: &PlaceSyntax) {
        self.out.push_str(&place.root);
        for projection in &place.projections {
            match projection {
                PlaceProjectionSyntax::Deref(_) => self.out.push('^'),
                PlaceProjectionSyntax::Field(field, _) => {
                    self.out.push('.');
                    self.out.push_str(field);
                }
                PlaceProjectionSyntax::Index(index, _) => {
                    self.out.push('[');
                    self.format_expr(index);
                    self.out.push(']');
                }
            }
        }
    }

    fn current_line_indent(&self) -> usize {
        let start = self.out.rfind('\n').map_or(0, |index| index + 1);
        self.out[start..]
            .bytes()
            .take_while(|byte| *byte == b' ')
            .count()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive syntax formatting table keeps every expression variant visibly covered"
    )]
    fn format_expr(&mut self, expr: &ExprSyntax) {
        match expr {
            ExprSyntax::Invalid(_) => {
                unreachable!("formatter validates source expressions before rendering")
            }
            ExprSyntax::Int(_, span) | ExprSyntax::Float(_, span) => self.push_literal(*span),
            ExprSyntax::Bool(value, _) => self.out.push_str(if *value { "true" } else { "false" }),
            ExprSyntax::String(value, _) => self.format_string_literal(value),
            ExprSyntax::ArrayValue(values, _) => {
                self.out.push('[');
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        self.out.push_str(", ");
                    }
                    self.format_expr(value);
                }
                self.out.push(']');
            }
            ExprSyntax::StructType(members, span) => {
                let indent = self.current_line_indent();
                self.out.push_str("struct {\n");
                for member in members {
                    self.leading_comments(member.start(), indent + 4);
                    self.format_struct_member(member, indent + 4);
                }
                self.comments_before(span.end - 1, indent + 4);
                self.out.push_str(&" ".repeat(indent));
                self.out.push('}');
            }
            ExprSyntax::StructValue(ty, fields, span) => {
                let indent = self.current_line_indent();
                self.format_type(ty);
                let closing_brace = span.end - 1;
                if fields.is_empty() && !self.has_comment_before(closing_brace) {
                    self.out.push_str(".{}");
                    return;
                }
                let single_line = self.single_line(*span, |printer| {
                    printer.out.push_str(".{");
                    for (index, field) in fields.iter().enumerate() {
                        if index > 0 {
                            printer.out.push_str(", ");
                        }
                        printer.format_struct_value_field(field);
                    }
                    printer.out.push('}');
                });
                if single_line {
                    return;
                }
                self.out.push_str(".{\n");
                for field in fields {
                    self.leading_comments(field.name_span.start, indent + 4);
                    self.out.push_str(&" ".repeat(indent + 4));
                    self.format_struct_value_field(field);
                    self.out.push_str(",\n");
                }
                self.comments_before(closing_brace, indent + 4);
                self.out.push_str(&" ".repeat(indent));
                self.out.push('}');
            }
            ExprSyntax::FlagsValue(ty, members, _) => {
                self.format_type(ty);
                self.out.push_str(".{");
                for (index, member) in members.iter().enumerate() {
                    if index > 0 {
                        self.out.push_str(", ");
                    }
                    self.out.push_str(&member.name);
                }
                self.out.push('}');
            }
            ExprSyntax::Type(ty) => self.format_type(ty),
            ExprSyntax::Name(name) => self.out.push_str(&name.name),
            ExprSyntax::InferredMember(name) => {
                self.out.push('.');
                self.out.push_str(&name.name);
            }
            ExprSyntax::Builtin(name) => {
                self.out.push('@');
                self.out.push_str(&name.name);
            }
            ExprSyntax::AddressOf(expr, _) => {
                self.out.push('^');
                self.format_expr(expr);
            }
            ExprSyntax::Not(expr, _) => {
                self.out.push_str("not ");
                self.format_expr(expr);
            }
            ExprSyntax::Deref(expr, _) => {
                self.format_expr(expr);
                self.out.push('^');
            }
            ExprSyntax::Field(base, field) => {
                self.format_expr(base);
                self.out.push('.');
                self.out.push_str(&field.name);
            }
            ExprSyntax::Index(base, index, _) => {
                self.format_expr(base);
                self.out.push('[');
                self.format_expr(index);
                self.out.push(']');
            }
            ExprSyntax::SliceRange {
                base, start, end, ..
            } => {
                self.format_expr(base);
                self.out.push('[');
                self.format_expr(start);
                self.out.push_str("..");
                if let Some(end) = end {
                    self.format_expr(end);
                }
                self.out.push(']');
            }
            ExprSyntax::TagValue(callee, value, _) => {
                self.format_expr(callee);
                self.out.push('{');
                if let Some(value) = value {
                    self.format_expr(value);
                }
                self.out.push('}');
            }
            ExprSyntax::Call(callee, args, _) => {
                self.format_expr(callee);
                self.out.push('(');
                for (index, arg) in args.iter().enumerate() {
                    if index > 0 {
                        self.out.push_str(", ");
                    }
                    self.format_expr(arg);
                }
                self.out.push(')');
            }
            ExprSyntax::Try(expr, _) => {
                self.out.push_str("try ");
                self.format_expr(expr);
            }
            ExprSyntax::OrElse(expr, fallback, _) => {
                self.format_expr(expr);
                self.out.push_str(" orelse ");
                self.format_expr(fallback);
            }
            ExprSyntax::Logical(lhs, op, rhs, _) => {
                self.format_expr(lhs);
                self.out.push(' ');
                self.out.push_str(op.keyword());
                self.out.push(' ');
                self.format_expr(rhs);
            }
            ExprSyntax::Catch {
                expr,
                binding,
                block,
                ..
            } => {
                let indent = self.current_line_indent();
                self.format_expr(expr);
                self.out.push_str(" catch");
                if let Some(binding) = binding {
                    self.out.push_str(" |");
                    match binding {
                        ysa_syntax::OptionPatternBindingSyntax::Wildcard(_) => self.out.push('_'),
                        ysa_syntax::OptionPatternBindingSyntax::Name(name, _) => {
                            self.out.push_str(name);
                        }
                    }
                    self.out.push('|');
                }
                self.out.push(' ');
                self.format_short_block(block, indent + 4, indent);
            }
            ExprSyntax::Neg(expr, _) => {
                self.out.push('-');
                self.format_expr(expr);
            }
            ExprSyntax::Group(inner, _) => {
                self.out.push('(');
                self.format_expr(inner);
                self.out.push(')');
            }
            ExprSyntax::Binary(lhs, op, rhs, _) => {
                self.format_expr(lhs);
                self.out.push(' ');
                self.out.push_str(match op {
                    BinaryOpSyntax::Eq => "==",
                    BinaryOpSyntax::Ne => "!=",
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
                    BinaryOpSyntax::FloatNe => "!=.",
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
                self.out.push(' ');
                self.format_expr(rhs);
            }
        }
    }

    fn format_struct_value_field(&mut self, field: &StructValueFieldSyntax) {
        self.out.push_str(&field.name);
        self.out.push_str(": ");
        self.format_expr(&field.value);
    }

    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive syntax formatting table keeps every type variant visibly covered"
    )]
    fn format_type(&mut self, ty: &TypeSyntax) {
        match ty {
            TypeSyntax::Resolved { .. } | TypeSyntax::Invalid { .. } => {
                unreachable!("formatter validates source types before rendering")
            }
            TypeSyntax::Builtin { kind, .. } => self.out.push_str(kind.name()),
            TypeSyntax::Named { name, .. } => self.out.push_str(name),
            TypeSyntax::Path { segments, .. } => {
                for (index, segment) in segments.iter().enumerate() {
                    if index > 0 {
                        self.out.push('.');
                    }
                    self.out.push_str(&segment.name);
                }
            }
            TypeSyntax::Call { callee, args, .. } => {
                for (index, segment) in callee.iter().enumerate() {
                    if index > 0 {
                        self.out.push('.');
                    }
                    self.out.push_str(&segment.name);
                }
                self.out.push('(');
                for (index, arg) in args.iter().enumerate() {
                    if index > 0 {
                        self.out.push_str(", ");
                    }
                    self.format_expr(arg);
                }
                self.out.push(')');
            }
            TypeSyntax::BuiltinCall { builtin, args, .. } => {
                self.out.push('@');
                self.out.push_str(&builtin.name);
                self.out.push('(');
                for (index, arg) in args.iter().enumerate() {
                    if index > 0 {
                        self.out.push_str(", ");
                    }
                    self.format_expr(arg);
                }
                self.out.push(')');
            }
            TypeSyntax::Slice {
                element,
                zero_terminated,
                mutable,
                ..
            } => {
                if *zero_terminated {
                    self.out.push_str("[:0]");
                } else {
                    self.out.push_str("[]");
                }
                if *mutable {
                    self.out.push_str("mut ");
                }
                self.format_type(element);
            }
            TypeSyntax::UnknownArray {
                element,
                zero_terminated,
                mutable,
                ..
            } => {
                if *zero_terminated {
                    self.out.push_str("[*:0]");
                } else {
                    self.out.push_str("[*]");
                }
                if *mutable {
                    self.out.push_str("mut ");
                }
                self.format_type(element);
            }
            TypeSyntax::FixedArray { len, element, .. } => {
                self.out.push('[');
                self.out.push_str(&len.to_string());
                self.out.push(']');
                self.format_type(element);
            }
            TypeSyntax::Option { inner, .. } => {
                self.out.push('?');
                self.format_type(inner);
            }
            TypeSyntax::ErrorUnion { error, payload, .. } => {
                self.format_type(error);
                self.out.push('!');
                self.format_type(payload);
            }
            TypeSyntax::Pointer {
                pointee, mutable, ..
            } => {
                self.out.push('^');
                if *mutable {
                    self.out.push_str("mut ");
                }
                self.format_type(pointee);
            }
            TypeSyntax::Proc {
                params,
                params_trailing_comma,
                return_type,
                ..
            } => {
                self.out.push_str("proc");
                self.format_params(params, *params_trailing_comma, self.current_line_indent());
                if let Some(ty) = return_type {
                    self.out.push(' ');
                    self.format_type(ty);
                }
            }
        }
    }
}
