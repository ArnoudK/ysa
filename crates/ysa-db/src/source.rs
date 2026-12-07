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

/// Mutable per-file inputs. Every compilation unit of the file shares them.
#[salsa::input]
pub(super) struct SourceInput {
    pub(super) path: String,
    pub(super) origin_path: String,
    pub(super) text: String,
    pub(super) checks: crate::BuildChecks,
    pub(super) check_package: Option<String>,
}

/// Compilation-unit query key: a source file, optionally viewed with one of its
/// declaration tests selected as the executable entry.
///
/// The test entry is part of the interned key, so each selection owns separate
/// query results and selecting a test never invalidates the plain module.
/// Units stay alive for the whole session because the source arena stores them.
#[salsa::interned(no_lifetime, revisions = usize::MAX)]
pub(super) struct SourceProgram {
    pub(super) input: SourceInput,
    pub(super) test_entry: Option<String>,
}

impl SourceProgram {
    /// Canonical module identity of the unit's file.
    pub(super) fn path(self, db: &dyn Db) -> String {
        self.input(db).path(db)
    }

    /// Physical file behind the module identity.
    pub(super) fn origin_path(self, db: &dyn Db) -> String {
        self.input(db).origin_path(db)
    }

    /// Current text of the unit's file.
    pub(super) fn text(self, db: &dyn Db) -> String {
        self.input(db).text(db)
    }

    /// Build checks configured for the unit's file.
    pub(super) fn checks(self, db: &dyn Db) -> crate::BuildChecks {
        self.input(db).checks(db)
    }

    /// Package whose source checks apply to the unit's local imports.
    pub(super) fn check_package(self, db: &dyn Db) -> Option<String> {
        self.input(db).check_package(db)
    }
}

#[salsa::input]
pub(super) struct SourceCatalog {
    pub(super) generation: u32,
}

#[derive(Default)]
pub(super) struct SourcePrograms {
    entries: Vec<Option<SourceProgram>>,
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
        self.entries.push(Some(source));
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
        let removed: Vec<_> = self
            .paths
            .iter()
            .filter_map(|(path, id)| {
                (path.starts_with("package:")
                    && !path
                        .split_once('/')
                        .is_some_and(|(package, _)| packages.contains(package)))
                .then_some(*id)
            })
            .collect();
        for id in removed {
            self.forget(id);
        }
    }

    pub(super) fn forget(&mut self, id: SourceId) {
        self.paths.retain(|_, value| *value != id);
        self.origins.retain(|_, value| *value != id);
        if let Some(entry) = self.entries.get_mut(id.0 as usize) {
            *entry = None;
        }
    }

    /// Re-points a live source id at another compilation unit of the same file.
    pub(super) fn replace(&mut self, source_id: SourceId, source: SourceProgram) {
        let entry = self
            .entries
            .get_mut(source_id.0 as usize)
            .and_then(Option::as_mut)
            .unwrap_or_else(|| panic!("unknown source id {source_id:?}"));
        *entry = source;
    }

    pub(super) fn get(&self, source_id: SourceId) -> Option<SourceProgram> {
        self.entries.get(source_id.0 as usize).copied().flatten()
    }

    pub(super) fn id_for_path(&self, path: &str) -> Option<SourceId> {
        self.paths.get(path).copied()
    }

    pub(super) fn ids(&self) -> impl Iterator<Item = SourceId> + '_ {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                entry.map(|_| SourceId(crate::query_index(index, "source storage")))
            })
    }
}

use crate::Db;
use ysa_syntax::{ParseResult, parse};

/// Returns the syntax of a compilation unit. Plain units share the file's parse;
/// test-entry units select their test from that same parse.
#[salsa::tracked]
pub(super) fn parse_query(db: &dyn Db, source: SourceProgram) -> Arc<ParseResult> {
    let parsed = raw_parse_query(db, source.input(db));
    match source.test_entry(db) {
        None => parsed,
        Some(name) => Arc::new(crate::test_entry::select(&parsed, &name)),
    }
}

pub(super) fn diagnostic_source_path(mut diagnostic: Diagnostic, path: &str) -> Diagnostic {
    if diagnostic.source_path.is_none() {
        diagnostic.source_path = Some(path.to_owned());
    }
    diagnostic
}

/// Parses a file's text, including every declaration test.
#[salsa::tracked]
pub(super) fn raw_parse_query(db: &dyn Db, input: SourceInput) -> Arc<ParseResult> {
    Arc::new(parse(&input.text(db)))
}
