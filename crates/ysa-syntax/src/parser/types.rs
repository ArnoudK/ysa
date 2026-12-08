//! Type-syntax parsing.

use crate::ast::{BuiltinExprSyntax, BuiltinKind, ExprSyntax, NameExprSyntax, TypeSyntax};
use crate::lexer::TokenKind;
use crate::{Parser, type_span};
use ysa_diagnostics::Span;

impl Parser<'_> {
    pub(crate) fn parse_type(&mut self) -> TypeSyntax {
        if !self.enter_nesting() {
            return self.invalid_type_at_current();
        }
        let result = self.parse_type_inner();
        self.nesting_depth -= 1;
        result
    }

    #[expect(
        clippy::too_many_lines,
        reason = "type-form dispatch is exhaustive and keeps delimiter recovery explicit"
    )]
    fn parse_type_inner(&mut self) -> TypeSyntax {
        let base = if self.at(&TokenKind::Invalid) {
            // The lexer already reported this token.
            let invalid = self.invalid_type_at_current();
            self.error_nodes += 1;
            self.bump();
            return invalid;
        } else if self.at(&TokenKind::LBracket) {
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
                TokenKind::Ident if self.peek_kind_n(1) == Some(&TokenKind::RBracket) => {
                    self.error_here(
                        "a fixed array length must be an integer literal; \
                         named constants are not supported as lengths yet",
                    );
                    self.bump();
                    Some(0)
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
                    zero_terminated,
                    mutable,
                    element: Box::new(element),
                }
            } else {
                TypeSyntax::Slice {
                    span: Span::new(start, end),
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
            let pointee = self.parse_type();
            let end = type_span(&pointee).end;
            TypeSyntax::Pointer {
                span: Span::new(start, end),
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
            if kind.is_none() {
                self.report_unknown_builtin(&name, builtin_span);
            }
            let start = builtin_span.start;
            self.expect(
                TokenKind::LParen,
                "expected `(` after builtin type constructor",
            );
            let mut args = Vec::new();
            self.skip_newlines();
            while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                if kind.as_ref().is_some_and(|kind| {
                    kind.argument_is_type(args.len()) || *kind == BuiltinKind::Protocol
                }) && self.at_type_start()
                {
                    args.push(ExprSyntax::Type(self.parse_type()));
                } else {
                    args.push(self.parse_expr());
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
            let span = Span::new(start, end);
            let Some(kind) = kind else {
                return TypeSyntax::Invalid { span };
            };
            TypeSyntax::BuiltinCall {
                builtin: BuiltinExprSyntax {
                    name,
                    kind,
                    span: builtin_span,
                },
                args,
                span,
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
                    args.push(self.parse_expr());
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
        let (params, params_trailing_comma) = self.parse_param_list();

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
            return_type,
        }
    }

    pub(crate) fn invalid_type_at_current(&self) -> TypeSyntax {
        TypeSyntax::Invalid {
            span: self.current_span(),
        }
    }
}
