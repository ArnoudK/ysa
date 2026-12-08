//! Lexer, parser, and source-preserving abstract syntax tree for YSA.

mod ast;
mod identity;
mod lexer;
mod parser;
mod shadowing;
pub mod syntax_visit;

pub use ast::*;
pub use identity::*;
use lexer::{LexResult, Lexer, Token, TokenKind};
use std::sync::Arc;
use ysa_diagnostics::{Diagnostic, Span};

/// Parses a complete YSA source file and returns its syntax tree and diagnostics.
#[must_use]
pub fn parse(text: &str) -> ParseResult {
    let LexResult {
        tokens,
        diagnostics,
        comments: _,
    } = Lexer::new(text).lex();
    let mut result = Parser::new(text, tokens).parse_module();
    result.diagnostics.splice(0..0, diagnostics);
    annotate_notes(text, Arc::make_mut(&mut result.module));
    shadowing::check(&result.module, text, &mut result.diagnostics);
    result
}

/// Returns the spans of line comments, excluding semicolons inside strings.
#[must_use]
pub fn comment_spans(text: &str) -> Vec<Span> {
    Lexer::new(text).lex().comments
}

struct Parser<'a> {
    source: &'a str,
    tokens: Vec<Token>,
    index: usize,
    nesting_depth: usize,
    diagnostics: Vec<Diagnostic>,
    /// Count of error nodes built so far, including silent ones for lexer
    /// `Invalid` tokens whose diagnostic the lexer already reported.
    error_nodes: usize,
}

/// Parser state saved before a speculative parse, restored when it is abandoned.
#[derive(Clone, Copy)]
struct Checkpoint {
    index: usize,
    diagnostics_len: usize,
    error_nodes: usize,
}

#[derive(Clone, Copy)]
enum BinaryPrecedence {
    Compare,
    Bitwise,
    Add,
    Mul,
}

fn with_visibility(item: ItemSyntax, public_span: Option<Span>) -> ItemSyntax {
    match public_span {
        Some(span) => ItemSyntax::Public {
            span,
            item: Box::new(item),
        },
        None => item,
    }
}

impl<'a> Parser<'a> {
    fn new(source: &'a str, tokens: Vec<Token>) -> Self {
        Self {
            source,
            tokens,
            index: 0,
            nesting_depth: 0,
            diagnostics: Vec::new(),
            error_nodes: 0,
        }
    }

    fn enter_nesting(&mut self) -> bool {
        const MAX_NESTING: usize = 64;
        if self.nesting_depth == MAX_NESTING {
            self.error_here(
                "syntax nesting limit of 64 exceeded; simplify this expression or declaration",
            );
            return false;
        }
        self.nesting_depth += 1;
        true
    }

    fn parse_module(mut self) -> ParseResult {
        let mut items = Vec::new();
        self.skip_newlines();

        while !self.at(&TokenKind::Eof) {
            let checkpoint = self.checkpoint();
            match self.parse_item() {
                Some(item) => {
                    items.push(item);
                    self.skip_rest_after_kept_error(checkpoint, Self::synchronize_item);
                }
                None => self.synchronize_item(checkpoint.index),
            }
            self.skip_newlines();
        }

        ParseResult {
            module: Arc::new(ModuleSyntax {
                source: self.source.into(),
                package: None,
                items,
            }),
            diagnostics: self.diagnostics,
        }
    }
}
fn annotate_notes(source: &str, module: &mut ModuleSyntax) {
    for item in &mut module.items {
        annotate_item_notes(source, item);
    }
}

fn annotate_item_notes(source: &str, item: &mut ItemSyntax) {
    match item {
        ItemSyntax::Public { item, .. } => annotate_item_notes(source, item),
        ItemSyntax::Directive(_) => {}
        ItemSyntax::Test(item) => annotate_block_notes(source, &mut item.body),
        ItemSyntax::Struct(item) => {
            item.note = extract_note_before(source, item.name_span);
            annotate_struct_member_notes(source, &mut item.members);
        }
        ItemSyntax::Tag(item) => item.note = extract_note_before(source, item.name_span),
        ItemSyntax::Union(item) => item.note = extract_note_before(source, item.name_span),
        ItemSyntax::Flags(item) => item.note = extract_note_before(source, item.name_span),
        ItemSyntax::Error(item) => item.note = extract_note_before(source, item.name_span),
        ItemSyntax::Protocol(item) => {
            item.note = extract_note_before(source, item.name_span);
            for method in &mut item.methods {
                method.note = extract_note_before(source, method.name_span);
            }
        }
        ItemSyntax::Opaque(item) => item.note = extract_note_before(source, item.name_span),
        ItemSyntax::Const(item) => item.note = extract_note_before(source, item.name_span),
        ItemSyntax::Proc(item) => {
            item.note = extract_note_before(source, item.name_span);
            annotate_block_notes(source, &mut item.body);
        }
    }
}

