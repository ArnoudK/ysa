//! Expression parsing with precedence climbing.

use crate::ast::{
    BinaryOpSyntax, BuiltinExprSyntax, BuiltinKind, ErrorSyntax, ExprSyntax, FieldSyntax,
    ItemSyntax, LogicalOpSyntax, NameExprSyntax, OpaqueSyntax, OptionPatternBindingSyntax,
    StructMemberSyntax, StructValueFieldSyntax,
};
use crate::lexer::TokenKind;
use crate::{BinaryPrecedence, Parser, syntax_expr_span, type_span};
use ysa_diagnostics::Span;

impl Parser<'_> {
    pub(crate) fn parse_expr(&mut self) -> Option<ExprSyntax> {
        self.parse_or_expr(true)
    }

    pub(crate) fn parse_expr_without_tag_value(&mut self) -> Option<ExprSyntax> {
        self.parse_or_expr(false)
    }

    fn parse_or_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        self.parse_logical_expr(
            allow_tag_value,
            (LogicalOpSyntax::Or, TokenKind::Or),
            Self::parse_and_expr,
        )
    }

    fn parse_and_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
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
        parse_operand: fn(&mut Self, bool) -> Option<ExprSyntax>,
    ) -> Option<ExprSyntax> {
        let mut expr = parse_operand(self, allow_tag_value)?;
        while self.at(&token) {
            self.bump();
            self.skip_newlines();
            let rhs = parse_operand(self, allow_tag_value)?;
            let span = Span::new(syntax_expr_span(&expr).start, syntax_expr_span(&rhs).end);
            expr = ExprSyntax::Logical(Box::new(expr), op, Box::new(rhs), span);
        }
        Some(expr)
    }

    pub(crate) fn parse_expr_before_block(&mut self) -> Option<ExprSyntax> {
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

    pub(crate) fn parse_compare_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_bitwise_expr,
            BinaryPrecedence::Compare,
            true,
        )
    }

    pub(crate) fn parse_bitwise_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_add_expr,
            BinaryPrecedence::Bitwise,
            false,
        )
    }

    pub(crate) fn parse_add_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
        self.parse_binary_expr(
            allow_tag_value,
            Self::parse_mul_expr,
            BinaryPrecedence::Add,
            false,
        )
    }

    pub(crate) fn parse_mul_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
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
    pub(crate) fn parse_unary_expr(&mut self, allow_tag_value: bool) -> Option<ExprSyntax> {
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
                    let end = self.current_span().end;
                    self.expect(TokenKind::RBracket, "expected `]` after slice range");
                    expr = ExprSyntax::SliceRange {
                        base: Box::new(expr),
                        start: Box::new(index),
                        end: range_end,
                        span: Span::new(start, end),
                    };
                } else {
                    let end = self.current_span().end;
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
                let start = syntax_expr_span(&expr).start;
                self.bump();
                let value = if self.at(&TokenKind::RBrace) {
                    None
                } else {
                    Some(Box::new(self.parse_expr()?))
                };
                let end = self.current_span().end;
                self.expect(TokenKind::RBrace, "expected `}` after tag payload");
                expr = ExprSyntax::TagValue(Box::new(expr), value, Span::new(start, end));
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
                                    | BuiltinKind::AtomicInit
                                    | BuiltinKind::Splat
                                    | BuiltinKind::SizeOf
                                    | BuiltinKind::TypeTrace
                                    | BuiltinKind::AlignOf,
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
                let span = Span::new(
                    syntax_expr_span(&expr).start,
                    self.tokens[self.index.saturating_sub(1)].span.end,
                );
                expr = ExprSyntax::Call(Box::new(expr), args, span);
                continue;
            }
            if self.at(&TokenKind::Catch) {
                let keyword_span = self.current_span();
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
                    keyword_span,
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

    pub(crate) fn try_parse_struct_value_expr(&mut self) -> Option<ExprSyntax> {
        let start = self.index;
        let diagnostics_len = self.diagnostics.len();
        let ty = self.parse_type();
        if self.diagnostics.len() != diagnostics_len
            || !self.at(&TokenKind::Dot)
            || self.peek_kind_n(1) != Some(&TokenKind::LBrace)
        {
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

    pub(crate) fn current_binary_op(&self, precedence: BinaryPrecedence) -> Option<BinaryOpSyntax> {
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
