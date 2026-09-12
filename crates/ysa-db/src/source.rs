use std::{collections::HashMap, sync::Arc};

use ysa_diagnostics::Diagnostic;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Database representation of `SourceId`.
pub struct SourceId(pub(crate) u32);

#[derive(Clone, Debug)]
/// Database representation of `QueryResult`.
pub struct QueryResult<T> {
    /// The `value` component.
    pub value: Arc<T>,
    /// The `diagnostics` component.
    pub diagnostics: Vec<Diagnostic>,
}

#[salsa::input]
pub(super) struct SourceProgram {
    pub(super) path: String,
    pub(super) origin_path: String,
    pub(super) text: String,
    pub(super) test_entry: Option<String>,
    pub(super) checks: crate::BuildChecks,
    pub(super) check_package: Option<String>,
}

#[salsa::input]
pub(super) struct SourceCatalog {
    pub(super) generation: u32,
}

#[derive(Default)]
pub(super) struct SourcePrograms {
    entries: Vec<SourceProgram>,
    paths: HashMap<String, SourceId>,
    origins: HashMap<String, SourceId>,
}

impl SourcePrograms {
    pub(super) fn insert(&mut self, path: String, source: SourceProgram) -> SourceId {
        let source_id = SourceId(u32::try_from(self.entries.len()).unwrap_or_else(|_| {
            panic!(
                "source arena exhausted while inserting source; maximum supported sources is {}",
                u32::MAX
            )
        }));
        self.paths.insert(path, source_id);
        self.entries.push(source);
        source_id
    }

    pub(super) fn set_origin(&mut self, path: String, source_id: SourceId) {
        self.origins.retain(|_, id| *id != source_id);
        self.origins.insert(path, source_id);
    }

    pub(super) fn id_for_origin(&self, path: &str) -> Option<SourceId> {
        self.id_for_path(path)
            .or_else(|| self.origins.get(path).copied())
    }

    pub(super) fn retain_packages(&mut self, aliases: &std::collections::HashSet<String>) {
        let packages = aliases
            .iter()
            .filter_map(|alias| alias.split_once('/').map(|(package, _)| package))
            .collect::<std::collections::HashSet<_>>();
        self.paths.retain(|path, _| {
            !path.starts_with("package:")
                || path
                    .split_once('/')
                    .is_some_and(|(package, _)| packages.contains(package))
        });
    }

    pub(super) fn forget(&mut self, id: SourceId) {
        self.paths.retain(|_, value| *value != id);
        self.origins.retain(|_, value| *value != id);
    }

    pub(super) fn get(&self, source_id: SourceId) -> Option<SourceProgram> {
        self.entries.get(source_id.0 as usize).copied()
    }

    pub(super) fn id_for_path(&self, path: &str) -> Option<SourceId> {
        self.paths.get(path).copied()
    }

    pub(super) fn ids(&self) -> impl Iterator<Item = SourceId> + '_ {
        (0..self.entries.len()).map(|index| SourceId(crate::query_index(index, "source storage")))
    }
}

use crate::Db;
use ysa_syntax::{ParseResult, parse};

#[salsa::tracked]
pub(super) fn parse_query(db: &dyn Db, source: SourceProgram) -> Arc<ParseResult> {
    let parsed = raw_parse_query(db, source);
    let Some(name) = source.test_entry(db) else {
        return parsed;
    };
    let mut selected = parsed.as_ref().clone();
    crate::test_entry::select(&mut selected, &name);
    Arc::new(selected)
}

pub(super) fn diagnostic_source_path(mut diagnostic: Diagnostic, path: &str) -> Diagnostic {
    if diagnostic.source_path.is_none() {
        diagnostic.source_path = Some(path.to_owned());
    }
    diagnostic
}

#[salsa::tracked]
pub(super) fn raw_parse_query(db: &dyn Db, source: SourceProgram) -> Arc<ParseResult> {
    Arc::new(parse(&source.text(db)))
}
