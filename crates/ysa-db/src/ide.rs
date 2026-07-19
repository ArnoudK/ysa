use std::collections::HashMap;

use ysa_diagnostics::{Diagnostic, Severity, SourceFile, Span};
use ysa_sema::{ModuleKey, Type, Value};

use crate::{Database, SourceId};

#[derive(Clone, Debug, PartialEq, Eq)]
/// Database representation of `HoverInfo`.
pub struct HoverInfo {
    /// The `ty` component.
    pub ty: String,
    /// The `value` component.
    pub value: Option<String>,
    /// The `note` component.
    pub note: Option<String>,
    /// The `definition` component.
    pub definition: Option<DefinitionLocation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Database representation of `DefinitionLocation`.
pub struct DefinitionLocation {
    /// The `module_key` component.
    pub module_key: ModuleKey,
    /// The `source_path` component.
    pub source_path: Option<String>,
    /// The `span` component.
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Database representation of `LineColumn`.
pub struct LineColumn {
    /// The `line` component.
    pub line: usize,
    /// The `column` component.
    pub column: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Database representation of `SourceRange`.
pub struct SourceRange {
    /// The `start` component.
    pub start: LineColumn,
    /// The `end` component.
    pub end: LineColumn,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Database representation of `LocatedDiagnostic`.
pub struct LocatedDiagnostic {
    /// The `severity` component.
    pub severity: Severity,
    /// The `message` component.
    pub message: String,
    /// The `source_path` component.
    pub source_path: Option<String>,
    /// The `span` component.
    pub span: Option<Span>,
    /// The `range` component.
    pub range: Option<SourceRange>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Database representation of `CompletionItem`.
pub struct CompletionItem {
    /// The `label` component.
    pub label: String,
    /// The `detail` component.
    pub detail: Option<String>,
}

/// Database representation of `LspWorkspace`.
pub struct LspWorkspace {
    db: Database,
    open_documents: HashMap<String, SourceId>,
}

impl LspWorkspace {
    /// Performs the database `new` operation.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when the standard library source graph cannot be loaded.
    pub fn new() -> std::io::Result<Self> {
        let mut db = Database::new();
        db.load_standard_library_sources()?;
        Ok(Self {
            db,
            open_documents: HashMap::new(),
        })
    }

    /// Performs the database `database` operation.
    pub fn database(&self) -> &Database {
        &self.db
    }

    /// Performs the database `open_document` operation.
    pub fn open_document(&mut self, path: impl Into<String>, text: impl Into<String>) -> SourceId {
        let path = path.into();
        let source_id = self.upsert_source(path.clone(), text);
        self.open_documents.insert(path, source_id);
        source_id
    }

    /// Performs the database `change_document` operation.
    pub fn change_document(&mut self, path: &str, text: impl Into<String>) -> SourceId {
        let source_id = self.upsert_source(path.to_string(), text);
        self.open_documents.insert(path.to_string(), source_id);
        source_id
    }

    /// Performs the database `close_document` operation.
    pub fn close_document(&mut self, path: &str) -> Option<SourceId> {
        self.open_documents.remove(path)
    }

    /// Performs the database `source_id_for_path` operation.
    pub fn source_id_for_path(&self, path: &str) -> Option<SourceId> {
        self.open_documents
            .get(path)
            .copied()
            .or_else(|| self.db.source_id_for_path(path))
    }

    /// Performs the database `diagnostics` operation.
    pub fn diagnostics(&self, path: &str) -> Option<Vec<Diagnostic>> {
        self.source_id_for_path(path)
            .map(|source_id| self.db.diagnostics(source_id))
    }

    /// Performs the database `located_diagnostics` operation.
    pub fn located_diagnostics(&self, path: &str) -> Option<Vec<LocatedDiagnostic>> {
        let source_id = self.source_id_for_path(path)?;
        Some(self.db.located_diagnostics(source_id))
    }

