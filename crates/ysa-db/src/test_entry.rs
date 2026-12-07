//! Select a test body without rewriting its source text or diagnostic spans.

use std::sync::Arc;
use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax::{ItemSyntax, ParseResult, ProcSyntax};

pub(super) fn select(parsed: &ParseResult, name: &str) -> ParseResult {
    let mut parsed = parsed.clone();
    let mut found = false;
    Arc::make_mut(&mut parsed.module).items.retain_mut(|item| {
        let ItemSyntax::Test(test) = item else {
            return true;
        };
        if test.display_name != name {
            return false;
        }
        if found {
            parsed.diagnostics.push(Diagnostic::parse_error(
                format!("duplicate test name `{name}`"),
                Some(test.name_span),
            ));
            return false;
        }
        found = true;
        *item = ItemSyntax::Proc(ProcSyntax {
            name: "main".to_owned(),
            name_span: test.name_span,
            note: None,
            comptime: false,
            params: Vec::new(),
            params_trailing_comma: false,
            return_type: None,
            body_span: Some(test.body_span),
            body: test.body.clone(),
        });
        true
    });
    if !found {
        parsed.diagnostics.push(Diagnostic::parse_error(
            format!("test `{name}` was not found"),
            Some(Span::new(0, 0)),
        ));
    }
    parsed
}

use crate::{Database, SourceId, SourceProgram};

impl Database {
    /// Selects one declaration test as the executable entry without changing source spans.
    pub fn set_test_entry(&mut self, source_id: SourceId, name: String) {
        self.select_unit(source_id, Some(name));
    }

    /// Restores the plain module as the source's compilation unit.
    pub fn clear_test_entry(&mut self, source_id: SourceId) {
        self.select_unit(source_id, None);
    }

    /// Points `source_id` at the interned unit for `test_entry`. Units are
    /// interned, so returning to an earlier selection reuses its query results.
    fn select_unit(&mut self, source_id: SourceId, test_entry: Option<String>) {
        let input = self.lookup_source(source_id).input(self);
        let unit = SourceProgram::new(self, input, test_entry);
        self.source_programs.replace(source_id, unit);
    }

    /// Returns the selected test declaration, which is part of the compilation identity.
    pub fn selected_test_name(&self, source_id: SourceId) -> Option<String> {
        self.lookup_source(source_id).test_entry(self)
    }
}
