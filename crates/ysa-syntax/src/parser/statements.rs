//! Statement, block, binding, place, and match-pattern parsing.

use crate::Parser;
use crate::ast::{
    AssignSyntax, BindingSyntax, BlockSyntax, ForBindingSyntax, ForSourceSyntax, ForSyntax,
    MatchArmSyntax, MatchPatternSyntax, MatchSyntax, PlaceProjectionSyntax, PlaceSyntax,
    StmtSyntax, StructPatternFieldSyntax, WhileSyntax,
};
use crate::lexer::TokenKind;
use ysa_diagnostics::{Diagnostic, Span};

impl Parser<'_> {
    pub(crate) fn parse_block(&mut self) -> BlockSyntax {
        if !self.enter_nesting() {
            return BlockSyntax {
                statements: Vec::new(),
                span: self.current_span(),
            };
        }
        let result = self.parse_block_inner();
        self.nesting_depth -= 1;
        result
    }

    fn parse_block_inner(&mut self) -> BlockSyntax {
        let start = self.current_span().start;
        self.expect(TokenKind::LBrace, "expected `{` to start block");
        self.skip_newlines();

        let mut statements = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let checkpoint = self.checkpoint();
            match self.parse_statement() {
                Some(statement) => {
                    statements.push(statement);
                    if !self.has_errors_since(checkpoint) && !self.is_stmt_terminator() {
                        self.error_here(
                            "expected a new line or `}` after this statement; write each statement on its own line",
                        );
                        self.synchronize_stmt(self.index);
                    }
                    self.skip_rest_after_kept_error(checkpoint, Self::synchronize_stmt);
                }
                None => self.synchronize_stmt(checkpoint.index),
            }
            self.skip_newlines();
        }

        self.expect(TokenKind::RBrace, "expected `}` to end block");
        BlockSyntax {
            statements,
            span: Span::new(start, self.previous_span_end()),
        }
    }

    pub(crate) fn parse_statement(&mut self) -> Option<StmtSyntax> {
        if matches!(self.current_kind(), TokenKind::Builtin) && self.current_builtin_name() == "asm"
        {
            return Some(StmtSyntax::Asm(self.parse_asm_statement()?));
        }
        match self.current_kind() {
            TokenKind::Match => Some(StmtSyntax::Match(self.parse_match_statement()?)),
            TokenKind::For => Some(StmtSyntax::For(self.parse_for_statement()?)),
            TokenKind::While => Some(StmtSyntax::While(self.parse_while_statement())),
            TokenKind::Defer | TokenKind::ErrDefer => {
                let span = self.current_span();
                let error_only = matches!(self.current_kind(), TokenKind::ErrDefer);
                Some(StmtSyntax::Defer {
                    error_only,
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
                let span = self.current_span();
                self.bump();
                let value = (!self.is_stmt_terminator()).then(|| self.parse_expr());
                Some(StmtSyntax::Give { value, span })
            }
            TokenKind::Return => {
                let span = self.current_span();
                self.bump();
                if self.is_stmt_terminator() {
                    Some(StmtSyntax::Return { value: None, span })
                } else {
                    Some(StmtSyntax::Return {
                        value: Some(self.parse_expr()),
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
                        value: self.parse_expr(),
                        span,
                    })
                } else if self.looks_like_binding() {
                    Some(StmtSyntax::Binding(self.parse_binding()?))
                } else if self.looks_like_assignment() {
                    Some(StmtSyntax::Assign(self.parse_assignment()?))
                } else {
                    Some(StmtSyntax::Expr(self.parse_expr()))
                }
            }
            _ => Some(StmtSyntax::Expr(self.parse_expr())),
        }
    }

    pub(crate) fn parse_match_statement(&mut self) -> Option<MatchSyntax> {
        let keyword_span = self.current_span();
        self.expect(TokenKind::Match, "expected `match`");
        let value = self.parse_expr_before_block();
        self.skip_newlines();
        self.expect(TokenKind::LBrace, "expected `{` after match value");
        self.skip_newlines();

        let mut arms = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let pattern = self.parse_match_pattern()?;
            let guard = if self.at(&TokenKind::If) {
                self.bump();
                Some(self.parse_expr())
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
        Some(MatchSyntax {
            keyword_span,
            value,
            arms,
        })
    }

    pub(crate) fn parse_optional_loop_label(&mut self) -> Option<(String, Span)> {
        if !self.at(&TokenKind::Colon) {
            return None;
        }
        self.bump();
        let (name, span) = self.expect_ident_with_span("expected loop label name after `:`")?;
        Some((name, span))
    }

    pub(crate) fn parse_while_statement(&mut self) -> WhileSyntax {
        let keyword_span = self.current_span();
        self.expect(TokenKind::While, "expected `while`");
        let label = self.parse_optional_loop_label();
        let condition = self.parse_expr_before_block();
        self.skip_newlines();
        let body = self.parse_block();
        WhileSyntax {
            keyword_span,
            label,
            condition,
            body,
        }
    }

    pub(crate) fn parse_defer_statement(&mut self) -> BlockSyntax {
        self.bump();
        self.skip_newlines();
        self.parse_block()
    }

    pub(crate) fn parse_for_statement(&mut self) -> Option<ForSyntax> {
        let keyword_span = self.current_span();
        self.expect(TokenKind::For, "expected `for`");
        let label = self.parse_optional_loop_label();
        let first = self.parse_expr();
        let source = match self.current_kind() {
            TokenKind::DotDotLt => {
                self.bump();
                let end = self.parse_expr();
                ForSourceSyntax::Range {
                    start: first,
                    end,
                    inclusive: false,
                }
            }
            TokenKind::DotDotEqual => {
                self.bump();
                let end = self.parse_expr();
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
            keyword_span,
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

        let value = self.parse_expr();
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
        let value = self.parse_expr();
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
                let index = self.parse_expr();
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
}