    /// Performs the database `mir_diagnostics` operation.
    pub fn mir_diagnostics(&self, path: &str) -> Option<Vec<Diagnostic>> {
        self.source_id_for_path(path)
            .map(|source_id| self.db.mir_diagnostics(source_id))
    }

    /// Performs the database `located_mir_diagnostics` operation.
    pub fn located_mir_diagnostics(&self, path: &str) -> Option<Vec<LocatedDiagnostic>> {
        let source_id = self.source_id_for_path(path)?;
        Some(self.db.located_mir_diagnostics(source_id))
    }

    /// Performs the database `located_full_diagnostics` operation.
    pub fn located_full_diagnostics(&self, path: &str) -> Option<Vec<LocatedDiagnostic>> {
        let source_id = self.source_id_for_path(path)?;
        Some(self.db.located_full_diagnostics(source_id))
    }

    /// Performs the database `hover_at` operation.
    pub fn hover_at(&self, path: &str, byte_offset: usize) -> Option<HoverInfo> {
        let source_id = self.source_id_for_path(path)?;
        self.db.hover_at(source_id, byte_offset)
    }

    /// Performs the database `definition_at` operation.
    pub fn definition_at(&self, path: &str, byte_offset: usize) -> Option<DefinitionLocation> {
        let source_id = self.source_id_for_path(path)?;
        self.db.definition_at(source_id, byte_offset)
    }

    /// Finds every loaded source occurrence with the same resolved declaration identity.
    pub fn references_at(&self, path: &str, byte_offset: usize) -> Vec<DefinitionLocation> {
        let Some(source_id) = self.source_id_for_path(path) else {
            return Vec::new();
        };
        self.db.references_at(source_id, byte_offset)
    }

    /// Performs the database `completions_at` operation.
    pub fn completions_at(&self, path: &str, byte_offset: usize) -> Vec<CompletionItem> {
        let Some(source_id) = self.source_id_for_path(path) else {
            return Vec::new();
        };
        self.db.completions_at(source_id, byte_offset)
    }

