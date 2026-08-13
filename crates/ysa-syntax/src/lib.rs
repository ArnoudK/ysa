//! Lexer, parser, and source-preserving abstract syntax tree for YSA.

mod ast;
mod lexer;

pub use ast::*;
use lexer::{LexResult, Lexer, Token, TokenKind};
use ysa_diagnostics::{Diagnostic, Span};

/// Parses a complete YSA source file and returns its syntax tree and diagnostics.
#[must_use]
pub fn parse(text: &str) -> ParseResult {
    let LexResult {
        tokens,
        diagnostics,
    } = Lexer::new(text).lex();
    let mut result = Parser::new(text, tokens).parse_module();
    result.diagnostics.splice(0..0, diagnostics);
    annotate_notes(text, &mut result.module);
    result
}

struct Parser<'a> {
    source: &'a str,
    tokens: Vec<Token>,
    index: usize,
    diagnostics: Vec<Diagnostic>,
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
            diagnostics: Vec::new(),
        }
    }

    fn parse_module(mut self) -> ParseResult {
        let mut items = Vec::new();
        self.skip_newlines();

        while !self.at(&TokenKind::Eof) {
            match self.parse_item() {
                Some(item) => items.push(item),
                None => self.synchronize_item(),
            }
            self.skip_newlines();
        }

        ParseResult {
            module: ModuleSyntax {
                package: None,
                items,
            },
            diagnostics: self.diagnostics,
        }
    }

    fn parse_item(&mut self) -> Option<ItemSyntax> {
        let public_span = if self.at(&TokenKind::Pub) {
            let span = self.current_span();
            self.bump();
            Some(span)
        } else {
            None
        };
        if self.at(&TokenKind::Builtin) && self.current_builtin_text() == "test" {
            if public_span.is_some() {
                self.error_here("`@test` bodies cannot be exported");
                return None;
            }
            return self.parse_test().map(ItemSyntax::Test);
        }
        if matches!(self.current_kind(), TokenKind::Builtin) {
            if public_span.is_some() {
                self.error_here("`pub` can only export a named declaration");
                return None;
            }
            let expr = self.parse_expr()?;
            return Some(ItemSyntax::Directive(DirectiveSyntax { expr }));
        }
        let (name, name_span) = self.expect_ident_with_span("expected item name")?;
        self.expect(TokenKind::DoubleColon, "expected `::` after item name");
        let comptime = if self.at(&TokenKind::Comptime) {
            self.bump();
            true
        } else {
            false
        };
        if self.at_flags_keyword() {
            if comptime {
                self.error_here("`comptime` is only allowed before `proc`");
                return None;
            }
            return Some(with_visibility(
                ItemSyntax::Flags(self.parse_flags(name, name_span)),
                public_span,
            ));
        }
        let item = match self.current_kind() {
            TokenKind::Struct if !comptime => {
                Some(ItemSyntax::Struct(self.parse_struct(name, name_span)))
            }
            TokenKind::Tag if !comptime => Some(ItemSyntax::Tag(self.parse_tag(name, name_span))),
            TokenKind::Error if !comptime => {
                Some(ItemSyntax::Error(self.parse_error(name, name_span)))
            }
            TokenKind::Protocol if !comptime => {
                Some(ItemSyntax::Protocol(self.parse_protocol(name, name_span)))
            }
            TokenKind::Opaque if !comptime => {
                self.bump();
                Some(ItemSyntax::Opaque(OpaqueSyntax {
                    name,
                    name_span,
                    note: None,
                }))
            }
            TokenKind::Struct
            | TokenKind::Tag
            | TokenKind::Error
            | TokenKind::Protocol
            | TokenKind::Opaque => {
                self.error_here("`comptime` is only allowed before `proc`");
                None
            }
            TokenKind::Proc => Some(ItemSyntax::Proc(self.parse_proc(name, name_span, comptime))),
            _ if !comptime => Some(ItemSyntax::Const(self.parse_const(name, name_span)?)),
            _ => {
                self.error_here(
                    "expected `struct`, `tag`, `flags`, `error`, `protocol`, `opaque`, `proc`, or a comptime value after `::`",
                );
                None
            }
        }?;
        Some(with_visibility(item, public_span))
    }

    fn parse_test(&mut self) -> Option<TestSyntax> {
        let start = self.current_span().start;
        self.bump();
        self.expect(TokenKind::LParen, "expected `(` after `@test`");
        if !self.at(&TokenKind::String) {
            self.error_here("expected a string display name in `@test`");
            return None;
        }
        let name_span = self.current_span();
        let display_name = self.current_string();
        self.bump();
        self.expect(
            TokenKind::RParen,
            "expected `)` after the test display name",
        );
        let body_start = self.current_span().start;
        let body = self.parse_block();
        let end = self.tokens[self.index.saturating_sub(1)].span.end;
        Some(TestSyntax {
            display_name,
            name_span,
            span: Span::new(start, end),
            body_span: Span::new(body_start, end),
            body,
        })
    }

    fn parse_const(&mut self, name: String, name_span: Span) -> Option<ConstSyntax> {
        let value = self.parse_expr()?;
        Some(ConstSyntax {
            name,
            name_span,
            note: None,
            value,
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "struct member recovery is kept beside member dispatch so every recovery path is explicit"
    )]
    fn parse_struct(&mut self, name: String, name_span: Span) -> StructSyntax {
        self.bump();
        self.expect(TokenKind::LBrace, "expected `{` after `struct`");
        self.skip_newlines();

        let mut members = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            self.skip_newlines();
            if self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof) {
                break;
            }
            let public_span = if self.at(&TokenKind::Pub) {
                let span = self.current_span();
                self.bump();
                Some(span)
            } else {
                None
            };
            let Some((member_name, member_name_span)) =
                self.expect_ident_with_span("expected member name")
            else {
                self.synchronize_brace();
                break;
            };

            match self.current_kind() {
                TokenKind::Colon => {
                    if public_span.is_some() {
                        self.error_here("`pub` can only export a nested declaration, not a field");
                    }
                    self.bump();
                    let mutable = if self.at(&TokenKind::Mut) {
                        self.bump();
                        true
                    } else {
                        true
                    };
                    let ty = self.parse_type();
                    members.push(StructMemberSyntax::Field(FieldSyntax {
                        name: member_name,
                        name_span: member_name_span,
                        mutable,
                        ty,
                    }));
                    if self.at(&TokenKind::Comma) {
                        self.bump();
                    }
                }
                TokenKind::DoubleColon => {
                    self.bump();
                    let comptime = if self.at(&TokenKind::Comptime) {
                        self.bump();
                        true
                    } else {
                        false
                    };
                    if self.at_flags_keyword() {
                        if comptime {
                            self.error_here("`comptime` is only allowed before `proc`");
                            self.synchronize_brace();
                            break;
                        }
                        members.push(StructMemberSyntax::Item(with_visibility(
                            ItemSyntax::Flags(self.parse_flags(member_name, member_name_span)),
                            public_span,
                        )));
                        self.skip_newlines();
                        continue;
                    }
                    match self.current_kind() {
                        TokenKind::Struct if !comptime => {
                            members.push(StructMemberSyntax::Item(with_visibility(
                                ItemSyntax::Struct(
                                    self.parse_struct(member_name, member_name_span),
                                ),
                                public_span,
                            )));
                        }
                        TokenKind::Tag if !comptime => {
                            members.push(StructMemberSyntax::Item(with_visibility(
                                ItemSyntax::Tag(self.parse_tag(member_name, member_name_span)),
                                public_span,
                            )));
                        }
                        TokenKind::Error if !comptime => {
                            members.push(StructMemberSyntax::Item(with_visibility(
                                ItemSyntax::Error(self.parse_error(member_name, member_name_span)),
                                public_span,
                            )));
                        }
                        TokenKind::Protocol if !comptime => {
                            members.push(StructMemberSyntax::Item(with_visibility(
                                ItemSyntax::Protocol(
                                    self.parse_protocol(member_name, member_name_span),
                                ),
                                public_span,
                            )));
                        }
                        TokenKind::Opaque if !comptime => {
                            self.bump();
                            members.push(StructMemberSyntax::Item(with_visibility(
                                ItemSyntax::Opaque(OpaqueSyntax {
                                    name: member_name,
                                    name_span: member_name_span,
                                    note: None,
                                }),
                                public_span,
                            )));
                        }
                        TokenKind::Struct
                        | TokenKind::Tag
                        | TokenKind::Error
                        | TokenKind::Protocol
                        | TokenKind::Opaque => {
                            self.error_here("`comptime` is only allowed before `proc`");
                            self.synchronize_brace();
                            break;
                        }
                        TokenKind::Proc => {
                            members.push(StructMemberSyntax::Item(with_visibility(
                                ItemSyntax::Proc(self.parse_proc(
                                    member_name,
                                    member_name_span,
                                    comptime,
                                )),
                                public_span,
                            )));
                        }
                        _ if !comptime => {
                            if let Some(item) =
                                self.parse_const(member_name.clone(), member_name_span)
                            {
                                members.push(StructMemberSyntax::Item(with_visibility(
                                    ItemSyntax::Const(item),
                                    public_span,
                                )));
                            } else {
                                members.push(StructMemberSyntax::Item(ItemSyntax::Error(
                                    ErrorSyntax {
                                        name: member_name,
                                        name_span: member_name_span,
                                        note: None,
                                        variants: Vec::new(),
                                    },
                                )));
                                self.synchronize_brace();
                                break;
                            }
                        }
                        _ => {
                            self.error_here(
                                "expected `struct`, `tag`, `flags`, `error`, `protocol`, `proc`, or a comptime value after `::`",
                            );
                            self.synchronize_brace();
                            break;
                        }
                    }
                }
                _ => {
                    self.error_here("expected `:` for field or `::` for nested item");
                    self.synchronize_brace();
                    break;
                }
            }
            self.skip_newlines();
        }

        self.expect(TokenKind::RBrace, "expected `}` after struct body");
        StructSyntax {
            name,
            name_span,
            note: None,
            members,
        }
    }

    fn parse_tag(&mut self, name: String, name_span: Span) -> TagSyntax {
        self.bump();
        self.expect(TokenKind::LBrace, "expected `{` after `tag`");
        self.skip_newlines();

        let mut variants = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let Some((variant_name, variant_name_span)) =
                self.expect_ident_with_span("expected variant name")
            else {
                self.synchronize_brace();
                break;
            };
            self.expect(TokenKind::Colon, "expected `:` after variant name");
            let ty = self.parse_type();
            variants.push(FieldSyntax {
                name: variant_name,
                name_span: variant_name_span,
                mutable: false,
                ty,
            });
            if self.at(&TokenKind::Comma) {
                self.bump();
            }
            self.skip_newlines();
        }

        self.expect(TokenKind::RBrace, "expected `}` after tag body");
        TagSyntax {
            name,
            name_span,
            note: None,
            variants,
        }
    }

    fn parse_flags(&mut self, name: String, name_span: Span) -> FlagsSyntax {
        self.bump();
        self.expect(TokenKind::LParen, "expected `(` after `flags`");
        let backing = self.parse_type();
        self.expect(TokenKind::RParen, "expected `)` after flags backing type");
        self.expect(TokenKind::LBrace, "expected `{` after flags backing type");
        self.skip_newlines();

        let mut members = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let Some((member, span)) = self.expect_ident_with_span("expected flag member name")
            else {
                self.synchronize_brace();
                break;
            };
            members.push(NameExprSyntax { name: member, span });
            if self.at(&TokenKind::Comma) {
                self.bump();
            }
            self.skip_newlines();
        }
        self.expect(TokenKind::RBrace, "expected `}` after flags body");
        FlagsSyntax {
            name,
            name_span,
            note: None,
            backing,
            members,
        }
    }

    fn parse_error(&mut self, name: String, name_span: Span) -> ErrorSyntax {
        self.bump();
        self.expect(TokenKind::LBrace, "expected `{` after `error`");
        self.skip_newlines();

        let mut variants = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let Some((variant_name, variant_name_span)) =
                self.expect_ident_with_span("expected error variant name")
            else {
                self.synchronize_brace();
                break;
            };
            variants.push(NameExprSyntax {
                name: variant_name,
                span: variant_name_span,
            });
            if self.at(&TokenKind::Comma) {
                self.bump();
            }
            self.skip_newlines();
        }

        self.expect(TokenKind::RBrace, "expected `}` after error body");
        ErrorSyntax {
            name,
            name_span,
            note: None,
            variants,
        }
    }

    fn parse_protocol(&mut self, name: String, name_span: Span) -> ProtocolSyntax {
        self.bump();
        self.expect(TokenKind::LBrace, "expected `{` after `protocol`");
        self.skip_newlines();

        let mut methods = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let Some((method_name, method_name_span)) =
                self.expect_ident_with_span("expected protocol method name")
            else {
                self.synchronize_brace();
                break;
            };
            self.expect(
                TokenKind::DoubleColon,
                "expected `::` after protocol method name",
            );
            if !self.at(&TokenKind::Proc) {
                self.error_here("protocol members must be `proc` signatures");
                self.synchronize_brace();
                break;
            }
            methods.push(self.parse_proc_signature(method_name, method_name_span, false));
            if self.at(&TokenKind::Comma) {
                self.bump();
            }
            self.skip_newlines();
        }

        self.expect(TokenKind::RBrace, "expected `}` after protocol body");
        ProtocolSyntax {
            name,
            name_span,
            note: None,
            methods,
        }
    }

    fn parse_proc(&mut self, name: String, name_span: Span, comptime: bool) -> ProcSyntax {
        let mut proc = self.parse_proc_signature(name, name_span, comptime);
        proc.body = self.parse_block();
        proc
    }

    fn parse_proc_signature(
        &mut self,
        name: String,
        name_span: Span,
        comptime: bool,
    ) -> ProcSyntax {
        self.bump();
        self.expect(TokenKind::LParen, "expected `(` after `proc`");

        let mut params = Vec::new();
        let mut params_trailing_comma = false;
        self.skip_newlines();
        while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
            if self.at(&TokenKind::DotDot) {
                let variadic_span = self.current_span();
                self.bump();
                self.diagnostics.push(Diagnostic::parse_error(
                    "YSA procedure definitions cannot be C-variadic",
                    Some(variadic_span),
                ));
                break;
            }
            let Some((param_name, param_name_span)) =
                self.expect_ident_with_span("expected parameter name")
            else {
                break;
            };
            self.expect(TokenKind::Colon, "expected `:` after parameter name");
            let mutable = if self.at(&TokenKind::Mut) {
                self.bump();
                true
            } else {
                false
            };
            let ty = self.parse_type();
            params.push(ParamSyntax {
                mutable,
                name: param_name,
                name_span: param_name_span,
                ty,
            });

            if self.at(&TokenKind::Comma) {
                self.bump();
                params_trailing_comma = true;
                self.skip_newlines();
            } else {
                break;
            }
        }
        self.expect(TokenKind::RParen, "expected `)` after parameters");

        let return_type = if self.at_type_start() {
            Some(self.parse_type())
        } else {
            None
        };

        ProcSyntax {
            name,
            name_span,
            note: None,
            comptime,
            params,
            params_trailing_comma,
            return_type,
            body: BlockSyntax {
                statements: Vec::new(),
            },
        }
    }

    fn parse_block(&mut self) -> BlockSyntax {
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

    fn parse_statement(&mut self) -> Option<StmtSyntax> {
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
                Some(StmtSyntax::Break(span))
            }
            TokenKind::Continue => {
                let span = self.current_span();
                self.bump();
                Some(StmtSyntax::Continue(span))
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

    fn parse_match_statement(&mut self) -> Option<MatchSyntax> {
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

    fn parse_while_statement(&mut self) -> Option<WhileSyntax> {
        self.expect(TokenKind::While, "expected `while`");
        let condition = self.parse_expr_before_block()?;
        self.skip_newlines();
        let body = self.parse_block();
        Some(WhileSyntax { condition, body })
    }

    fn parse_defer_statement(&mut self) -> BlockSyntax {
        self.expect(TokenKind::Defer, "expected `defer`");
        self.skip_newlines();
        self.parse_block()
    }

    fn parse_for_statement(&mut self) -> Option<ForSyntax> {
        self.expect(TokenKind::For, "expected `for`");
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
            source,
            bindings,
            body,
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "pattern token dispatch is exhaustive and shares one recovery contract"
    )]
    fn parse_match_pattern(&mut self) -> Option<MatchPatternSyntax> {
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

    fn parse_binding(&mut self) -> Option<BindingSyntax> {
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

    fn parse_assignment(&mut self) -> Option<AssignSyntax> {
        let target = self.parse_place()?;
        self.expect(TokenKind::Equal, "expected `=` in assignment");
        let value = self.parse_expr()?;
        Some(AssignSyntax { target, value })
    }

    fn parse_place(&mut self) -> Option<PlaceSyntax> {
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

    fn parse_expr(&mut self) -> Option<ExprSyntax> {
        self.parse_compare_expr(true)
    }

    fn parse_expr_without_tag_value(&mut self) -> Option<ExprSyntax> {
        self.parse_compare_expr(false)
    }

    fn parse_expr_before_block(&mut self) -> Option<ExprSyntax> {
        let checkpoint = self.index;
        let diagnostics_len = self.diagnostics.len();
        if let Some(expr) = self.parse_expr()
            && self.at(&TokenKind::LBrace)
        {
            return Some(expr);
        }
        self.index = checkpoint;
        self.diagnostics.truncate(diagnostics_len);
        self.parse_expr_without_tag_value()
    }

    fn parse_compare_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_bitwise_expr,
            BinaryPrecedence::Compare,
            true,
        )
    }

    fn parse_bitwise_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_add_expr,
            BinaryPrecedence::Bitwise,
            false,
        )
    }

    fn parse_add_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_mul_expr,
            BinaryPrecedence::Add,
            false,
        )
    }

    fn parse_mul_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_unary_expr,
            BinaryPrecedence::Mul,
            false,
        )
    }

    fn parse_binary_expr(
        &mut self,
        allow_tag_value: bool,
        parse_operand: fn(&mut Self, bool) -> Option<ExprSyntax>,
        precedence: BinaryPrecedence,
        whole_expr_span: bool,
    ) -> Option<ExprSyntax> {
        let mut expr = parse_operand(self, allow_tag_value)?;
        while let Some(op) = self.current_binary_op(precedence) {
            let operator_span = self.current_span();
            self.bump();
            let rhs = parse_operand(self, allow_tag_value)?;
            let span = if whole_expr_span {
                Span::new(syntax_expr_span(&expr).start, syntax_expr_span(&rhs).end)
            } else {
                operator_span
            };
            expr = ExprSyntax::Binary(Box::new(expr), op, Box::new(rhs), span);
        }
        Some(expr)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "prefix and primary expression dispatch is exhaustive and preserves local recovery state"
    )]
    fn parse_unary_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        if self.at(&TokenKind::Not) {
            let span = self.current_span();
            self.bump();
            let expr = self.parse_unary_expr(allow_tag_value)?;
            return Some(ExprSyntax::Not(Box::new(expr), span));
        }

        if self.at(&TokenKind::Minus) {
            let span = self.current_span();
            self.bump();
            let expr = self.parse_unary_expr(allow_tag_value)?;
            return Some(ExprSyntax::Neg(Box::new(expr), span));
        }

        if self.at(&TokenKind::Caret) {
            let span = self.current_span();
            self.bump();
            let expr = self.parse_unary_expr(allow_tag_value)?;
            return Some(ExprSyntax::AddressOf(Box::new(expr), span));
        }

        if self.at(&TokenKind::Try) {
            let span = self.current_span();
            self.bump();
            let expr = self.parse_unary_expr(allow_tag_value)?;
            return Some(ExprSyntax::Try(Box::new(expr), span));
        }

        if matches!(
            self.current_kind(),
            TokenKind::Ident | TokenKind::Builtin | TokenKind::LBracket
        ) && let Some(expr) = self.try_parse_struct_value_expr()
        {
            return Some(expr);
        }

        let mut expr = match self.current_kind() {
            TokenKind::Int(value) => {
                let value = *value;
                let span = self.current_span();
                self.bump();
                ExprSyntax::Int(value, span)
            }
            TokenKind::Float(bits) => {
                let bits = *bits;
                let span = self.current_span();
                self.bump();
                ExprSyntax::Float(bits, span)
            }
            TokenKind::True => {
                let span = self.current_span();
                self.bump();
                ExprSyntax::Bool(true, span)
            }
            TokenKind::False => {
                let span = self.current_span();
                self.bump();
                ExprSyntax::Bool(false, span)
            }
            TokenKind::String => {
                let value = self.current_string();
                let span = self.current_span();
                self.bump();
                ExprSyntax::String(value, span)
            }
            TokenKind::LBracket => {
                let start = self.current_span().start;
                self.bump();
                self.skip_newlines();
                let mut values = Vec::new();
                while !self.at(&TokenKind::RBracket) && !self.at(&TokenKind::Eof) {
                    let Some(value) = self.parse_expr() else {
                        break;
                    };
                    values.push(value);
                    if self.at(&TokenKind::Comma) {
                        self.bump();
                        self.skip_newlines();
                    } else {
                        break;
                    }
                }
                let end = self.current_span().end;
                self.expect(TokenKind::RBracket, "expected `]` after array literal");
                ExprSyntax::ArrayValue(values, Span::new(start, end))
            }
            TokenKind::Ident => {
                let name = self.current_name();
                let span = self.current_span();
                self.bump();
                ExprSyntax::Name(NameExprSyntax { name, span })
            }
            TokenKind::Builtin => {
                let name = self.current_builtin_name();
                let kind = BuiltinKind::from_name(&name);
                let span = self.current_span();
                self.bump();
                ExprSyntax::Builtin(BuiltinExprSyntax { name, kind, span })
            }
            TokenKind::Dot => {
                let start = self.current_span().start;
                self.bump();
                let (name, end_span) =
                    self.expect_ident_with_span("expected member name after leading `.`")?;
                ExprSyntax::InferredMember(NameExprSyntax {
                    name,
                    span: Span::new(start, end_span.end),
                })
            }
            TokenKind::Struct => {
                let start = self.current_span().start;
                self.bump();
                self.expect(TokenKind::LBrace, "expected `{` after `struct`");
                self.skip_newlines();
                let mut members = Vec::new();
                while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                    self.skip_newlines();
                    if self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof) {
                        break;
                    }
                    let Some((member_name, member_name_span)) =
                        self.expect_ident_with_span("expected member name in anonymous struct")
                    else {
                        break;
                    };
                    match self.current_kind() {
                        TokenKind::Colon => {
                            self.bump();
                            let mutable = if self.at(&TokenKind::Mut) {
                                self.bump();
                                true
                            } else {
                                true
                            };
                            let ty = self.parse_type();
                            members.push(StructMemberSyntax::Field(FieldSyntax {
                                name: member_name,
                                name_span: member_name_span,
                                mutable,
                                ty,
                            }));
                            if self.at(&TokenKind::Comma) {
                                self.bump();
                                self.skip_newlines();
                            }
                        }
                        TokenKind::DoubleColon => {
                            self.bump();
                            let comptime = if self.at(&TokenKind::Comptime) {
                                self.bump();
                                true
                            } else {
                                false
                            };
                            if self.at_flags_keyword() {
                                if comptime {
                                    self.error_here("`comptime` is only allowed before `proc`");
                                    self.synchronize_brace();
                                    break;
                                }
                                members.push(StructMemberSyntax::Item(ItemSyntax::Flags(
                                    self.parse_flags(member_name, member_name_span),
                                )));
                                self.skip_newlines();
                                continue;
                            }
                            match self.current_kind() {
                                TokenKind::Struct if !comptime => {
                                    members.push(StructMemberSyntax::Item(ItemSyntax::Struct(
                                        self.parse_struct(member_name, member_name_span),
                                    )));
                                }
                                TokenKind::Tag if !comptime => {
                                    members.push(StructMemberSyntax::Item(ItemSyntax::Tag(
                                        self.parse_tag(member_name, member_name_span),
                                    )));
                                }
                                TokenKind::Error if !comptime => {
                                    members.push(StructMemberSyntax::Item(ItemSyntax::Error(
                                        self.parse_error(member_name, member_name_span),
                                    )));
                                }
                                TokenKind::Protocol if !comptime => {
                                    members.push(StructMemberSyntax::Item(ItemSyntax::Protocol(
                                        self.parse_protocol(member_name, member_name_span),
                                    )));
                                }
                                TokenKind::Opaque if !comptime => {
                                    self.bump();
                                    members.push(StructMemberSyntax::Item(ItemSyntax::Opaque(
                                        OpaqueSyntax {
                                            name: member_name,
                                            name_span: member_name_span,
                                            note: None,
                                        },
                                    )));
                                }
                                TokenKind::Struct
                                | TokenKind::Tag
                                | TokenKind::Error
                                | TokenKind::Protocol
                                | TokenKind::Opaque
                                    if comptime =>
                                {
                                    self.error_here("`comptime` is only allowed before `proc`");
                                    self.synchronize_brace();
                                    break;
                                }
                                TokenKind::Proc => {
                                    members.push(StructMemberSyntax::Item(ItemSyntax::Proc(
                                        self.parse_proc(member_name, member_name_span, comptime),
                                    )));
                                }
                                _ if !comptime => {
                                    if let Some(item) =
                                        self.parse_const(member_name.clone(), member_name_span)
                                    {
                                        members.push(StructMemberSyntax::Item(ItemSyntax::Const(
                                            item,
                                        )));
                                    } else {
                                        members.push(StructMemberSyntax::Item(ItemSyntax::Error(
                                            ErrorSyntax {
                                                name: member_name,
                                                name_span: member_name_span,
                                                note: None,
                                                variants: Vec::new(),
                                            },
                                        )));
                                        self.synchronize_brace();
                                        break;
                                    }
                                }
                                _ => {
                                    self.error_here(
                                        "expected `struct`, `tag`, `flags`, `error`, `protocol`, `proc`, or a comptime value after `::`",
                                    );
                                    self.synchronize_brace();
                                    break;
                                }
                            }
                        }
                        _ => {
                            self.error_here("expected `:` for field or `::` for nested item");
                            self.synchronize_brace();
                            break;
                        }
                    }
                }
                let end = self.current_span().end;
                self.expect(
                    TokenKind::RBrace,
                    "expected `}` after anonymous struct members",
                );
                ExprSyntax::StructType(members, Span::new(start, end))
            }
            TokenKind::Proc => ExprSyntax::Type(self.parse_type()),
            _ => {
                self.error_here("expected expression");
                return None;
            }
        };

        loop {
            if self.at(&TokenKind::Caret) {
                let span = self.current_span();
                self.bump();
                expr = ExprSyntax::Deref(Box::new(expr), span);
                continue;
            }
            if self.at(&TokenKind::Dot) {
                self.bump();
                let (field, span) = self.expect_ident_with_span("expected field name after `.`")?;
                expr = ExprSyntax::Field(Box::new(expr), NameExprSyntax { name: field, span });
                continue;
            }
            if self.at(&TokenKind::LBracket) {
                let start = syntax_expr_span(&expr).start;
                self.bump();
                let index = self.parse_expr()?;
                if self.at(&TokenKind::DotDot) {
                    self.bump();
                    let range_end = if self.at(&TokenKind::RBracket) {
                        None
                    } else {
                        Some(Box::new(self.parse_expr()?))
                    };
                    let end = range_end.as_ref().map_or_else(
                        || syntax_expr_span(&index).end,
                        |expr| syntax_expr_span(expr).end,
                    );
                    self.expect(TokenKind::RBracket, "expected `]` after slice range");
                    expr = ExprSyntax::SliceRange {
                        base: Box::new(expr),
                        start: Box::new(index),
                        end: range_end,
                        span: Span::new(start, end),
                    };
                } else {
                    let end = syntax_expr_span(&index).end;
                    self.expect(TokenKind::RBracket, "expected `]` after index expression");
                    expr =
                        ExprSyntax::Index(Box::new(expr), Box::new(index), Span::new(start, end));
                }
                continue;
            }
            if allow_tag_value
                && self.at(&TokenKind::LBrace)
                && matches!(expr, ExprSyntax::Field(_, _))
            {
                let span = self.current_span();
                self.bump();
                let value = if self.at(&TokenKind::RBrace) {
                    None
                } else {
                    Some(Box::new(self.parse_expr()?))
                };
                self.expect(TokenKind::RBrace, "expected `}` after tag payload");
                expr = ExprSyntax::TagValue(Box::new(expr), value, span);
                continue;
            }
            if self.at(&TokenKind::LParen) {
                self.bump();
                let mut args = Vec::new();
                self.skip_newlines();
                while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                    if args.is_empty()
                        && matches!(
                            &expr,
                            ExprSyntax::Builtin(BuiltinExprSyntax {
                                kind: BuiltinKind::IntCast
                                    | BuiltinKind::Truncate
                                    | BuiltinKind::PtrCast
                                    | BuiltinKind::Null
                                    | BuiltinKind::AtomicInit,
                                ..
                            })
                        )
                    {
                        args.push(ExprSyntax::Type(self.parse_type()));
                    } else {
                        args.push(self.parse_expr()?);
                    }
                    if self.at(&TokenKind::Comma) {
                        self.bump();
                        self.skip_newlines();
                    } else {
                        break;
                    }
                }
                self.expect(TokenKind::RParen, "expected `)` after call arguments");
                expr = ExprSyntax::Call(Box::new(expr), args);
                continue;
            }
            if self.at(&TokenKind::Catch) {
                let start = syntax_expr_span(&expr).start;
                self.bump();
                let binding = if self.at(&TokenKind::Pipe) {
                    self.bump();
                    let binding = match self.current_kind() {
                        TokenKind::Ident if self.current_text() == "_" => {
                            let span = self.current_span();
                            self.bump();
                            OptionPatternBindingSyntax::Wildcard(span)
                        }
                        TokenKind::Ident => {
                            let name = self.current_name();
                            let span = self.current_span();
                            self.bump();
                            OptionPatternBindingSyntax::Name(name, span)
                        }
                        _ => {
                            self.error_here("expected `_` or a binding name in `catch` capture");
                            return None;
                        }
                    };
                    self.expect(
                        TokenKind::Pipe,
                        "expected closing `|` after `catch` capture",
                    );
                    Some(binding)
                } else {
                    None
                };
                self.skip_newlines();
                let block = self.parse_block();
                let end = self.tokens[self.index - 1].span.end;
                expr = ExprSyntax::Catch {
                    expr: Box::new(expr),
                    binding,
                    block,
                    span: Span::new(start, end),
                };
                continue;
            }
            if self.at(&TokenKind::Orelse) {
                let start = syntax_expr_span(&expr).start;
                self.bump();
                let fallback = self.parse_expr()?;
                let end = syntax_expr_span(&fallback).end;
                expr =
                    ExprSyntax::OrElse(Box::new(expr), Box::new(fallback), Span::new(start, end));
                continue;
            }
            break;
        }

        Some(expr)
    }

    fn try_parse_struct_value_expr(&mut self) -> Option<ExprSyntax> {
        let start = self.index;
        let diagnostics_len = self.diagnostics.len();
        let ty = self.parse_type();
        if !self.at(&TokenKind::Dot) || self.peek_kind_n(1) != Some(&TokenKind::LBrace) {
            self.index = start;
            self.diagnostics.truncate(diagnostics_len);
            return None;
        }

        let literal_start = type_span(&ty).start;
        self.bump();
        self.expect(
            TokenKind::LBrace,
            "expected `{` after `.` in struct value literal",
        );
        self.skip_newlines();
        let mut fields = Vec::new();
        let mut members = Vec::new();
        let mut is_flags = false;
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let Some((name, name_span)) =
                self.expect_ident_with_span("expected member name in typed value literal")
            else {
                break;
            };
            if self.at(&TokenKind::Colon) {
                if is_flags || !members.is_empty() {
                    self.error_here("cannot mix flag members and struct fields in one literal");
                    break;
                }
                self.bump();
                let Some(value) = self.parse_expr() else {
                    break;
                };
                fields.push(StructValueFieldSyntax {
                    name,
                    name_span,
                    value,
                });
            } else {
                if !fields.is_empty() {
                    self.error_here("cannot mix struct fields and flag members in one literal");
                    break;
                }
                is_flags = true;
                members.push(NameExprSyntax {
                    name,
                    span: name_span,
                });
            }
            if self.at(&TokenKind::Comma) {
                self.bump();
                self.skip_newlines();
            } else {
                break;
            }
        }
        let end = self.current_span().end;
        self.expect(TokenKind::RBrace, "expected `}` after typed value literal");
        if is_flags {
            Some(ExprSyntax::FlagsValue(
                ty,
                members,
                Span::new(literal_start, end),
            ))
        } else {
            Some(ExprSyntax::StructValue(
                ty,
                fields,
                Span::new(literal_start, end),
            ))
        }
    }

    fn current_binary_op(&self, precedence: BinaryPrecedence) -> Option<BinaryOpSyntax> {
        match (precedence, self.current_kind()) {
            (BinaryPrecedence::Compare, TokenKind::EqualEqual) => Some(BinaryOpSyntax::Eq),
            (BinaryPrecedence::Compare, TokenKind::Less) => Some(BinaryOpSyntax::Lt),
            (BinaryPrecedence::Compare, TokenKind::LessEqual) => Some(BinaryOpSyntax::Le),
            (BinaryPrecedence::Compare, TokenKind::Greater) => Some(BinaryOpSyntax::Gt),
            (BinaryPrecedence::Compare, TokenKind::GreaterEqual) => Some(BinaryOpSyntax::Ge),
            (BinaryPrecedence::Compare, TokenKind::EqualEqualDot) => Some(BinaryOpSyntax::FloatEq),
            (BinaryPrecedence::Compare, TokenKind::LessDot) => Some(BinaryOpSyntax::FloatLt),
            (BinaryPrecedence::Compare, TokenKind::LessEqualDot) => Some(BinaryOpSyntax::FloatLe),
            (BinaryPrecedence::Compare, TokenKind::GreaterDot) => Some(BinaryOpSyntax::FloatGt),
            (BinaryPrecedence::Compare, TokenKind::GreaterEqualDot) => {
                Some(BinaryOpSyntax::FloatGe)
            }
            (BinaryPrecedence::Bitwise, TokenKind::BAnd) => Some(BinaryOpSyntax::BitAnd),
            (BinaryPrecedence::Bitwise, TokenKind::BOr) => Some(BinaryOpSyntax::BitOr),
            (BinaryPrecedence::Bitwise, TokenKind::BXor) => Some(BinaryOpSyntax::BitXor),
            (BinaryPrecedence::Bitwise, TokenKind::BShl) => Some(BinaryOpSyntax::BitShl),
            (BinaryPrecedence::Bitwise, TokenKind::BShr) => Some(BinaryOpSyntax::BitShr),
            (BinaryPrecedence::Bitwise, TokenKind::BRotL) => Some(BinaryOpSyntax::BitRotL),
            (BinaryPrecedence::Bitwise, TokenKind::BRotR) => Some(BinaryOpSyntax::BitRotR),
            (BinaryPrecedence::Add, TokenKind::Plus) => Some(BinaryOpSyntax::Add),
            (BinaryPrecedence::Add, TokenKind::Minus) => Some(BinaryOpSyntax::Sub),
            (BinaryPrecedence::Add, TokenKind::PlusDot) => Some(BinaryOpSyntax::FloatAdd),
            (BinaryPrecedence::Add, TokenKind::MinusDot) => Some(BinaryOpSyntax::FloatSub),
            (BinaryPrecedence::Add, TokenKind::PlusWrap) => Some(BinaryOpSyntax::AddWrap),
            (BinaryPrecedence::Add, TokenKind::MinusWrap) => Some(BinaryOpSyntax::SubWrap),
            (BinaryPrecedence::Mul, TokenKind::Star) => Some(BinaryOpSyntax::Mul),
            (BinaryPrecedence::Mul, TokenKind::Slash) => Some(BinaryOpSyntax::Div),
            (BinaryPrecedence::Mul, TokenKind::Percent) => Some(BinaryOpSyntax::Rem),
            (BinaryPrecedence::Mul, TokenKind::StarDot) => Some(BinaryOpSyntax::FloatMul),
            (BinaryPrecedence::Mul, TokenKind::SlashDot) => Some(BinaryOpSyntax::FloatDiv),
            (BinaryPrecedence::Mul, TokenKind::PercentDot) => Some(BinaryOpSyntax::FloatRem),
            (BinaryPrecedence::Mul, TokenKind::StarWrap) => Some(BinaryOpSyntax::MulWrap),
            _ => None,
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "type-form dispatch is exhaustive and keeps delimiter recovery explicit"
    )]
    fn parse_type(&mut self) -> TypeSyntax {
        let base = if self.at(&TokenKind::LBracket) {
            let start = self.current_span().start;
            self.bump();
            let fixed_len = match self.current_kind() {
                TokenKind::Int(value) => {
                    let len = u64::try_from(*value).unwrap_or_else(|_| {
                        self.error_here("fixed array length must be non-negative");
                        0
                    });
                    self.bump();
                    Some(len)
                }
                _ => None,
            };
            let many = if fixed_len.is_none() && matches!(self.current_kind(), TokenKind::Star) {
                self.bump();
                true
            } else {
                false
            };
            let zero_terminated = if fixed_len.is_none() && self.at(&TokenKind::Colon) {
                self.bump();
                if let TokenKind::Int(0) = self.current_kind() {
                    self.bump();
                    true
                } else {
                    self.error_here("expected `0` in zero-terminated slice type");
                    false
                }
            } else {
                false
            };
            self.expect(TokenKind::RBracket, "expected `]` in slice type");
            let allocator = if fixed_len.is_none() && self.at(&TokenKind::LParen) {
                self.bump();
                let allocator = self.parse_expr().map(Box::new);
                self.expect(TokenKind::RParen, "expected `)` after slice allocator");
                allocator
            } else {
                None
            };
            let mutable = if self.at(&TokenKind::Mut) {
                self.bump();
                true
            } else {
                false
            };
            let element = self.parse_type();
            let end = type_span(&element).end;
            if let Some(len) = fixed_len {
                TypeSyntax::FixedArray {
                    span: Span::new(start, end),
                    len,
                    element: Box::new(element),
                }
            } else if many {
                TypeSyntax::UnknownArray {
                    span: Span::new(start, end),
                    allocator,
                    zero_terminated,
                    mutable,
                    element: Box::new(element),
                }
            } else {
                TypeSyntax::Slice {
                    span: Span::new(start, end),
                    allocator,
                    zero_terminated,
                    mutable,
                    element: Box::new(element),
                }
            }
        } else if self.at(&TokenKind::Question) {
            let start = self.current_span().start;
            self.bump();
            let inner = self.parse_type();
            let end = type_span(&inner).end;
            TypeSyntax::Option {
                span: Span::new(start, end),
                inner: Box::new(inner),
            }
        } else if self.at(&TokenKind::Caret) {
            let start = self.current_span().start;
            self.bump();
            let mutable = if self.at(&TokenKind::Mut) {
                self.bump();
                true
            } else {
                false
            };
            let allocator = if self.at(&TokenKind::LParen) {
                self.bump();
                let allocator = self.parse_expr().map(Box::new);
                self.expect(TokenKind::RParen, "expected `)` after pointer allocator");
                allocator
            } else {
                None
            };
            let pointee = self.parse_type();
            let end = type_span(&pointee).end;
            TypeSyntax::Pointer {
                span: Span::new(start, end),
                allocator,
                mutable,
                pointee: Box::new(pointee),
            }
        } else if self.at(&TokenKind::Proc) {
            self.parse_proc_type()
        } else if matches!(self.current_kind(), TokenKind::Builtin) {
            let Some((name, builtin_span)) =
                self.expect_builtin_with_span("expected builtin type constructor")
            else {
                return self.invalid_type_at_current();
            };
            let kind = BuiltinKind::from_name(&name);
            let builtin = BuiltinExprSyntax {
                name,
                kind,
                span: builtin_span,
            };
            let start = builtin_span.start;
            self.expect(
                TokenKind::LParen,
                "expected `(` after builtin type constructor",
            );
            let mut args = Vec::new();
            self.skip_newlines();
            while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                if matches!(
                    builtin.kind,
                    BuiltinKind::Conforms | BuiltinKind::Atomic | BuiltinKind::Protocol
                ) && self.at_type_start()
                {
                    args.push(ExprSyntax::Type(self.parse_type()));
                } else if let Some(arg) = self.parse_expr() {
                    args.push(arg);
                } else {
                    break;
                }
                if self.at(&TokenKind::Comma) {
                    self.bump();
                    self.skip_newlines();
                } else {
                    break;
                }
            }
            let end = self.current_span().end;
            self.expect(
                TokenKind::RParen,
                "expected `)` after builtin type arguments",
            );
            TypeSyntax::BuiltinCall {
                builtin,
                args,
                span: Span::new(start, end),
            }
        } else {
            let Some((name, span)) = self.expect_ident_with_span("expected type name") else {
                return self.invalid_type_at_current();
            };
            let mut segments = vec![NameExprSyntax {
                name: name.clone(),
                span,
            }];
            while self.at(&TokenKind::Dot) && matches!(self.peek_kind_n(1), Some(TokenKind::Ident))
            {
                self.bump();
                let Some((segment, segment_span)) =
                    self.expect_ident_with_span("expected type member name after `.`")
                else {
                    break;
                };
                segments.push(NameExprSyntax {
                    name: segment,
                    span: segment_span,
                });
            }
            let callee_span = Span::new(
                segments
                    .first()
                    .map_or(span.start, |segment| segment.span.start),
                segments.last().map_or(span.end, |segment| segment.span.end),
            );
            if self.at(&TokenKind::LParen) {
                let start = callee_span.start;
                self.bump();
                let mut args = Vec::new();
                self.skip_newlines();
                while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                    let Some(arg) = self.parse_expr() else {
                        break;
                    };
                    args.push(arg);
                    if self.at(&TokenKind::Comma) {
                        self.bump();
                        self.skip_newlines();
                    } else {
                        break;
                    }
                }
                let end = self.current_span().end;
                self.expect(TokenKind::RParen, "expected `)` after type arguments");
                TypeSyntax::Call {
                    callee: segments,
                    callee_span,
                    args,
                    span: Span::new(start, end),
                }
            } else if segments.len() == 1 {
                TypeSyntax::Named { name, span }
            } else {
                TypeSyntax::Path {
                    segments,
                    span: callee_span,
                }
            }
        };

        if self.at(&TokenKind::Bang) {
            let start = type_span(&base).start;
            self.bump();
            let payload = self.parse_type();
            TypeSyntax::ErrorUnion {
                span: Span::new(start, type_span(&payload).end),
                error: Box::new(base),
                payload: Box::new(payload),
            }
        } else {
            base
        }
    }

    fn parse_proc_type(&mut self) -> TypeSyntax {
        let start = self.current_span().start;
        self.bump();
        self.expect(TokenKind::LParen, "expected `(` after `proc`");

        let mut params = Vec::new();
        let mut params_trailing_comma = false;
        let mut c_variadic = false;
        self.skip_newlines();
        while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
            if self.at(&TokenKind::DotDot) {
                let variadic_span = self.current_span();
                self.bump();
                c_variadic = true;
                if params.is_empty() {
                    self.diagnostics.push(Diagnostic::parse_error(
                        "C-variadic proc types require at least one fixed parameter",
                        Some(variadic_span),
                    ));
                }
                break;
            }
            let Some((param_name, param_name_span)) =
                self.expect_ident_with_span("expected parameter name")
            else {
                break;
            };
            self.expect(TokenKind::Colon, "expected `:` after parameter name");
            let mutable = if self.at(&TokenKind::Mut) {
                self.bump();
                true
            } else {
                false
            };
            let ty = self.parse_type();
            params.push(ParamSyntax {
                mutable,
                name: param_name,
                name_span: param_name_span,
                ty,
            });

            if self.at(&TokenKind::Comma) {
                self.bump();
                params_trailing_comma = true;
                self.skip_newlines();
            } else {
                break;
            }
        }
        self.expect(TokenKind::RParen, "expected `)` after parameters");

        let return_type = if self.at_type_start() {
            Some(Box::new(self.parse_type()))
        } else {
            None
        };
        let end = return_type
            .as_ref()
            .map_or_else(|| self.current_span().start, |ty| type_span(ty).end);
        TypeSyntax::Proc {
            span: Span::new(start, end),
            params,
            params_trailing_comma,
            c_variadic,
            return_type,
        }
    }

    fn invalid_type_at_current(&self) -> TypeSyntax {
        TypeSyntax::Invalid {
            span: self.current_span(),
        }
    }

    fn looks_like_binding(&self) -> bool {
        matches!(
            (self.current_kind(), self.peek_kind()),
            (
                TokenKind::Ident,
                Some(TokenKind::DoubleColon | TokenKind::ColonEqual | TokenKind::Colon)
            )
        )
    }

    fn looks_like_assignment(&self) -> bool {
        let mut idx = self.index;
        if !matches!(
            self.tokens.get(idx).map(|token| &token.kind),
            Some(TokenKind::Ident)
        ) {
            return false;
        }
        idx += 1;
        loop {
            match self.tokens.get(idx).map(|token| &token.kind) {
                Some(TokenKind::Caret) => idx += 1,
                Some(TokenKind::Dot) => {
                    idx += 1;
                    if !matches!(
                        self.tokens.get(idx).map(|token| &token.kind),
                        Some(TokenKind::Ident)
                    ) {
                        return false;
                    }
                    idx += 1;
                }
                Some(TokenKind::LBracket) => {
                    idx += 1;
                    let mut depth = 1usize;
                    while let Some(kind) = self.tokens.get(idx).map(|token| &token.kind) {
                        match kind {
                            TokenKind::LBracket => depth += 1,
                            TokenKind::RBracket => {
                                depth -= 1;
                                if depth == 0 {
                                    idx += 1;
                                    break;
                                }
                            }
                            TokenKind::Eof => return false,
                            _ => {}
                        }
                        idx += 1;
                    }
                    if depth != 0 {
                        return false;
                    }
                }
                _ => break,
            }
        }
        matches!(
            self.tokens.get(idx).map(|token| &token.kind),
            Some(TokenKind::Equal)
        )
    }

    fn at_type_start(&self) -> bool {
        matches!(
            self.current_kind(),
            TokenKind::Ident
                | TokenKind::Builtin
                | TokenKind::LBracket
                | TokenKind::Question
                | TokenKind::Caret
                | TokenKind::Proc
        )
    }

    fn skip_newlines(&mut self) {
        while self.at(&TokenKind::Newline) {
            self.bump();
        }
    }

    fn is_stmt_terminator(&self) -> bool {
        self.at(&TokenKind::Newline) || self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof)
    }

    fn expect_ident_with_span(&mut self, message: &str) -> Option<(String, Span)> {
        if self.current_kind() == &TokenKind::Ident {
            let name = self.current_name();
            let span = self.current_span();
            self.bump();
            Some((name, span))
        } else {
            self.error_here(message);
            None
        }
    }

    fn expect_builtin_with_span(&mut self, message: &str) -> Option<(String, Span)> {
        if self.current_kind() == &TokenKind::Builtin {
            let name = self.current_builtin_name();
            let span = self.current_span();
            self.bump();
            Some((name, span))
        } else {
            self.error_here(message);
            None
        }
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "parser call sites construct expected token values solely for this comparison"
    )]
    fn expect(&mut self, expected: TokenKind, message: &str) {
        if self.at(&expected) {
            self.bump();
        } else {
            self.error_here(message);
        }
    }

    fn at(&self, kind: &TokenKind) -> bool {
        self.current_kind().same_variant(kind)
    }

    fn current_kind(&self) -> &TokenKind {
        &self.tokens[self.index].kind
    }

    fn current_span(&self) -> Span {
        self.tokens[self.index].span
    }

    fn current_text(&self) -> &str {
        self.token_text(self.index)
    }

    fn current_builtin_text(&self) -> &str {
        let span = self.current_span();
        &self.source[span.start + 1..span.end]
    }

    fn current_builtin_name(&self) -> String {
        self.current_builtin_text().to_owned()
    }

    fn current_string_text(&self) -> &str {
        let span = self.current_span();
        &self.source[span.start + 1..span.end.saturating_sub(1)]
    }

    fn current_string(&mut self) -> String {
        let span = self.current_span();
        let text = self.current_string_text();
        if !text.as_bytes().contains(&b'\\') {
            return text.to_owned();
        }

        let mut decoded = String::with_capacity(text.len());
        let mut diagnostics = Vec::new();
        let mut chars = text.char_indices();
        while let Some((index, ch)) = chars.next() {
            if ch != '\\' {
                decoded.push(ch);
                continue;
            }

            let escape_start = span.start + 1 + index;
            let Some((_, escaped)) = chars.next() else {
                diagnostics.push(Diagnostic::parse_error(
                    "unterminated string escape",
                    Some(Span::new(escape_start, escape_start + 1)),
                ));
                break;
            };
            match escaped {
                '\\' => decoded.push('\\'),
                '"' => decoded.push('"'),
                'n' => decoded.push('\n'),
                'r' => decoded.push('\r'),
                't' => decoded.push('\t'),
                '0' => decoded.push('\0'),
                other => {
                    diagnostics.push(Diagnostic::parse_error(
                        format!("invalid string escape `\\{other}`"),
                        Some(Span::new(escape_start, escape_start + 1 + other.len_utf8())),
                    ));
                    decoded.push(other);
                }
            }
        }
        self.diagnostics.extend(diagnostics);
        decoded
    }

    fn current_name(&self) -> String {
        self.current_text().to_owned()
    }

    fn at_flags_keyword(&self) -> bool {
        self.at(&TokenKind::Ident)
            && self.current_text() == "flags"
            && self.peek_kind_n(1) == Some(&TokenKind::LParen)
    }

    fn token_text(&self, index: usize) -> &str {
        let span = self.tokens[index].span;
        &self.source[span.start..span.end]
    }

    fn peek_kind(&self) -> Option<&TokenKind> {
        self.tokens.get(self.index + 1).map(|token| &token.kind)
    }

    fn peek_kind_n(&self, offset: usize) -> Option<&TokenKind> {
        self.tokens
            .get(self.index + offset)
            .map(|token| &token.kind)
    }

    fn bump(&mut self) {
        if self.index < self.tokens.len().saturating_sub(1) {
            self.index += 1;
        }
    }

    fn error_here(&mut self, message: &str) {
        let span = self.tokens.get(self.index).map(|token| token.span);
        self.diagnostics
            .push(Diagnostic::parse_error(message, span));
    }

    fn synchronize_item(&mut self) {
        while !self.at(&TokenKind::Eof) {
            if matches!(self.current_kind(), TokenKind::Ident)
                && matches!(self.peek_kind(), Some(TokenKind::DoubleColon))
            {
                break;
            }
            self.bump();
        }
    }

    fn synchronize_stmt(&mut self) {
        while !self.is_stmt_terminator() {
            self.bump();
        }
    }

    fn synchronize_brace(&mut self) {
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            self.bump();
        }
    }
}

