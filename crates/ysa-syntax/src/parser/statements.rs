//! Statement, block, binding, place, and match-pattern parsing.

use crate::Parser;
use crate::ast::{
    AsmOperandDirection, AsmOperandSyntax, AsmStatementSyntax, AssignSyntax, BindingSyntax,
    BlockSyntax, ForBindingSyntax, ForSourceSyntax, ForSyntax, MatchArmSyntax, MatchPatternSyntax,
    MatchSyntax, PlaceProjectionSyntax, PlaceSyntax, StmtSyntax, StructPatternFieldSyntax,
    WhileSyntax,
};
use crate::lexer::TokenKind;
use ysa_diagnostics::{Diagnostic, Span};

impl Parser<'_> {
    pub(crate) fn parse_block(&mut self) -> BlockSyntax {
        self.expect(TokenKind::LBrace, "expected `{` to start block");
        self.skip_newlines();

        let mut statements = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            match self.parse_statement() {
                Some(statement) => statements.push(statement),
                None => self.synchronize_stmt(),
            }
            self.skip_newlines();
        }

        self.expect(TokenKind::RBrace, "expected `}` to end block");
        BlockSyntax { statements }
    }

    pub(crate) fn parse_statement(&mut self) -> Option<StmtSyntax> {
        if matches!(self.current_kind(), TokenKind::Builtin) && self.current_builtin_name() == "asm"
        {
            return Some(StmtSyntax::Asm(self.parse_asm_statement()?));
        }
        match self.current_kind() {
            TokenKind::Match => Some(StmtSyntax::Match(self.parse_match_statement()?)),
            TokenKind::For => Some(StmtSyntax::For(self.parse_for_statement()?)),
            TokenKind::While => Some(StmtSyntax::While(self.parse_while_statement()?)),
            TokenKind::Defer => {
                let span = self.current_span();
                Some(StmtSyntax::Defer {
                    block: self.parse_defer_statement(),
                    span,
                })
            }
            TokenKind::Break => {
                let span = self.current_span();
                self.bump();
                let label = self.parse_optional_loop_label();
                Some(StmtSyntax::Break { label, span })
            }
            TokenKind::Continue => {
                let span = self.current_span();
                self.bump();
                let label = self.parse_optional_loop_label();
                Some(StmtSyntax::Continue { label, span })
            }
            TokenKind::Give => {
                self.bump();
                Some(StmtSyntax::Give(self.parse_expr()?))
            }
            TokenKind::Return => {
                let span = self.current_span();
                self.bump();
                if self.is_stmt_terminator() {
                    Some(StmtSyntax::Return { value: None, span })
                } else {
                    Some(StmtSyntax::Return {
                        value: Some(self.parse_expr()?),
                        span,
                    })
                }
            }
            TokenKind::Ident => {
                if self.current_text() == "_"
                    && self
                        .tokens
                        .get(self.index + 1)
                        .is_some_and(|token| token.kind.same_variant(&TokenKind::Equal))
                {
                    let span = self.current_span();
                    self.bump();
                    self.bump();
                    Some(StmtSyntax::Discard {
                        value: self.parse_expr()?,
                        span,
                    })
                } else if self.looks_like_binding() {
                    Some(StmtSyntax::Binding(self.parse_binding()?))
                } else if self.looks_like_assignment() {
                    Some(StmtSyntax::Assign(self.parse_assignment()?))
                } else {
                    Some(StmtSyntax::Expr(self.parse_expr()?))
                }
            }
            _ => Some(StmtSyntax::Expr(self.parse_expr()?)),
        }
    }

    pub(crate) fn parse_match_statement(&mut self) -> Option<MatchSyntax> {
        self.expect(TokenKind::Match, "expected `match`");
        let value = self.parse_expr_before_block()?;
        self.skip_newlines();
        self.expect(TokenKind::LBrace, "expected `{` after match value");
        self.skip_newlines();

        let mut arms = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let pattern = self.parse_match_pattern()?;
            let guard = if self.at(&TokenKind::If) {
                self.bump();
                Some(self.parse_expr()?)
            } else {
                None
            };
            self.expect(TokenKind::FatArrow, "expected `=>` after match pattern");
            let block = self.parse_block();
            arms.push(MatchArmSyntax {
                pattern,
                guard,
                block,
            });
            self.skip_newlines();
        }

        self.expect(TokenKind::RBrace, "expected `}` after match arms");
        Some(MatchSyntax { value, arms })
    }

    pub(crate) fn parse_optional_loop_label(&mut self) -> Option<(String, Span)> {
        if !self.at(&TokenKind::Colon) {
            return None;
        }
        self.bump();
        let (name, span) = self.expect_ident_with_span("expected loop label name after `:`")?;
        Some((name, span))
    }

    pub(crate) fn parse_while_statement(&mut self) -> Option<WhileSyntax> {
        self.expect(TokenKind::While, "expected `while`");
        let label = self.parse_optional_loop_label();
        let condition = self.parse_expr_before_block()?;
        self.skip_newlines();
        let body = self.parse_block();
        Some(WhileSyntax {
            label,
            condition,
            body,
        })
    }

    pub(crate) fn parse_defer_statement(&mut self) -> BlockSyntax {
        self.expect(TokenKind::Defer, "expected `defer`");
        self.skip_newlines();
        self.parse_block()
    }

    pub(crate) fn parse_for_statement(&mut self) -> Option<ForSyntax> {
        self.expect(TokenKind::For, "expected `for`");
        let label = self.parse_optional_loop_label();
        let first = self.parse_expr()?;
        let source = match self.current_kind() {
            TokenKind::DotDotLt => {
                self.bump();
                let end = self.parse_expr()?;
                ForSourceSyntax::Range {
                    start: first,
                    end,
                    inclusive: false,
                }
            }
            TokenKind::DotDotEqual => {
                self.bump();
                let end = self.parse_expr()?;
                ForSourceSyntax::Range {
                    start: first,
                    end,
                    inclusive: true,
                }
            }
            _ => ForSourceSyntax::Expr(first),
        };
        self.skip_newlines();
        self.expect(TokenKind::Pipe, "expected `|` before `for` bindings");
        let mut bindings = Vec::new();
        while !self.at(&TokenKind::Pipe) && !self.at(&TokenKind::Eof) {
            let (name, span) = self.expect_ident_with_span("expected `for` binding name")?;
            bindings.push(ForBindingSyntax { name, span });
            if self.at(&TokenKind::Comma) {
                self.bump();
                self.skip_newlines();
            } else {
                break;
            }
        }
        self.expect(TokenKind::Pipe, "expected closing `|` after `for` bindings");
        self.skip_newlines();
        let body = self.parse_block();
        Some(ForSyntax {
            label,
            source,
            bindings,
            body,
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "pattern token dispatch is exhaustive and shares one recovery contract"
    )]
    pub(crate) fn parse_match_pattern(&mut self) -> Option<MatchPatternSyntax> {
        match self.current_kind() {
            TokenKind::Ident if self.current_text() == "_" => {
                let span = self.current_span();
                self.bump();
                Some(MatchPatternSyntax::Wildcard(span))
            }
            TokenKind::Ident if self.current_text() == "None" => {
                let span = self.current_span();
                self.bump();
                Some(MatchPatternSyntax::OptionNone(span))
            }
            TokenKind::Ident if self.current_text() == "Some" => {
                let start = self.current_span().start;
                self.bump();
                self.expect(
                    TokenKind::LParen,
                    "expected `(` after `Some` in match pattern",
                );
                let payload = Box::new(self.parse_match_pattern()?);
                self.expect(TokenKind::RParen, "expected `)` after `Some(...)`");
                let end = self.tokens[self.index - 1].span.end;
                Some(MatchPatternSyntax::OptionSome {
                    payload,
                    span: Span::new(start, end),
                })
            }
            TokenKind::Dot => {
                let start = self.current_span().start;
                self.bump();
                let (name, _) = self.expect_ident_with_span("expected variant name after `.`")?;
                let payload = if self.at(&TokenKind::Pipe) {
                    self.bump();
                    let payload = Box::new(self.parse_match_pattern()?);
                    self.expect(
                        TokenKind::Pipe,
                        "expected closing `|` after variant capture",
                    );
                    Some(payload)
                } else {
                    None
                };
                let end = self.tokens[self.index - 1].span.end;
                Some(MatchPatternSyntax::TagVariant {
                    name,
                    payload,
                    span: Span::new(start, end),
                })
            }
            TokenKind::LBrace => {
                let start = self.current_span().start;
                self.bump();
                self.skip_newlines();
                let mut fields = Vec::new();
                while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                    let (name, name_span) =
                        self.expect_ident_with_span("expected struct pattern field name")?;
                    self.expect(TokenKind::Colon, "expected `:` after struct pattern field");
                    let pattern = self.parse_match_pattern()?;
                    fields.push(StructPatternFieldSyntax {
                        name,
                        name_span,
                        pattern,
                    });
                    if self.at(&TokenKind::Comma) {
                        self.bump();
                    }
                    self.skip_newlines();
                }
                self.expect(TokenKind::RBrace, "expected `}` after struct pattern");
                let end = self.tokens[self.index - 1].span.end;
                Some(MatchPatternSyntax::Struct {
                    fields,
                    span: Span::new(start, end),
                })
            }
            TokenKind::Int(value) => {
                let start_span = self.current_span();
                let value = *value;
                self.bump();
                let inclusive = if self.at(&TokenKind::DotDotEqual) {
                    self.bump();
                    Some(true)
                } else if self.at(&TokenKind::DotDotLt) {
                    self.bump();
                    Some(false)
                } else {
                    None
                };
                let Some(inclusive) = inclusive else {
                    return Some(MatchPatternSyntax::Int(value, start_span));
                };
                let TokenKind::Int(end) = self.current_kind() else {
                    self.error_here("expected integer boundary after match range operator");
                    return None;
                };
                let end = *end;
                let end_span = self.current_span();
                self.bump();
                Some(MatchPatternSyntax::IntRange {
                    start: value,
                    end,
                    inclusive,
                    span: Span::new(start_span.start, end_span.end),
                })
            }
            TokenKind::True => {
                let span = self.current_span();
                self.bump();
                Some(MatchPatternSyntax::Bool(true, span))
            }
            TokenKind::False => {
                let span = self.current_span();
                self.bump();
                Some(MatchPatternSyntax::Bool(false, span))
            }
            TokenKind::String => {
                let span = self.current_span();
                let value = self.current_string();
                self.bump();
                Some(MatchPatternSyntax::String(value, span))
            }
            TokenKind::Ident => {
                let name = self.current_name();
                let span = self.current_span();
                self.bump();
                Some(MatchPatternSyntax::Binding(name, span))
            }
            _ => {
                self.error_here(
                    "expected `.variant`, `.variant |binding|`, `true`, `false`, `None`, `Some(...)`, integer, integer range, string, or `_` in match pattern",
                );
                None
            }
        }
    }

    pub(crate) fn parse_binding(&mut self) -> Option<BindingSyntax> {
        let (name, name_span) = self.expect_ident_with_span("expected binding name")?;
        if name == "_" {
            self.diagnostics.push(Diagnostic::parse_error(
                "`_` is reserved for explicit discard syntax; write `_ = expression`",
                Some(name_span),
            ));
            return None;
        }
        let (reassignable, mutable, ty) = match self.current_kind() {
            TokenKind::DoubleColon => {
                self.bump();
                (false, false, None)
            }
            TokenKind::ColonEqual => {
                self.bump();
                (true, false, None)
            }
            TokenKind::Colon => {
                self.bump();
                let mutable = if self.at(&TokenKind::Mut) {
                    self.bump();
                    true
                } else {
                    false
                };
                let ty = self.parse_type();
                let reassignable = match self.current_kind() {
                    TokenKind::Colon => {
                        if mutable {
                            self.error_here("mutable typed bindings use `=` before the value");
                            return None;
                        }
                        self.bump();
                        false
                    }
                    TokenKind::Equal => {
                        self.bump();
                        true
                    }
                    _ => {
                        self.error_here("expected `:` or `=` before binding value");
                        return None;
                    }
                };
                (reassignable, mutable, Some(ty))
            }
            _ => {
                self.error_here("expected `::`, `:=`, or `: type :`/`: type =` binding syntax");
                return None;
            }
        };

        let value = self.parse_expr()?;
        Some(BindingSyntax {
            reassignable,
            mutable,
            name,
            name_span,
            note: None,
            ty,
            value,
        })
    }

    pub(crate) fn parse_assignment(&mut self) -> Option<AssignSyntax> {
        let target = self.parse_place()?;
        self.expect(TokenKind::Equal, "expected `=` in assignment");
        let value = self.parse_expr()?;
        Some(AssignSyntax { target, value })
    }

    pub(crate) fn parse_place(&mut self) -> Option<PlaceSyntax> {
        let (root, root_span) = self.expect_ident_with_span("expected assignment target")?;
        let mut projections = Vec::new();
        loop {
            if self.at(&TokenKind::Caret) {
                let span = self.current_span();
                self.bump();
                projections.push(PlaceProjectionSyntax::Deref(span));
                continue;
            }
            if self.at(&TokenKind::Dot) {
                self.bump();
                let (field, span) = self.expect_ident_with_span("expected field name after `.`")?;
                projections.push(PlaceProjectionSyntax::Field(field, span));
                continue;
            }
            if self.at(&TokenKind::LBracket) {
                let span = self.current_span();
                self.bump();
                let index = self.parse_expr()?;
                self.expect(TokenKind::RBracket, "expected `]` after index expression");
                projections.push(PlaceProjectionSyntax::Index(index, span));
                continue;
            }
            break;
        }
        Some(PlaceSyntax {
            root,
            root_span,
            projections,
        })
    }

    /// Parses the `[line, ...]` assembly template array.
    fn parse_asm_template_lines(&mut self) -> Option<(Vec<String>, Span)> {
        self.expect(
            TokenKind::LBracket,
            "expected `[` with template lines after `@asm`",
        );
        let mut template_lines = Vec::new();
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::RBracket) || self.at(&TokenKind::Eof) {
                break;
            }
            if self.at(&TokenKind::Comma) {
                self.bump();
                continue;
            }
            let (line, _) =
                self.expect_string_with_span("expected assembly template line string")?;
            template_lines.push(line);
            if !self.at(&TokenKind::Comma)
                && !self.at(&TokenKind::Newline)
                && !self.at(&TokenKind::RBracket)
            {
                self.error_here("expected `,` between template lines");
                return None;
            }
        }
        let close_span = self.current_span();
        self.skip_newlines();
        self.expect(TokenKind::RBracket, "expected `]` to end template lines");
        Some((template_lines, close_span))
    }

    fn parse_asm_statement(&mut self) -> Option<AsmStatementSyntax> {
        let builtin_span = self.current_span();
        self.bump();
        self.expect(TokenKind::LParen, "expected `(` after `@asm`");
        self.skip_newlines();
        let (template_lines, template_span) = self.parse_asm_template_lines()?;
        let mut operands = Vec::new();
        let mut clobbers: Vec<(String, Span)> = Vec::new();
        let mut noreturn = false;
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::RParen) || self.at(&TokenKind::Eof) {
                break;
            }
            if self.at(&TokenKind::Comma) {
                self.bump();
                continue;
            }
            let clause_span = self.current_span();
            let clause = match self.current_kind() {
                TokenKind::Ident => self.current_name(),
                TokenKind::Builtin => self.current_builtin_name(),
                _ => {
                    self.error_here(
                        "expected `in`, `out`, `inout`, `clobber`, or `noreturn` in `@asm`",
                    );
                    return None;
                }
            };
            match clause.as_str() {
                "noreturn" => {
                    noreturn = true;
                    self.bump();
                }
                "clobber" => {
                    self.bump();
                    self.expect(TokenKind::LParen, "expected `(` after `clobber`");
                    loop {
                        self.skip_newlines();
                        if self.at(&TokenKind::RParen) {
                            break;
                        }
                        let (register, register_span) =
                            self.expect_string_with_span("expected register name string")?;
                        clobbers.push((register, register_span));
                        if self.at(&TokenKind::Comma) {
                            self.bump();
                            continue;
                        }
                        break;
                    }
                    self.expect(TokenKind::RParen, "expected `)` after clobber list");
                }
                direction @ ("in" | "out" | "inout") => {
                    self.bump();
                    self.expect(TokenKind::LParen, "expected `(` after operand direction");
                    let (register, register_span) =
                        self.expect_string_with_span("expected register name string")?;
                    self.expect(TokenKind::RParen, "expected `)` after register name");
                    let value = self.parse_expr()?;
                    operands.push(AsmOperandSyntax {
                        direction: match direction {
                            "in" => AsmOperandDirection::In,
                            "out" => AsmOperandDirection::Out,
                            _ => AsmOperandDirection::InOut,
                        },
                        register,
                        register_span,
                        value,
                    });
                }
                _ => {
                    self.error_at(
                        clause_span,
                        "expected `in`, `out`, `inout`, `clobber`, or `noreturn` in `@asm`",
                    );
                    return None;
                }
            }
            if !self.at(&TokenKind::Comma)
                && !self.at(&TokenKind::Newline)
                && !self.at(&TokenKind::RParen)
            {
                self.error_at(clause_span, "expected `,` between `@asm` clauses");
                return None;
            }
        }
        self.expect(TokenKind::RParen, "expected `)` after `@asm` clauses");
        let span_end = self.previous_span_end();
        Some(AsmStatementSyntax {
            template_lines,
            template_span,
            operands,
            clobbers,
            noreturn,
            span: Span::new(builtin_span.start, span_end),
        })
    }
}
