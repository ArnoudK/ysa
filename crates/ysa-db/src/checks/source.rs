//! Source checks use original syntax, including unselected declaration tests.

use std::{collections::HashSet, path::Path, sync::Arc};

use crate::{BuildChecks, Db, ImportPathCollector, SourceProgram, source::raw_parse_query};
use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax::syntax_visit::{self, SyntaxVisitor};
use ysa_syntax::{ItemSyntax, ProcSyntax};

#[salsa::tracked]
pub(super) fn diagnostics_query(db: &dyn Db, root: SourceProgram) -> Arc<Vec<Diagnostic>> {
    let _ = db.source_catalog().generation(db);
    let standard = ysa_sema::standard_library_source_path();
    let standard_dir = Path::new(&standard).parent();
    let mut pending = vec![(root, root.checks(db), root.check_package(db))];
    let mut visited = HashSet::new();
    let mut diagnostics = Vec::new();
    while let Some((source, checks, package)) = pending.pop() {
        if !visited.insert(source) {
            continue;
        }
        diagnostics.extend(file_diagnostics(db, source, checks).iter().cloned());
        let path = source.path(db);
        let mut imports = ImportPathCollector {
            current_path: &path,
            imports: Vec::new(),
        };
        imports.visit_module(&raw_parse_query(db, source).module);
        for path in imports.imports {
            if path == ysa_sema::builtin_module_path()
                || standard_dir.is_some_and(|dir| Path::new(&path).starts_with(dir))
            {
                continue;
            }
            if let Some(imported) = db.source_by_path(&path) {
                let imported_package = path
                    .strip_prefix("package:")
                    .and_then(|path| path.split_once('/'))
                    .map(|(name, _)| name);
                if let Some(name) = imported_package
                    && package.as_deref() != Some(name)
                {
                    let checks = db
                        .source_by_path(&ysa_sema::package_source_path(name))
                        .map(|root| root.checks(db))
                        .unwrap_or_default();
                    pending.push((imported, checks, Some(name.to_owned())));
                } else {
                    pending.push((imported, checks, package.clone()));
                }
            }
        }
    }
    Arc::new(crate::dedup_diagnostics(diagnostics))
}

#[salsa::tracked]
fn file_diagnostics(
    db: &dyn Db,
    source: SourceProgram,
    checks: BuildChecks,
) -> Arc<Vec<Diagnostic>> {
    if checks.max_line_width.is_none()
        && checks.max_function_body_length.is_none()
        && checks.max_nesting.is_none()
        && !checks.require_fixed_width_integers
    {
        return Arc::new(Vec::new());
    }
    let text = source.text(db);
    let path = source.origin_path(db);
    let mut diagnostics = Vec::new();
    if let Some(limit) = checks.max_line_width {
        let mut start = 0;
        for line in text.split_inclusive('\n') {
            let content = match line.strip_suffix('\n') {
                Some(content) => content.strip_suffix('\r').unwrap_or(content),
                None => line,
            };
            let mut width = 0;
            let mut excess = None;
            for (offset, character) in content.char_indices() {
                width += if character == '\t' { 4 - width % 4 } else { 1 };
                if width > limit as usize && excess.is_none() {
                    excess = Some(start + offset);
                }
            }
            if let Some(excess) = excess {
                diagnostics.push(super::violation(
                    path.clone(),
                    Span::new(excess, start + content.len()),
                    format!("checks.max_line_width: line has {width} columns; maximum is {limit}"),
                ));
            }
            start += line.len();
        }
    }
    if let Some(limit) = checks.max_function_body_length {
        let line_starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(offset, _)| offset + 1))
            .collect::<Vec<_>>();
        BodyVisitor {
            line_starts: &line_starts,
            path: &path,
            limit,
            diagnostics: &mut diagnostics,
        }
        .visit_module(&raw_parse_query(db, source).module);
    }
    if let Some(limit) = checks.max_nesting {
        super::nesting::check(
            &raw_parse_query(db, source).module,
            &path,
            limit,
            &mut diagnostics,
        );
    }
    if checks.require_fixed_width_integers {
        super::integers::check(&raw_parse_query(db, source).module, &path, &mut diagnostics);
    }
    Arc::new(diagnostics)
}

struct BodyVisitor<'a> {
    line_starts: &'a [usize],
    path: &'a str,
    limit: u32,
    diagnostics: &'a mut Vec<Diagnostic>,
}

impl BodyVisitor<'_> {
    fn check(&mut self, span: Span, name: &str) {
        let first = self
            .line_starts
            .partition_point(|start| *start <= span.start);
        let last = self.line_starts.partition_point(|start| *start < span.end);
        let length = last.saturating_sub(first) + 1;
        if length > self.limit as usize {
            self.diagnostics.push(super::violation(self.path.to_owned(), span,
                format!("checks.max_function_body_length: body of `{name}` has {length} lines; maximum is {}", self.limit)));
        }
    }
}

impl<'syntax> SyntaxVisitor<'syntax> for BodyVisitor<'_> {
    fn visit_proc(&mut self, proc: &'syntax ProcSyntax) {
        if let Some(span) = proc.body_span {
            self.check(span, &proc.name);
        }
        syntax_visit::walk_proc(self, proc);
    }

    fn visit_item(&mut self, item: &'syntax ItemSyntax) {
        if let ItemSyntax::Test(test) = item {
            self.check(test.body_span, &test.display_name);
        }
        syntax_visit::walk_item(self, item);
    }
}
