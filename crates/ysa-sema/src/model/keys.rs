#![allow(unused_imports)]
use crate::*;
use smallvec::SmallVec;
use std::{collections::HashMap, sync::Arc};
use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
/// Semantic module key alternatives.
pub enum ModuleKey {
    /// Represents the source path semantic form.
    SourcePath(Arc<str>),
    /// Represents the builtin semantic form.
    Builtin(Arc<str>),
    /// Represents the synthetic semantic form.
    Synthetic(Arc<str>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
/// Semantic canonical path representation.
pub struct CanonicalPath {
    /// The `module` component of this semantic value.
    pub module: ModuleKey,
    /// The `segments` component of this semantic value.
    pub segments: CanonicalPathSegments,
    /// The `instantiation` component of this semantic value.
    pub instantiation: Option<Arc<str>>,
}

/// Semantic canonical path segments alias.
pub type CanonicalPathSegments = SmallVec<[Arc<str>; 4]>;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
/// Immutable shared declaration name. Text is materialized only at external boundaries.
pub struct InternedName(Arc<str>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
/// Declaration visibility across module and package boundaries.
pub enum Visibility {
    /// Visible only within the defining module.
    #[default]
    Private,
    /// Explicitly exported from the defining module.
    Public,
}

impl InternedName {
    /// Returns the declaration name text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for InternedName {
    fn from(value: String) -> Self {
        Self(value.into())
    }
}

impl From<&str> for InternedName {
    fn from(value: &str) -> Self {
        Self(value.into())
    }
}

impl AsRef<str> for InternedName {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::borrow::Borrow<str> for InternedName {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl std::ops::Deref for InternedName {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.as_str()
    }
}

impl PartialEq<str> for InternedName {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for InternedName {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for InternedName {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other
    }
}

impl From<InternedName> for Arc<str> {
    fn from(value: InternedName) -> Self {
        value.0
    }
}

impl From<InternedName> for String {
    fn from(value: InternedName) -> Self {
        value.0.to_string()
    }
}

impl std::fmt::Display for InternedName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl ModuleKey {
    /// Performs the `display` operation for this semantic value.
    #[must_use]
    pub fn display(&self) -> &str {
        match self {
            ModuleKey::SourcePath(path) => path,
            ModuleKey::Builtin(name) | ModuleKey::Synthetic(name) => name,
        }
    }
}

impl CanonicalPath {
    /// Performs the `new` operation for this semantic value.
    #[must_use]
    pub fn new(module: ModuleKey) -> Self {
        Self {
            module,
            segments: CanonicalPathSegments::new(),
            instantiation: None,
        }
    }

    /// Performs the `child` operation for this semantic value.
    #[must_use]
    pub fn child(&self, name: impl AsRef<str>) -> Self {
        let mut segments = self.segments.clone();
        segments.push(Arc::from(name.as_ref()));
        Self {
            module: self.module.clone(),
            segments,
            instantiation: self.instantiation.clone(),
        }
    }

    /// Extends this path while sharing the declaration name allocation.
    #[must_use]
    pub fn child_interned(&self, name: &InternedName) -> Self {
        let mut segments = self.segments.clone();
        segments.push(Arc::clone(&name.0));
        Self {
            module: self.module.clone(),
            segments,
            instantiation: self.instantiation.clone(),
        }
    }

    /// Performs the `with_instantiation` operation for this semantic value.
    #[must_use]
    pub fn with_instantiation(&self, instantiation: impl Into<String>) -> Self {
        let mut path = self.clone();
        path.instantiation = Some(Arc::from(instantiation.into()));
        path
    }

    /// Performs the `mangle` operation for this semantic value.
    #[must_use]
    pub fn mangle(&self) -> String {
        let mut out = self.module.display().replace("::", "_");
        if !self.segments.is_empty() {
            out.push_str("::");
            push_path_segments(&mut out, &self.segments, "::");
        }
        if let Some(instantiation) = &self.instantiation {
            out.push_str("::");
            out.push_str(instantiation);
        }
        out
    }
}

/// Performs the `display_path_segments` semantic operation.
#[must_use]
pub fn display_path_segments(segments: &[Arc<str>], separator: &str) -> String {
    let mut out = String::new();
    push_path_segments(&mut out, segments, separator);
    out
}

fn push_path_segments(out: &mut String, segments: &[Arc<str>], separator: &str) {
    for (index, segment) in segments.iter().enumerate() {
        if index > 0 {
            out.push_str(separator);
        }
        out.push_str(segment);
    }
}