fn annotate_struct_member_notes(source: &str, members: &mut [StructMemberSyntax]) {
    for member in members {
        if let StructMemberSyntax::Item(item) = member {
            annotate_item_notes(source, item);
        }
    }
}

fn annotate_block_notes(source: &str, block: &mut BlockSyntax) {
    for statement in &mut block.statements {
        if let StmtSyntax::Binding(binding) = statement {
            binding.note = extract_note_before(source, binding.name_span);
        }
    }
}

fn extract_note_before(source: &str, span: Span) -> Option<Note> {
    let mut note = Note::new();
    let line_start = source[..span.start.min(source.len())]
        .rfind('\n')
        .map_or(0, |offset| offset + 1);
    let previous_lines = &source[..line_start.saturating_sub(1)];

    for line in previous_lines.lines().rev() {
        let trimmed = line.trim_start();
        if let Some(comment) = trimmed.strip_prefix(';') {
            let comment = comment.strip_prefix(' ').unwrap_or(comment).to_string();
            note.push(comment);
            continue;
        }
        break;
    }

    if note.is_empty() {
        None
    } else {
        note.reverse();
        Some(note)
    }
}

fn type_span(ty: &TypeSyntax) -> Span {
    match ty {
        TypeSyntax::Resolved { span, .. }
        | TypeSyntax::Invalid { span }
        | TypeSyntax::Builtin { span, .. }
        | TypeSyntax::Named { span, .. }
        | TypeSyntax::Path { span, .. }
        | TypeSyntax::Call { span, .. }
        | TypeSyntax::BuiltinCall { span, .. }
        | TypeSyntax::Slice { span, .. }
        | TypeSyntax::UnknownArray { span, .. }
        | TypeSyntax::FixedArray { span, .. }
        | TypeSyntax::Option { span, .. }
        | TypeSyntax::ErrorUnion { span, .. }
        | TypeSyntax::Pointer { span, .. }
        | TypeSyntax::Proc { span, .. } => *span,
    }
}

/// Returns the complete source extent of an expression.
#[must_use]
pub fn syntax_expr_span(expr: &ExprSyntax) -> Span {
    match expr {
        ExprSyntax::Int(_, span)
        | ExprSyntax::Float(_, span)
        | ExprSyntax::Bool(_, span)
        | ExprSyntax::String(_, span)
        | ExprSyntax::ArrayValue(_, span)
        | ExprSyntax::StructType(_, span)
        | ExprSyntax::StructValue(_, _, span)
        | ExprSyntax::FlagsValue(_, _, span)
        | ExprSyntax::TagValue(_, _, span)
        | ExprSyntax::Index(_, _, span)
        | ExprSyntax::SliceRange { span, .. }
        | ExprSyntax::OrElse(_, _, span)
        | ExprSyntax::Logical(_, _, _, span)
        | ExprSyntax::Catch { span, .. }
        | ExprSyntax::Call(_, _, span)
        | ExprSyntax::Group(_, span)
        | ExprSyntax::Invalid(span) => *span,
        ExprSyntax::AddressOf(inner, span)
        | ExprSyntax::Not(inner, span)
        | ExprSyntax::Try(inner, span)
        | ExprSyntax::Neg(inner, span) => Span::new(span.start, syntax_expr_span(inner).end),
        ExprSyntax::Deref(inner, span) => Span::new(syntax_expr_span(inner).start, span.end),
        ExprSyntax::Binary(lhs, _, rhs, _) => {
            Span::new(syntax_expr_span(lhs).start, syntax_expr_span(rhs).end)
        }
        ExprSyntax::Type(ty) => type_span(ty),
        ExprSyntax::Name(name) | ExprSyntax::InferredMember(name) => name.span,
        ExprSyntax::Builtin(name) => name.span,
        ExprSyntax::Field(base, field) => Span::new(syntax_expr_span(base).start, field.span.end),
    }
}

#[cfg(test)]
mod tests;
