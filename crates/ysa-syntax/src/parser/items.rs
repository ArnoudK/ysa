//! Item and aggregate declaration parsing.

use crate::ast::{
    BlockSyntax, ConstSyntax, DirectiveSyntax, ErrorSyntax, FieldSyntax, FlagsSyntax, ItemSyntax,
    NameExprSyntax, OpaqueSyntax, ParamSyntax, ProcSyntax, ProtocolSyntax, StructMemberSyntax,
    StructSyntax, TagSyntax, TestSyntax, UnionSyntax,
};
use crate::lexer::TokenKind;
use crate::{Parser, with_visibility};
use ysa_diagnostics::Span;

impl Parser<'_> {
    pub(crate) fn parse_item(&mut self) -> Option<ItemSyntax> {
        let public_span = if self.at(&TokenKind::Pub) {
            let span = self.current_span();
            self.bump();
            Some(span)
        } else {
            None
        };
        if self.at(&TokenKind::Test) {
            if public_span.is_some() {
                self.error_here("`test` bodies cannot be exported");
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
        if self.at(&TokenKind::Comptime) {
            self.error_here(
                "`comptime` is not allowed before the item name; declare a comptime-only procedure as `name :: comptime proc(...)`",
            );
            return None;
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
            TokenKind::Union if !comptime => {
                Some(ItemSyntax::Union(self.parse_union(name, name_span)))
            }
            TokenKind::Struct
            | TokenKind::Tag
            | TokenKind::Error
            | TokenKind::Protocol
            | TokenKind::Opaque
            | TokenKind::Union => {
                self.error_here("`comptime` is only allowed before `proc`");
                None
            }
            TokenKind::Proc => Some(ItemSyntax::Proc(self.parse_proc(name, name_span, comptime))),
            _ if !comptime => Some(ItemSyntax::Const(self.parse_const(name, name_span)?)),
            _ => {
                self.error_here(
                    "expected `struct`, `tag`, `union`, `flags`, `error`, `protocol`, `opaque`, `proc`, or a comptime value after `::`",
                );
                None
            }
        }?;
        Some(with_visibility(item, public_span))
    }

    pub(crate) fn parse_test(&mut self) -> Option<TestSyntax> {
        let start = self.current_span().start;
        self.bump();
        if !self.at(&TokenKind::String) {
            self.error_here("expected a string display name after `test`");
            return None;
        }
        let name_span = self.current_span();
        let display_name = self.current_string();
        self.bump();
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

    pub(crate) fn parse_const(&mut self, name: String, name_span: Span) -> Option<ConstSyntax> {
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
    pub(crate) fn parse_struct(&mut self, name: String, name_span: Span) -> StructSyntax {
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
            if self.at(&TokenKind::Comptime) {
                self.error_here(
                    "`comptime` is not allowed before the member name; declare a comptime-only procedure as `name :: comptime proc(...)`",
                );
                self.synchronize_brace();
                break;
            }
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

    pub(crate) fn parse_tag(&mut self, name: String, name_span: Span) -> TagSyntax {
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

    pub(crate) fn parse_union(&mut self, name: String, name_span: Span) -> UnionSyntax {
        self.bump();
        self.expect(TokenKind::LBrace, "expected `{` after `union`");
        self.skip_newlines();

        let mut fields = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            if self.at(&TokenKind::Pub) {
                self.error_here("`pub` cannot export a union member");
                self.bump();
            }
            let Some((field_name, field_name_span)) =
                self.expect_ident_with_span("expected union member name")
            else {
                self.synchronize_brace();
                break;
            };
            self.expect(TokenKind::Colon, "expected `:` after union member name");
            let ty = self.parse_type();
            fields.push(FieldSyntax {
                name: field_name,
                name_span: field_name_span,
                mutable: false,
                ty,
            });
            if self.at(&TokenKind::Comma) {
                self.bump();
            }
            self.skip_newlines();
        }

        self.expect(TokenKind::RBrace, "expected `}` after union body");
        UnionSyntax {
            name,
            name_span,
            note: None,
            fields,
        }
    }

    pub(crate) fn parse_flags(&mut self, name: String, name_span: Span) -> FlagsSyntax {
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

    pub(crate) fn parse_error(&mut self, name: String, name_span: Span) -> ErrorSyntax {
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

    pub(crate) fn parse_protocol(&mut self, name: String, name_span: Span) -> ProtocolSyntax {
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

    pub(crate) fn parse_proc(
        &mut self,
        name: String,
        name_span: Span,
        comptime: bool,
    ) -> ProcSyntax {
        let mut proc = self.parse_proc_signature(name, name_span, comptime);
        let body_start = self.current_span().start;
        proc.body = self.parse_block();
        proc.body_span = Some(Span::new(body_start, self.previous_span_end()));
        proc
    }

    /// Parses `(name: [mut] Type, ...)` for proc declarations and proc types.
    ///
    /// The trailing-comma flag is set only when a comma directly precedes `)`
    /// (newlines allowed), so the formatter keeps `proc(a: T, b: U)` on one line.
    pub(crate) fn parse_param_list(&mut self) -> (Vec<ParamSyntax>, bool) {
        self.expect(TokenKind::LParen, "expected `(` after `proc`");

        let mut params = Vec::new();
        let mut params_trailing_comma = false;
        self.skip_newlines();
        while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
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
                self.skip_newlines();
                params_trailing_comma = self.at(&TokenKind::RParen);
            } else {
                break;
            }
        }
        self.expect(TokenKind::RParen, "expected `)` after parameters");
        (params, params_trailing_comma)
    }

    pub(crate) fn parse_proc_signature(
        &mut self,
        name: String,
        name_span: Span,
        comptime: bool,
    ) -> ProcSyntax {
        self.bump();
        let (params, params_trailing_comma) = self.parse_param_list();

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
            body_span: None,
            body: BlockSyntax {
                statements: Vec::new(),
            },
        }
    }
}
