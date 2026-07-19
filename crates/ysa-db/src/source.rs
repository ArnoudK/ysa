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
    pub(super) text: String,
}

#[salsa::input]
pub(super) struct SourceCatalog {
    pub(super) generation: u32,
}

#[derive(Default)]
pub(super) struct SourcePrograms {
    entries: Vec<SourceProgram>,
    paths: HashMap<String, SourceId>,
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
