//! Parser token-cursor helpers and recovery routines.

use crate::lexer::TokenKind;
use crate::{BuiltinKind, Checkpoint, ExprSyntax, Parser};
use ysa_diagnostics::{Diagnostic, Span};

impl Parser<'_> {
    pub(crate) fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            index: self.index,
            diagnostics_len: self.diagnostics.len(),
            error_nodes: self.error_nodes,
        }
    }

    pub(crate) fn rewind(&mut self, checkpoint: Checkpoint) {
        self.index = checkpoint.index;
        self.diagnostics.truncate(checkpoint.diagnostics_len);
        self.error_nodes = checkpoint.error_nodes;
    }

    /// Whether a diagnostic was reported or an error node was built since `checkpoint`.
    pub(crate) fn has_errors_since(&self, checkpoint: Checkpoint) -> bool {
        self.diagnostics.len() != checkpoint.diagnostics_len
            || self.error_nodes != checkpoint.error_nodes
    }

    /// Builds an error expression. The caller must already have reported the
    /// error, or be consuming a lexer `Invalid` token whose error the lexer reported.
    pub(crate) fn invalid_expr(&mut self, span: Span) -> ExprSyntax {
        self.error_nodes += 1;
        ExprSyntax::Invalid(span)
    }

    /// Builds an error expression covering `start` through the last consumed token.
    pub(crate) fn invalid_expr_from(&mut self, start: usize) -> ExprSyntax {
        let end = self.previous_span_end().max(start);
        self.invalid_expr(Span::new(start, end))
    }

    pub(crate) fn looks_like_binding(&self) -> bool {
        matches!(
            (self.current_kind(), self.peek_kind()),
            (
                TokenKind::Ident,
                Some(TokenKind::DoubleColon | TokenKind::ColonEqual | TokenKind::Colon)
            )
        )
    }

    pub(crate) fn looks_like_assignment(&self) -> bool {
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

    pub(crate) fn at_type_start(&self) -> bool {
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

    pub(crate) fn skip_newlines(&mut self) {
        while self.at(&TokenKind::Newline) {
            self.bump();
        }
    }

    pub(crate) fn is_stmt_terminator(&self) -> bool {
        self.at(&TokenKind::Newline) || self.at(&TokenKind::RBrace) || self.at(&TokenKind::Eof)
    }

    pub(crate) fn expect_ident_with_span(&mut self, message: &str) -> Option<(String, Span)> {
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

    pub(crate) fn expect_string_with_span(&mut self, message: &str) -> Option<(String, Span)> {
        if self.current_kind() == &TokenKind::String {
            let text = self.current_string();
            let span = self.current_span();
            self.bump();
            Some((text, span))
        } else {
            self.error_here(message);
            None
        }
    }

    pub(crate) fn previous_span_end(&self) -> usize {
        self.tokens[self.index.saturating_sub(1)].span.end
    }

    pub(crate) fn expect_builtin_with_span(&mut self, message: &str) -> Option<(String, Span)> {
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
    pub(crate) fn expect(&mut self, expected: TokenKind, message: &str) {
        if self.at(&expected) {
            self.bump();
        } else {
            self.error_here(message);
        }
    }

    pub(crate) fn at(&self, kind: &TokenKind) -> bool {
        self.current_kind().same_variant(kind)
    }

    pub(crate) fn current_kind(&self) -> &TokenKind {
        &self.tokens[self.index].kind
    }

    pub(crate) fn current_span(&self) -> Span {
        self.tokens[self.index].span
    }

    pub(crate) fn current_text(&self) -> &str {
        self.token_text(self.index)
    }

    pub(crate) fn current_builtin_text(&self) -> &str {
        let span = self.current_span();
        &self.source[span.start + 1..span.end]
    }

    pub(crate) fn current_builtin_name(&self) -> String {
        self.current_builtin_text().to_owned()
    }

    pub(crate) fn current_string_text(&self) -> &str {
        let span = self.current_span();
        &self.source[span.start + 1..span.end.saturating_sub(1)]
    }

    pub(crate) fn current_string(&mut self) -> String {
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
                'x' => match ascii_escape(chars.as_str()) {
                    Ok(byte) => {
                        decoded.push(byte);
                        chars.nth(1);
                    }
                    Err(message) => {
                        diagnostics.push(Diagnostic::parse_error(
                            message,
                            Some(Span::new(escape_start, escape_start + 2)),
                        ));
                    }
                },
                'u' => match unicode_escape(chars.as_str()) {
                    Ok((scalar, length)) => {
                        decoded.push(scalar);
                        if length > 0 {
                            chars.nth(length - 1);
                        }
                    }
                    Err(message) => {
                        diagnostics.push(Diagnostic::parse_error(
                            message,
                            Some(Span::new(escape_start, escape_start + 2)),
                        ));
                    }
                },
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

    pub(crate) fn current_name(&self) -> String {
        self.current_text().to_owned()
    }

    pub(crate) fn at_flags_keyword(&self) -> bool {
        self.at(&TokenKind::Ident)
            && self.current_text() == "flags"
            && self.peek_kind_n(1) == Some(&TokenKind::LParen)
    }

    pub(crate) fn token_text(&self, index: usize) -> &str {
        let span = self.tokens[index].span;
        &self.source[span.start..span.end]
    }

    pub(crate) fn peek_kind(&self) -> Option<&TokenKind> {
        self.tokens.get(self.index + 1).map(|token| &token.kind)
    }

    pub(crate) fn peek_kind_n(&self, offset: usize) -> Option<&TokenKind> {
        self.tokens
            .get(self.index + offset)
            .map(|token| &token.kind)
    }

    pub(crate) fn bump(&mut self) {
        if self.index < self.tokens.len().saturating_sub(1) {
            self.index += 1;
        }
    }

    /// Reports `@name`, which is not a builtin, with the closest builtin name
    /// or the builtin to use instead.
    pub(crate) fn report_unknown_builtin(&mut self, name: &str, span: Span) {
        self.diagnostics.push(Diagnostic::unknown_builtin(
            name,
            unknown_builtin_hint(name),
            Some(span),
        ));
    }

    pub(crate) fn error_here(&mut self, message: &str) {
        let span = self.tokens.get(self.index).map(|token| token.span);
        self.diagnostics
            .push(Diagnostic::parse_error(message, span));
    }

    /// After a node was kept with an error inside it, skips the rest of its
    /// line so the leftover tokens do not parse as further nodes. The kept
    /// node is complete up to the current token, so delimiter depth is counted
    /// from there rather than from the node's start.
    pub(crate) fn skip_rest_after_kept_error(
        &mut self,
        checkpoint: Checkpoint,
        synchronize: fn(&mut Self, usize),
    ) {
        if self.has_errors_since(checkpoint) && !self.is_stmt_terminator() {
            synchronize(self, self.index);
        }
    }

    /// Whether the current token may close or separate an enclosing construct,
    /// so expression recovery must leave it in place.
    pub(crate) fn at_expr_recovery_boundary(&self) -> bool {
        matches!(
            self.current_kind(),
            TokenKind::Newline
                | TokenKind::Eof
                | TokenKind::LBrace
                | TokenKind::RBrace
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::Comma
                | TokenKind::Colon
                | TokenKind::DoubleColon
                | TokenKind::ColonEqual
                | TokenKind::Equal
                | TokenKind::FatArrow
                | TokenKind::Pipe
                | TokenKind::DotDot
                | TokenKind::DotDotLt
                | TokenKind::DotDotEqual
        )
    }

    pub(crate) fn synchronize_member(&mut self, start: usize) {
        self.synchronize_delimiters(start, false);
    }

    pub(crate) fn synchronize_item(&mut self, start: usize) {
        self.synchronize_delimiters(start, true);
    }

    pub(crate) fn synchronize_stmt(&mut self, start: usize) {
        self.synchronize_delimiters(start, false);
    }

    fn synchronize_delimiters(&mut self, start: usize, item: bool) {
        let mut depth = [0usize; 3];
        for token in &self.tokens[start..self.index] {
            update_depth(&mut depth, &token.kind);
        }
        while !self.at(&TokenKind::Eof) {
            if depth == [0; 3] {
                if !item && self.is_stmt_terminator() {
                    break;
                }
                let line_start =
                    self.index == 0 || self.tokens[self.index - 1].kind == TokenKind::Newline;
                if item
                    && line_start
                    && self.index > start
                    && (matches!(
                        self.current_kind(),
                        TokenKind::Pub | TokenKind::Test | TokenKind::Builtin
                    ) || (self.at(&TokenKind::Ident)
                        && self.peek_kind() == Some(&TokenKind::DoubleColon)))
                {
                    break;
                }
            }
            update_depth(&mut depth, self.current_kind());
            self.bump();
        }
    }

    pub(crate) fn synchronize_brace(&mut self) {
        let mut depth = 0usize;
        while !self.at(&TokenKind::Eof) {
            match self.current_kind() {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace if depth == 0 => break,
                TokenKind::RBrace => depth -= 1,
                _ => {}
            }
            self.bump();
        }
    }
}

fn update_depth(depth: &mut [usize; 3], kind: &TokenKind) {
    match kind {
        TokenKind::LBrace => depth[0] += 1,
        TokenKind::LParen => depth[1] += 1,
        TokenKind::LBracket => depth[2] += 1,
        TokenKind::RBrace => depth[0] = depth[0].saturating_sub(1),
        TokenKind::RParen => depth[1] = depth[1].saturating_sub(1),
        TokenKind::RBracket => depth[2] = depth[2].saturating_sub(1),
        _ => {}
    }
}

impl TokenKind {
    pub(crate) fn same_variant(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// Names a replacement for `@name`: `@assert` for the stop-with-a-message
/// builtins of other languages, else the source builtin within two edits.
fn unknown_builtin_hint(name: &str) -> Option<String> {
    if matches!(name, "panic" | "unreachable" | "abort" | "trap") {
        return Some("stop with a message using `@assert(false, \"message\")`".to_string());
    }
    let lowered = name.to_ascii_lowercase();
    BuiltinKind::SOURCE
        .iter()
        .map(|kind| {
            (
                edit_distance(&lowered, &kind.name().to_ascii_lowercase()),
                kind.name(),
            )
        })
        .filter(|(distance, _)| *distance <= 2)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, candidate)| format!("did you mean `@{candidate}`?"))
}

/// Levenshtein distance between two short ASCII names.
fn edit_distance(left: &str, right: &str) -> usize {
    let right = right.as_bytes();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0; right.len() + 1];
    for (row, left_byte) in left.bytes().enumerate() {
        current[0] = row + 1;
        for (column, right_byte) in right.iter().enumerate() {
            let substitution = previous[column] + usize::from(left_byte != *right_byte);
            current[column + 1] = substitution
                .min(previous[column + 1] + 1)
                .min(current[column] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

/// Reads the two hexadecimal digits after `\x`. A string literal is UTF-8,
/// so the byte must be ASCII.
fn ascii_escape(rest: &str) -> Result<char, String> {
    let digits = rest
        .get(..2)
        .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let Some(digits) = digits else {
        return Err("`\\x` needs two hexadecimal digits, as in `\\x1b`".to_string());
    };
    let byte =
        u8::from_str_radix(digits, 16).map_err(|_| format!("invalid escape `\\x{digits}`"))?;
    if byte.is_ascii() {
        Ok(char::from(byte))
    } else {
        Err(format!(
            "`\\x{digits}` is not ASCII; a string literal holds UTF-8 text, so write a character or a `\\u{{...}}` Unicode scalar"
        ))
    }
}

/// Reads `{digits}` after `\u`; returns the scalar and the characters consumed.
fn unicode_escape(rest: &str) -> Result<(char, usize), String> {
    let format_error = || "`\\u` needs a Unicode scalar in braces, as in `\\u{1F600}`".to_string();
    let body = rest.strip_prefix('{').ok_or_else(format_error)?;
    let end = body.find('}').ok_or_else(format_error)?;
    let digits = &body[..end];
    if digits.is_empty() || digits.len() > 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(format_error());
    }
    let value = u32::from_str_radix(digits, 16).map_err(|_| format_error())?;
    let scalar = char::from_u32(value)
        .ok_or_else(|| format!("`\\u{{{digits}}}` is not a Unicode scalar value"))?;
    Ok((scalar, digits.len() + 2))
}
