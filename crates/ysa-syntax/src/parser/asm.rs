//! Inline assembly uses separate instruction, operand, clobber, and option arrays.

use crate::Parser;
use crate::ast::{AsmOperandDirection, AsmOperandSyntax, AsmStatementSyntax, RecursionContract};
use crate::lexer::TokenKind;
use ysa_diagnostics::Span;

impl Parser<'_> {
    fn asm_expect(&mut self, kind: &TokenKind, message: &str) -> Option<()> {
        self.skip_newlines();
        if !self.at(kind) {
            self.error_here(message);
            return None;
        }
        self.bump();
        Some(())
    }

    fn asm_array_separator(&mut self) -> Option<()> {
        self.skip_newlines();
        if self.at(&TokenKind::RBracket) {
            return Some(());
        }
        self.asm_expect(
            &TokenKind::Comma,
            "expected `,` between assembly array entries",
        )
    }

    fn parse_asm_strings(&mut self) -> Option<(Vec<(String, Span)>, Span)> {
        self.asm_expect(&TokenKind::LBracket, "expected an assembly string array")?;
        let start = self.previous_span_end() - 1;
        let mut strings = Vec::new();
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::RBracket) {
                break;
            }
            strings.push(self.expect_string_with_span("expected an assembly string")?);
            self.asm_array_separator()?;
        }
        self.bump();
        Some((strings, Span::new(start, self.previous_span_end())))
    }

    fn parse_asm_operands(&mut self) -> Option<Vec<AsmOperandSyntax>> {
        self.asm_expect(
            &TokenKind::LBracket,
            "expected `[` to start assembly operands",
        )?;
        let mut operands = Vec::new();
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::RBracket) {
                self.bump();
                return Some(operands);
            }
            if !self.at(&TokenKind::Ident) {
                self.error_here("expected an assembly operand");
                return None;
            }
            let direction = match self.current_name().as_str() {
                "in" => AsmOperandDirection::In,
                "out" => AsmOperandDirection::Out,
                "inout" => AsmOperandDirection::InOut,
                _ => {
                    self.error_here("expected `in`, `out`, or `inout` in assembly operands");
                    return None;
                }
            };
            self.bump();
            self.asm_expect(&TokenKind::LParen, "expected `(` after operand direction")?;
            let (register, register_span) =
                self.expect_string_with_span("expected register name string")?;
            self.asm_expect(&TokenKind::RParen, "expected `)` after register name")?;
            let value = self.parse_expr()?;
            operands.push(AsmOperandSyntax {
                direction,
                register,
                register_span,
                value,
            });
            self.asm_array_separator()?;
        }
    }

    fn parse_asm_options(&mut self) -> Option<AsmOptions> {
        self.asm_expect(&TokenKind::LBracket, "expected an assembly option array")?;
        let mut options = AsmOptions::default();
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::RBracket) {
                self.bump();
                return Some(options);
            }
            self.asm_expect(&TokenKind::Dot, "expected an assembly option")?;
            let name = self.current_name();
            let fresh = match name.as_str() {
                "noreturn" => !std::mem::replace(&mut options.noreturn, true),
                "non_recursive" => {
                    std::mem::replace(&mut options.contract, RecursionContract::NonRecursive)
                        == RecursionContract::Unknown
                }
                _ => {
                    self.error_here(&format!(
                        "unknown assembly option `{name}`; expected `.noreturn` or `.non_recursive`"
                    ));
                    return None;
                }
            };
            if !fresh {
                self.error_here(&format!("duplicate `.{name}` assembly option"));
                return None;
            }
            self.bump();
            self.asm_array_separator()?;
        }
    }

    pub(crate) fn parse_asm_statement(&mut self) -> Option<AsmStatementSyntax> {
        let builtin_span = self.current_span();
        self.bump();
        self.asm_expect(&TokenKind::LParen, "expected `(` after `@asm`")?;
        let (lines, template_span) = self.parse_asm_strings()?;
        let template_lines = lines.into_iter().map(|(line, _)| line).collect();
        self.asm_expect(&TokenKind::Comma, "expected `,` before assembly operands")?;
        let operands = self.parse_asm_operands()?;
        self.asm_expect(&TokenKind::Comma, "expected `,` before assembly clobbers")?;
        let (clobbers, _) = self.parse_asm_strings()?;
        let mut options = AsmOptions::default();
        self.skip_newlines();
        if self.at(&TokenKind::Comma) {
            self.bump();
            self.skip_newlines();
            if !self.at(&TokenKind::RParen) {
                options = self.parse_asm_options()?;
                self.skip_newlines();
                if self.at(&TokenKind::Comma) {
                    self.bump();
                }
            }
        }
        self.asm_expect(&TokenKind::RParen, "expected `)` after assembly arrays")?;
        Some(AsmStatementSyntax {
            template_lines,
            template_span,
            operands,
            clobbers,
            noreturn: options.noreturn,
            contract: options.contract,
            span: Span::new(builtin_span.start, self.previous_span_end()),
        })
    }
}

/// Options accepted in the trailing `@asm` option array.
#[derive(Default)]
struct AsmOptions {
    noreturn: bool,
    contract: RecursionContract,
}
