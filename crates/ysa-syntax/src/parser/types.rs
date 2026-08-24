//! Type-syntax parsing.

use crate::ast::{
    BuiltinExprSyntax, BuiltinKind, ExprSyntax, NameExprSyntax, ParamSyntax, TypeSyntax,
};
use crate::lexer::TokenKind;
use crate::{Parser, type_span};
use ysa_diagnostics::{Diagnostic, Span};

impl Parser<'_> {
    #[expect(
        clippy::too_many_lines,
        reason = "type-form dispatch is exhaustive and keeps delimiter recovery explicit"
    )]
    pub(crate) fn parse_type(&mut self) -> TypeSyntax {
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

    pub(crate) fn parse_proc_type(&mut self) -> TypeSyntax {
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

    pub(crate) fn invalid_type_at_current(&self) -> TypeSyntax {
        TypeSyntax::Invalid {
            span: self.current_span(),
        }
    }
}