    fn upsert_source(&mut self, path: String, text: impl Into<String>) -> SourceId {
        if let Some(source_id) = self.db.source_id_for_path(&path) {
            self.db.update_source(source_id, text);
            source_id
        } else {
            self.db.insert_source(path, text)
        }
    }
}

pub(crate) fn locate_diagnostic(diagnostic: Diagnostic, source: &SourceFile) -> LocatedDiagnostic {
    let range = diagnostic.span.map(|span| SourceRange {
        start: line_column(source, span.start),
        end: line_column(source, span.end),
    });
    LocatedDiagnostic {
        severity: diagnostic.severity,
        message: diagnostic.message,
        source_path: diagnostic.source_path,
        span: diagnostic.span,
        range,
    }
}

fn line_column(source: &SourceFile, offset: usize) -> LineColumn {
    let location = source.line_col(offset);
    LineColumn {
        line: location.line,
        column: location.column,
    }
}

pub(crate) fn display_type(ty: &Type) -> String {
    match ty {
        Type::Type => "type".to_string(),
        Type::Allocator => "Allocator".to_string(),
        Type::Gc => "GC".to_string(),
        Type::Abi => "Abi".to_string(),
        Type::Target => "Target".to_string(),
        Type::TargetKind => "TargetKind".to_string(),
        Type::TargetArch => "TargetArch".to_string(),
        Type::TargetOs => "TargetOs".to_string(),
        Type::Link => "Link".to_string(),
        Type::LinkSet => "LinkSet".to_string(),
        Type::MemoryOrder => "MemoryOrder".to_string(),
        Type::Bool => "bool".to_string(),
        Type::I8 => "i8".to_string(),
        Type::I16 => "i16".to_string(),
        Type::I32 => "i32".to_string(),
        Type::I64 => "i64".to_string(),
        Type::U8 => "u8".to_string(),
        Type::U16 => "u16".to_string(),
        Type::U32 => "u32".to_string(),
        Type::U64 => "u64".to_string(),
        Type::F32 => "f32".to_string(),
        Type::F64 => "f64".to_string(),
        Type::String => "string".to_string(),
        Type::Slice { element, .. } => format!("[]{}", display_type(element)),
        Type::UnknownArray {
            element,
            zero_terminated,
            ..
        } => {
            let prefix = if *zero_terminated { "[*:0]" } else { "[*]" };
            format!("{prefix}{}", display_type(element))
        }
        Type::FixedArray { element, len } => format!("[{len}]{}", display_type(element)),
        Type::Option(inner) => format!("?{}", display_type(inner)),
        Type::ErrorUnion { error, payload } => {
            format!("{}!{}", display_type(error), display_type(payload))
        }
        Type::Atomic(inner) => format!("@atomic({})", display_type(inner)),
        Type::Pointer {
            pointee, mutable, ..
        } => {
            if *mutable {
                format!("^mut {}", display_type(pointee))
            } else {
                format!("^{}", display_type(pointee))
            }
        }
        Type::Proc {
            params,
            return_type,
        } => {
            let mut display = String::from("proc(");
            for (index, param) in params.iter().enumerate() {
                if index > 0 {
                    display.push_str(", ");
                }
                display.push_str(&param.name);
                display.push_str(": ");
                display.push_str(&display_type(&param.ty));
            }
            display.push_str(") ");
            display.push_str(&display_type(return_type));
            display
        }
        Type::Aggregate(aggregate) => aggregate.name.to_string(),
        Type::Module(_) => "module".to_string(),
        Type::ConstInt => "untyped int".to_string(),
        Type::ConstFloat => "untyped float".to_string(),
        Type::Unit => "unit".to_string(),
        Type::Unknown => "_".to_string(),
    }
}

pub(crate) fn display_value(value: &Value) -> String {
    match value {
        Value::Int(value) => value.to_string(),
        Value::Float(bits) => format!("{}", f64::from_bits(*bits)),
        Value::Bool(value) => value.to_string(),
        Value::String(value) => format!("{value:?}"),
        Value::Struct(fields) => {
            let mut display = String::from(".{");
            for (index, (name, value)) in fields.iter().enumerate() {
                if index > 0 {
                    display.push_str(", ");
                }
                display.push_str(name);
                display.push_str(": ");
                display.push_str(&display_value(value));
            }
            display.push('}');
            display
        }
        Value::Array(values) => {
            let mut display = String::from("[");
            for (index, value) in values.iter().enumerate() {
                if index > 0 {
                    display.push_str(", ");
                }
                display.push_str(&display_value(value));
            }
            display.push(']');
            display
        }
        Value::Allocator(value) => value.display().to_string(),
        Value::Null(ty) => format!("@null({})", display_type(ty)),
        Value::Abi(value) => value.display().to_string(),
        Value::TargetKind(value) => value.display().to_string(),
        Value::TargetArch(value) => value.display().to_string(),
        Value::TargetOs(value) => value.display().to_string(),
        Value::MemoryOrder(value) => value.display().to_string(),
        Value::OptionNone => "none".to_string(),
        Value::OptionSome(value) => format!("some({})", display_value(value)),
        Value::Builtin(kind) => format!("@{}", kind.name()),
        Value::ExternProc {
            abi,
            gc_mode,
            symbol,
            ty,
        } => {
            let gc_suffix = match gc_mode {
                ysa_sema::ExternGcMode::Safe => "",
                ysa_sema::ExternGcMode::UnsafeBorrow => ", .gc_unsafe",
            };
            format!(
                "@extern({}, {symbol:?}, {}{gc_suffix})",
                abi.display(),
                display_type(ty)
            )
        }
        Value::ExternGcMode(ysa_sema::ExternGcMode::Safe) => ".gc_safe".to_string(),
        Value::ExternGcMode(ysa_sema::ExternGcMode::UnsafeBorrow) => ".gc_unsafe".to_string(),
        Value::ProcRef { canonical_path, .. } => {
            ysa_sema::display_path_segments(&canonical_path.segments, ".")
        }
        Value::Type(ty) => display_type(ty),
    }
}
