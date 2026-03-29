use std::fmt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceLocation {
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub message: String,
    pub span: Option<Span>,
}

impl Diagnostic {
    pub fn error(message: impl Into<String>, span: Option<Span>) -> Self {
        Self {
            severity: Severity::Error,
            message: message.into(),
            span,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    pub path: String,
    pub text: String,
}

impl SourceFile {
    pub fn new(path: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            text: text.into(),
        }
    }

    pub fn line_col(&self, offset: usize) -> SourceLocation {
        let clamped = offset.min(self.text.len());
        let mut line = 1usize;
        let mut column = 1usize;

        for ch in self.text[..clamped].chars() {
            if ch == '\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }

        SourceLocation { line, column }
    }

    pub fn display_span(&self, span: Span) -> String {
        let start = self.line_col(span.start);
        format!("{}:{}:{}", self.path, start.line, start.column)
    }

    pub fn line_text(&self, line_number: usize) -> Option<&str> {
        self.text.lines().nth(line_number.saturating_sub(1))
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.span {
            Some(span) => write!(
                f,
                "{:?} [{}..{}]: {}",
                self.severity, span.start, span.end, self.message
            ),
            None => write!(f, "{:?}: {}", self.severity, self.message),
        }
    }
}

impl Diagnostic {
    pub fn render(&self, source: &SourceFile) -> String {
        match self.span {
            Some(span) => {
                let location = source.line_col(span.start);
                let line = source.line_text(location.line).unwrap_or("");
                let caret_width = span
                    .end
                    .saturating_sub(span.start)
                    .max(1)
                    .min(line.chars().count().max(1));
                let caret_indent = " ".repeat(location.column.saturating_sub(1));
                let caret_marks = "^".repeat(caret_width);
                format!(
                    "{path}:{line_no}:{column}: {severity}: {message}\n{line_no:>4} | {source_line}\n     | {indent}{carets}",
                    path = source.path,
                    line_no = location.line,
                    column = location.column,
                    severity = self.severity.label(),
                    message = self.message,
                    source_line = line,
                    indent = caret_indent,
                    carets = caret_marks,
                )
            }
            None => format!("{}: {}", self.severity.label(), self.message),
        }
    }
}

impl Severity {
    pub fn label(&self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Diagnostic, SourceFile, Span};

    #[test]
    fn source_file_maps_offsets_to_line_and_column() {
        let source = SourceFile::new("test.ysa", "a\nbc\ndef");
        assert_eq!(source.line_col(0).line, 1);
        assert_eq!(source.line_col(0).column, 1);
        assert_eq!(source.line_col(2).line, 2);
        assert_eq!(source.line_col(2).column, 1);
        assert_eq!(source.line_col(5).line, 3);
        assert_eq!(source.line_col(5).column, 1);
    }

    #[test]
    fn diagnostic_renders_with_source_location() {
        let source = SourceFile::new("test.ysa", "alpha\nbeta\n");
        let diagnostic = Diagnostic::error("overflowed", Some(Span::new(6, 10)));
        assert_eq!(
            diagnostic.render(&source),
            "test.ysa:2:1: error: overflowed\n   2 | beta\n     | ^^^^"
        );
    }
}
