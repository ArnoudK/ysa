//! Item and aggregate declaration parsing.

use crate::ast::{
    BlockSyntax, ConstSyntax, DirectiveSyntax, ErrorSyntax, FieldSyntax, FlagsSyntax, ItemSyntax,
    NameExprSyntax, OpaqueSyntax, ParamSyntax, ProcSyntax, ProtocolSyntax, StructMemberSyntax,
    StructSyntax, TagSyntax, TestSyntax, TypeSyntax, UnionSyntax,
};
use crate::lexer::TokenKind;
use crate::{ExprSyntax, Parser, with_visibility};
use ysa_diagnostics::{Diagnostic, Span};

impl Parser<'_> {
    pub(crate) fn parse_item(&mut self) -> Option<ItemSyntax> {
        if !self.enter_nesting() {
            return None;
        }
        let result = self.parse_item_inner();
        self.nesting_depth -= 1;
        result
    }

    fn parse_item_inner(&mut self) -> Option<ItemSyntax> {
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
            return self.parse_directive_item(public_span);
        }
        if self.at(&TokenKind::Comptime) {
            self.error_here(
                "`comptime` is not allowed before the item name; declare a comptime-only procedure as `name :: comptime proc(...)`",
            );
            return None;
        }
        let (name, name_span) = self.expect_ident_with_span("expected item name")?;
        if self.at(&TokenKind::Colon) {
            return self
                .parse_typed_const(name, name_span)
                .map(|item| with_visibility(ItemSyntax::Const(item), public_span));
        }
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
            _ if !comptime => Some(ItemSyntax::Const(self.parse_const(name, name_span))),
            _ => {
                self.error_here(
                    "expected `struct`, `tag`, `union`, `flags`, `error`, `protocol`, `opaque`, `proc`, or a comptime value after `::`",
                );
                None
            }
        }?;
        Some(with_visibility(item, public_span))
    }

    /// Parses a top-level builtin call, which must be a directive.
    fn parse_directive_item(&mut self, public_span: Option<Span>) -> Option<ItemSyntax> {
        if public_span.is_some() {
            self.error_here("`pub` can only export a named declaration");
            return None;
        }
        let expr = self.parse_expr();
        let directive = matches!(
            &expr,
            ExprSyntax::Call(callee, _, _)
                if matches!(callee.as_ref(), ExprSyntax::Builtin(builtin) if builtin.kind.is_directive())
        );
        if !directive && !matches!(expr, ExprSyntax::Invalid(_)) {
            self.diagnostics.push(Diagnostic::parse_error(
                "only `@export`, `@globalAsm`, and `@link` calls can appear at the top level of a module",
                Some(crate::syntax_expr_span(&expr)),
            ));
        }
        Some(ItemSyntax::Directive(DirectiveSyntax { expr }))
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
        let body = self.parse_block();
        Some(TestSyntax {
            display_name,
            name_span,
            span: Span::new(start, body.span.end),
            body,
        })
    }

    pub(crate) fn parse_const(&mut self, name: String, name_span: Span) -> ConstSyntax {
        let value = self.parse_expr();
        ConstSyntax {
            name,
            name_span,
            note: None,
            ty: None,
            value,
        }
    }

    /// Parses `name : T : value` after the name. Module declarations are never
    /// reassignable, so `name : T = value` is a located error.
    fn parse_typed_const(&mut self, name: String, name_span: Span) -> Option<ConstSyntax> {
        self.bump();
        let ty = self.parse_type();
        if self.at(&TokenKind::Equal) {
            self.error_here(&format!(
                "module declarations cannot be reassigned; write `{name} : T : value` for a typed constant"
            ));
            return None;
        }
        self.expect(
            TokenKind::Colon,
            "expected `:` before the value of a typed constant",
        );
        let value = self.parse_expr();
        Some(ConstSyntax {
            name,
            name_span,
            note: None,
            ty: Some(ty),
            value,
        })
    }

    pub(crate) fn parse_struct(&mut self, name: String, name_span: Span) -> StructSyntax {
        self.bump();
        self.expect(TokenKind::LBrace, "expected `{` after `struct`");
        let members = self.parse_struct_members();
        self.expect(TokenKind::RBrace, "expected `}` after struct body");
        StructSyntax {
            name,
            name_span,
            note: None,
            members,
        }
    }

    pub(crate) fn parse_struct_members(&mut self) -> Vec<StructMemberSyntax> {
        let mut members = Vec::new();
        self.skip_newlines();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let checkpoint = self.checkpoint();
            if let Some(member) = self.parse_struct_member() {
                members.push(member);
                self.skip_rest_after_kept_error(checkpoint, Self::synchronize_member);
            } else {
                self.synchronize_member(checkpoint.index);
            }
            self.skip_newlines();
        }
        members
    }

    fn parse_struct_member(&mut self) -> Option<StructMemberSyntax> {
        let public = self.at(&TokenKind::Pub);
        let offset = usize::from(public);
        if self.peek_kind_n(offset) == Some(&TokenKind::Ident)
            && self.peek_kind_n(offset + 1) == Some(&TokenKind::Colon)
        {
            if public {
                self.error_here("`pub` can only export a nested declaration, not a field");
                self.bump();
            }
            let (name, name_span) = self.expect_ident_with_span("expected field name")?;
            self.bump();
            if self.at(&TokenKind::Mut) {
                self.error_here("fields are always mutable; remove `mut`");
                self.bump();
            }
            let ty = self.parse_type();
            if self.at(&TokenKind::Comma) {
                self.bump();
            }
            return Some(StructMemberSyntax::Field(FieldSyntax {
                name,
                name_span,
                mutable: true,
                ty,
            }));
        }
        if self.peek_kind_n(offset) == Some(&TokenKind::Ident) {
            return self.parse_item().map(StructMemberSyntax::Item);
        }
        self.error_here("expected field or nested declaration");
        None
    }

    pub(crate) fn parse_tag(&mut self, name: String, name_span: Span) -> TagSyntax {
        self.bump();
        let repr = if self.at(&TokenKind::LParen) {
            self.bump();
            let repr = self.parse_type();
            self.expect(TokenKind::RParen, "expected `)` after tag representation");
            Some(repr)
        } else {
            None
        };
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
            // A variant without `: T` carries no payload, like `: void`.
            let ty = if self.at(&TokenKind::Colon) {
                self.bump();
                self.parse_type()
            } else if matches!(
                self.current_kind(),
                TokenKind::Comma | TokenKind::Newline | TokenKind::RBrace
            ) {
                TypeSyntax::Named {
                    name: "void".to_string(),
                    span: Span::new(variant_name_span.end, variant_name_span.end),
                }
            } else {
                self.error_here("expected `,`, `:` and a payload type, or `}` after variant name");
                self.synchronize_brace();
                break;
            };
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
            repr,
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
        proc.body = self.parse_block();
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
            body: BlockSyntax {
                statements: Vec::new(),
                span: Span::new(self.previous_span_end(), self.previous_span_end()),
            },
        }
    }
}
