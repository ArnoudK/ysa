//! Select a test body without rewriting its source text or diagnostic spans.

use std::sync::Arc;
use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax::{ItemSyntax, ParseResult, ProcSyntax};

pub(super) fn select(parsed: &mut ParseResult, name: &str) {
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
}

use crate::{Database, SourceId};
use salsa::Setter;

impl Database {
    /// Selects one declaration test as the executable entry without changing source spans.
    pub fn set_test_entry(&mut self, source_id: SourceId, name: String) {
        let source = self.lookup_source(source_id);
        source.set_test_entry(self).to(Some(name));
    }

    /// Returns the selected test declaration, which is part of the compilation identity.
    pub fn selected_test_name(&self, source_id: SourceId) -> Option<String> {
        self.lookup_source(source_id).test_entry(self)
    }
}