impl TokenKind {
    fn same_variant(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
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
        TypeSyntax::Invalid { span }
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

fn syntax_expr_span(expr: &ExprSyntax) -> Span {
    match expr {
        ExprSyntax::Int(_, span)
        | ExprSyntax::Float(_, span)
        | ExprSyntax::Bool(_, span)
        | ExprSyntax::String(_, span)
        | ExprSyntax::ArrayValue(_, span)
        | ExprSyntax::StructType(_, span)
        | ExprSyntax::StructValue(_, _, span)
        | ExprSyntax::FlagsValue(_, _, span)
        | ExprSyntax::AddressOf(_, span)
        | ExprSyntax::Deref(_, span)
        | ExprSyntax::TagValue(_, _, span)
        | ExprSyntax::Index(_, _, span)
        | ExprSyntax::SliceRange { span, .. }
        | ExprSyntax::Not(_, span)
        | ExprSyntax::Try(_, span)
        | ExprSyntax::OrElse(_, _, span)
        | ExprSyntax::Catch { span, .. }
        | ExprSyntax::Neg(_, span)
        | ExprSyntax::Binary(_, _, _, span) => *span,
        ExprSyntax::Type(ty) => type_span(ty),
        ExprSyntax::Name(name) | ExprSyntax::InferredMember(name) => name.span,
        ExprSyntax::Builtin(name) => name.span,
        ExprSyntax::Field(_, field) => field.span,
        ExprSyntax::Call(callee, args) => args
            .last()
            .map_or_else(|| syntax_expr_span(callee), syntax_expr_span),
    }
}

#[cfg(test)]
mod tests;
