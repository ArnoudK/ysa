//! Expression parsing with precedence climbing.

use crate::ast::{
    BinaryOpSyntax, BuiltinExprSyntax, BuiltinKind, ExprSyntax, LogicalOpSyntax, NameExprSyntax,
    OptionPatternBindingSyntax, StructValueFieldSyntax,
};
use crate::lexer::TokenKind;
use crate::{BinaryPrecedence, Parser, syntax_expr_span, type_span};
use ysa_diagnostics::Span;

impl Parser<'_> {
    /// Parses an expression. On a syntax error the result contains an
    /// `ExprSyntax::Invalid` node in place of the broken part, so the
    /// enclosing statement, binding or call is still built.
    pub(crate) fn parse_expr(&mut self) -> ExprSyntax {
        self.parse_or_expr(true)
    }

    pub(crate) fn parse_expr_without_tag_value(&mut self) -> ExprSyntax {
        self.parse_or_expr(false)
    }

    fn parse_or_expr(&mut self, allow_tag_value: bool) -> ExprSyntax {
        self.parse_logical_expr(
            allow_tag_value,
            (LogicalOpSyntax::Or, TokenKind::Or),
            Self::parse_and_expr,
        )
    }

    fn parse_and_expr(&mut self, allow_tag_value: bool) -> ExprSyntax {
        self.parse_logical_expr(
            allow_tag_value,
            (LogicalOpSyntax::And, TokenKind::And),
            Self::parse_compare_expr,
        )
    }

    /// Parses a left-associative chain of one logical operator. `or` chains are
    /// built from `and` chains, which are built from comparisons. A newline may
    /// follow the operator so long conditions can continue on the next line.
    fn parse_logical_expr(
        &mut self,
        allow_tag_value: bool,
        (op, token): (LogicalOpSyntax, TokenKind),
        parse_operand: fn(&mut Self, bool) -> ExprSyntax,
    ) -> ExprSyntax {
        let mut expr = parse_operand(self, allow_tag_value);
        while self.at(&token) {
            self.bump();
            self.skip_newlines();
            let rhs = parse_operand(self, allow_tag_value);
            let span = Span::new(syntax_expr_span(&expr).start, syntax_expr_span(&rhs).end);
            expr = ExprSyntax::Logical(Box::new(expr), op, Box::new(rhs), span);
        }
        expr
    }

    pub(crate) fn parse_expr_before_block(&mut self) -> ExprSyntax {
        let checkpoint = self.checkpoint();
        let expr = self.parse_expr();
        if self.at(&TokenKind::LBrace) {
            return expr;
        }
        self.rewind(checkpoint);
        self.parse_expr_without_tag_value()
    }

    pub(crate) fn parse_compare_expr(&mut self, allow_tag_value: bool) -> ExprSyntax {
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_bitwise_expr,
            BinaryPrecedence::Compare,
            true,
        )
    }

    pub(crate) fn parse_bitwise_expr(&mut self, allow_tag_value: bool) -> ExprSyntax {
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_add_expr,
            BinaryPrecedence::Bitwise,
            false,
        )
    }

    pub(crate) fn parse_add_expr(&mut self, allow_tag_value: bool) -> ExprSyntax {
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_mul_expr,
            BinaryPrecedence::Add,
            false,
        )
    }

    pub(crate) fn parse_mul_expr(&mut self, allow_tag_value: bool) -> ExprSyntax {
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_unary_expr,
            BinaryPrecedence::Mul,
            false,
        )
    }

    pub(crate) fn parse_binary_expr(
        &mut self,
        allow_tag_value: bool,
        parse_operand: fn(&mut Self, bool) -> ExprSyntax,
        precedence: BinaryPrecedence,
        whole_expr_span: bool,
    ) -> ExprSyntax {
        let mut expr = parse_operand(self, allow_tag_value);
        while let Some(op) = self.current_binary_op(precedence) {
            let operator_span = self.current_span();
            self.bump();
            let rhs = parse_operand(self, allow_tag_value);
            let span = if whole_expr_span {
                Span::new(syntax_expr_span(&expr).start, syntax_expr_span(&rhs).end)
            } else {
                operator_span
            };
            expr = ExprSyntax::Binary(Box::new(expr), op, Box::new(rhs), span);
        }
        expr
    }

    pub(crate) fn parse_unary_expr(&mut self, allow_tag_value: bool) -> ExprSyntax {
        if !self.enter_nesting() {
            let span = self.current_span();
            return self.invalid_expr(span);
        }
        let result = self.parse_unary_expr_inner(allow_tag_value);
        self.nesting_depth -= 1;
        result
    }

    fn parse_unary_expr_inner(&mut self, allow_tag_value: bool) -> ExprSyntax {
        let prefix: Option<fn(Box<ExprSyntax>, Span) -> ExprSyntax> = match self.current_kind() {
            TokenKind::Not => Some(ExprSyntax::Not),
            TokenKind::Minus => Some(ExprSyntax::Neg),
            TokenKind::Caret => Some(ExprSyntax::AddressOf),
            TokenKind::Try => Some(ExprSyntax::Try),
            _ => None,
        };
        if let Some(prefix) = prefix {
            let address_of = self.at(&TokenKind::Caret);
            let span = self.current_span();
            self.bump();
            let expr = self.parse_unary_expr(allow_tag_value);
            // `^place` spans the whole place, so diagnostics about the
            // resulting pointer underline what it points at. The other
            // prefixes keep the operator's span: traps and propagation
            // report at the `-`, `not`, or `try` itself.
            let span = if address_of {
                Span::new(span.start, crate::syntax_expr_span(&expr).end)
            } else {
                span
            };
            return prefix(Box::new(expr), span);
        }

        if matches!(
            self.current_kind(),
            TokenKind::Ident | TokenKind::Builtin | TokenKind::LBracket
        ) && self.looks_like_typed_value()
            && let Some(expr) = self.try_parse_struct_value_expr()
        {
            return expr;
        }

        match self.parse_primary_expr() {
            Some(invalid @ ExprSyntax::Invalid(_)) => invalid,
            Some(expr) => self.parse_postfix_exprs(expr, allow_tag_value),
            None => self.invalid_expr_from(self.current_span().start),
        }
    }

    /// Parses a primary expression. Returns an `Invalid` node after reporting
    /// an error, and `None` only when an error was reported without consuming
    /// any token (the caller builds the empty-span error node).
    fn parse_primary_expr(&mut self) -> Option<ExprSyntax> {
        let span = self.current_span();
        let expr = match self.current_kind() {
            TokenKind::Invalid => {
                // The lexer already reported this token.
                self.bump();
                return Some(self.invalid_expr(span));
            }
            TokenKind::Int(value) => ExprSyntax::Int(*value, span),
            TokenKind::Float(bits) => ExprSyntax::Float(*bits, span),
            TokenKind::True => ExprSyntax::Bool(true, span),
            TokenKind::False => ExprSyntax::Bool(false, span),
            TokenKind::String => ExprSyntax::String(self.current_string(), span),
            TokenKind::Ident => ExprSyntax::Name(NameExprSyntax {
                name: self.current_name(),
                span,
            }),
            TokenKind::Builtin => {
                let name = self.current_builtin_name();
                let Some(kind) = BuiltinKind::from_name(&name) else {
                    self.report_unknown_builtin(&name, span);
                    self.bump();
                    return Some(self.invalid_expr(span));
                };
                ExprSyntax::Builtin(BuiltinExprSyntax { name, kind, span })
            }
            TokenKind::LBracket => return Some(self.parse_array_value()),
            TokenKind::LParen => return Some(self.parse_group()),
            TokenKind::Dot => {
                self.bump();
                let Some((name, end_span)) =
                    self.expect_ident_with_span("expected member name after leading `.`")
                else {
                    return Some(self.invalid_expr_from(span.start));
                };
                return Some(ExprSyntax::InferredMember(NameExprSyntax {
                    name,
                    span: Span::new(span.start, end_span.end),
                }));
            }
            TokenKind::Struct => {
                self.bump();
                self.expect(TokenKind::LBrace, "expected `{` after `struct`");
                let members = self.parse_struct_members();
                let end = self.current_span().end;
                self.expect(
                    TokenKind::RBrace,
                    "expected `}` after anonymous struct members",
                );
                return Some(ExprSyntax::StructType(members, Span::new(span.start, end)));
            }
            TokenKind::Proc => return Some(ExprSyntax::Type(self.parse_type())),
            _ => {
                self.error_here("expected expression");
                if self.at_expr_recovery_boundary() {
                    return None;
                }
                // Take the stray token into the error node so the operator
                // chain around it does not report it a second time.
                self.bump();
                return Some(self.invalid_expr(span));
            }
        };
        self.bump();
        Some(expr)
    }

    /// Parses a grouping `(expr)`. Newlines may follow `(` and precede `)`.
    fn parse_group(&mut self) -> ExprSyntax {
        let start = self.current_span().start;
        self.bump();
        self.skip_newlines();
        let inner = self.parse_expr();
        let before_newlines = self.checkpoint();
        self.skip_newlines();
        if !self.at(&TokenKind::RParen) {
            // Leave the line break in place so the next statement still parses.
            self.rewind(before_newlines);
            if !matches!(inner, ExprSyntax::Invalid(_)) {
                self.error_here("expected `)` to close the parenthesized expression");
            }
            return self.invalid_expr_from(start);
        }
        let end = self.current_span().end;
        self.bump();
        ExprSyntax::Group(Box::new(inner), Span::new(start, end))
    }

    fn parse_array_value(&mut self) -> ExprSyntax {
        let start = self.current_span().start;
        self.bump();
        self.skip_newlines();
        let mut values = Vec::new();
        while !self.at(&TokenKind::RBracket) && !self.at(&TokenKind::Eof) {
            values.push(self.parse_expr());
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

    fn parse_postfix_exprs(&mut self, mut expr: ExprSyntax, allow_tag_value: bool) -> ExprSyntax {
        loop {
            expr = match self.current_kind() {
                TokenKind::Caret => {
                    let span = self.current_span();
                    self.bump();
                    ExprSyntax::Deref(Box::new(expr), span)
                }
                TokenKind::Dot => {
                    let start = syntax_expr_span(&expr).start;
                    self.bump();
                    let Some((field, span)) =
                        self.expect_ident_with_span("expected field name after `.`")
                    else {
                        return self.invalid_expr_from(start);
                    };
                    ExprSyntax::Field(Box::new(expr), NameExprSyntax { name: field, span })
                }
                TokenKind::LBracket => self.parse_index_expr(expr),
                TokenKind::LBrace if allow_tag_value && matches!(expr, ExprSyntax::Field(_, _)) => {
                    let start = syntax_expr_span(&expr).start;
                    self.bump();
                    let value = if self.at(&TokenKind::RBrace) {
                        None
                    } else {
                        Some(Box::new(self.parse_expr()))
                    };
                    let end = self.current_span().end;
                    self.expect(TokenKind::RBrace, "expected `}` after tag payload");
                    ExprSyntax::TagValue(Box::new(expr), value, Span::new(start, end))
                }
                TokenKind::LParen => self.parse_call_expr(expr),
                TokenKind::Catch => match self.parse_catch_expr(expr) {
                    Ok(expr) => expr,
                    Err(start) => return self.invalid_expr_from(start),
                },
                TokenKind::Orelse => {
                    let start = syntax_expr_span(&expr).start;
                    self.bump();
                    let fallback = self.parse_or_expr(allow_tag_value);
                    let end = syntax_expr_span(&fallback).end;
                    ExprSyntax::OrElse(Box::new(expr), Box::new(fallback), Span::new(start, end))
                }
                _ => return expr,
            };
        }
    }

    fn parse_index_expr(&mut self, base: ExprSyntax) -> ExprSyntax {
        let start = syntax_expr_span(&base).start;
        self.bump();
        let index = self.parse_expr();
        if self.at(&TokenKind::DotDot) {
            self.bump();
            let range_end = if self.at(&TokenKind::RBracket) {
                None
            } else {
                Some(Box::new(self.parse_expr()))
            };
            let end = self.current_span().end;
            self.expect(TokenKind::RBracket, "expected `]` after slice range");
            ExprSyntax::SliceRange {
                base: Box::new(base),
                start: Box::new(index),
                end: range_end,
                span: Span::new(start, end),
            }
        } else {
            let end = self.current_span().end;
            self.expect(TokenKind::RBracket, "expected `]` after index expression");
            ExprSyntax::Index(Box::new(base), Box::new(index), Span::new(start, end))
        }
    }

    fn parse_call_expr(&mut self, callee: ExprSyntax) -> ExprSyntax {
        self.bump();
        let mut args = Vec::new();
        self.skip_newlines();
        while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
            if matches!(&callee, ExprSyntax::Builtin(builtin) if builtin.kind.argument_is_type(args.len()))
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
        self.expect(TokenKind::RParen, "expected `)` after call arguments");
        let span = Span::new(syntax_expr_span(&callee).start, self.previous_span_end());
        ExprSyntax::Call(Box::new(callee), args, span)
    }

    /// Parses `expr catch |binding| { ... }`. On a malformed capture it returns
    /// the start offset of the whole expression after reporting the error.
    fn parse_catch_expr(&mut self, expr: ExprSyntax) -> Result<ExprSyntax, usize> {
        let keyword_span = self.current_span();
        let start = syntax_expr_span(&expr).start;
        self.bump();
        let binding = if self.at(&TokenKind::Pipe) {
            self.bump();
            let binding = match self.current_kind() {
                TokenKind::Ident if self.current_text() == "_" => {
                    OptionPatternBindingSyntax::Wildcard(self.current_span())
                }
                TokenKind::Ident => {
                    OptionPatternBindingSyntax::Name(self.current_name(), self.current_span())
                }
                _ => {
                    self.error_here("expected `_` or a binding name in `catch` capture");
                    return Err(start);
                }
            };
            self.bump();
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
        let end = self.previous_span_end();
        Ok(ExprSyntax::Catch {
            keyword_span,
            expr: Box::new(expr),
            binding,
            block,
            span: Span::new(start, end),
        })
    }

    fn looks_like_typed_value(&self) -> bool {
        let mut delimiters = Vec::new();
        for (offset, token) in self.tokens[self.index..].iter().enumerate() {
            match token.kind {
                TokenKind::LParen => delimiters.push(TokenKind::RParen),
                TokenKind::LBracket => delimiters.push(TokenKind::RBracket),
                TokenKind::LBrace if !delimiters.is_empty() => delimiters.push(TokenKind::RBrace),
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    if delimiters.pop().as_ref() != Some(&token.kind) {
                        return false;
                    }
                }
                _ if !delimiters.is_empty() => {}
                TokenKind::Dot if self.peek_kind_n(offset + 1) == Some(&TokenKind::LBrace) => {
                    return true;
                }
                TokenKind::Ident
                | TokenKind::Builtin
                | TokenKind::Dot
                | TokenKind::Question
                | TokenKind::Caret
                | TokenKind::Mut
                | TokenKind::Bang => {}
                _ => return false,
            }
        }
        false
    }

    pub(crate) fn try_parse_struct_value_expr(&mut self) -> Option<ExprSyntax> {
        let checkpoint = self.checkpoint();
        let ty = self.parse_type();
        if self.has_errors_since(checkpoint)
            || !self.at(&TokenKind::Dot)
            || self.peek_kind_n(1) != Some(&TokenKind::LBrace)
        {
            self.rewind(checkpoint);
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
                let value = self.parse_expr();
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

    pub(crate) fn current_binary_op(&self, precedence: BinaryPrecedence) -> Option<BinaryOpSyntax> {
        match (precedence, self.current_kind()) {
            (BinaryPrecedence::Compare, TokenKind::EqualEqual) => Some(BinaryOpSyntax::Eq),
            (BinaryPrecedence::Compare, TokenKind::BangEqual) => Some(BinaryOpSyntax::Ne),
            (BinaryPrecedence::Compare, TokenKind::BangEqualDot) => Some(BinaryOpSyntax::FloatNe),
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
            (BinaryPrecedence::Add, TokenKind::PlusSat) => Some(BinaryOpSyntax::AddSat),
            (BinaryPrecedence::Add, TokenKind::MinusWrap) => Some(BinaryOpSyntax::SubWrap),
            (BinaryPrecedence::Add, TokenKind::MinusSat) => Some(BinaryOpSyntax::SubSat),
            (BinaryPrecedence::Mul, TokenKind::Star) => Some(BinaryOpSyntax::Mul),
            (BinaryPrecedence::Mul, TokenKind::Slash) => Some(BinaryOpSyntax::Div),
            (BinaryPrecedence::Mul, TokenKind::Percent) => Some(BinaryOpSyntax::Rem),
            (BinaryPrecedence::Mul, TokenKind::StarDot) => Some(BinaryOpSyntax::FloatMul),
            (BinaryPrecedence::Mul, TokenKind::SlashDot) => Some(BinaryOpSyntax::FloatDiv),
            (BinaryPrecedence::Mul, TokenKind::PercentDot) => Some(BinaryOpSyntax::FloatRem),
            (BinaryPrecedence::Mul, TokenKind::StarWrap) => Some(BinaryOpSyntax::MulWrap),
            (BinaryPrecedence::Mul, TokenKind::StarSat) => Some(BinaryOpSyntax::MulSat),
            _ => None,
        }
    }
}
