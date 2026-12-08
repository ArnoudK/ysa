use std::collections::HashMap;

use ysa_diagnostics::{Diagnostic, Severity, SourceFile, Span};
use ysa_sema::{ModuleKey, Type, Value};
use ysa_target::Target;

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

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic call signature presented to editor clients.
pub struct SignatureHelp {
    /// Complete human-readable signature.
    pub label: String,
    /// Individual parameter labels in declaration order.
    pub parameters: Vec<String>,
    /// Zero-based parameter containing the cursor.
    pub active_parameter: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Editor-facing semantic token category.
pub enum SemanticTokenKind {
    /// Named type declaration or reference.
    Type,
    /// Protocol declaration.
    Interface,
    /// Procedure declaration or call.
    Function,
    /// Constant or local value.
    Variable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Located semantic token derived from resolved compiler identities.
pub struct SemanticToken {
    /// Source byte range occupied by the identifier.
    pub span: Span,
    /// Semantic classification.
    pub kind: SemanticTokenKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Editor hint for an inferred source type.
pub struct InlayHint {
    /// Byte position immediately after the inferred binding name.
    pub position: usize,
    /// Source-facing type annotation.
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// A source edit offered as an editor code action.
pub struct CodeAction {
    /// Human-readable action title.
    pub title: String,
    /// Source range replaced by the action.
    pub span: Span,
    /// Replacement text.
    pub new_text: String,
}

/// Database representation of `LspWorkspace`.
pub struct LspWorkspace {
    pub(super) db: Database,
    pub(super) open_documents: HashMap<String, SourceId>,
    pub(super) project_diagnostics: HashMap<String, Vec<Diagnostic>>,
    pub(super) import_error: Option<String>,
}

impl LspWorkspace {
    /// Performs the database `new` operation.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when the standard library source graph cannot be loaded.
    pub fn new() -> std::io::Result<Self> {
        let mut db = Database::new();
        let target = Target::host().ok_or_else(|| {
            std::io::Error::other(format!(
                "the YSA language server does not support host `{}-{}`",
                std::env::consts::ARCH,
                std::env::consts::OS
            ))
        })?;
        db.set_target(target);
        db.load_standard_library_sources()?;
        Ok(Self {
            db,
            open_documents: HashMap::new(),
            import_error: None,
            project_diagnostics: HashMap::new(),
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
        self.refresh_projects();
        source_id
    }

    /// Performs the database `change_document` operation.
    pub fn change_document(&mut self, path: &str, text: impl Into<String>) -> SourceId {
        let source_id = self.upsert_source(path.to_string(), text);
        self.open_documents.insert(path.to_string(), source_id);
        self.refresh_projects();
        source_id
    }

    /// Takes the latest error produced while loading a document's imports.
    pub fn take_import_error(&mut self) -> Option<String> {
        self.import_error.take()
    }

    /// Performs the database `close_document` operation.
    pub fn close_document(&mut self, path: &str) -> Option<SourceId> {
        let closed = self.open_documents.remove(path);
        if closed.is_some()
            && let Ok(text) = std::fs::read_to_string(path)
            && let Some(id) = self.db.source_id_for_path(path)
        {
            self.db.update_source(id, text);
        }
        self.refresh_projects();
        closed
    }

    /// Performs the database `source_id_for_path` operation.
    pub fn source_id_for_path(&self, path: &str) -> Option<SourceId> {
        self.open_documents
            .get(path)
            .copied()
            .or_else(|| self.db.source_id_for_origin(path))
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
        let mut diagnostics = self.db.full_diagnostics(source_id);
        diagnostics.extend(self.db.test_diagnostics(source_id));
        if let Some(errors) = self.project_diagnostics.get(path) {
            diagnostics.extend(errors.iter().cloned());
        }
        Some(self.db.locate_diagnostics(source_id, diagnostics))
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

    /// Returns semantic signature help for the call containing `byte_offset`.
    pub fn signature_help_at(&self, path: &str, byte_offset: usize) -> Option<SignatureHelp> {
        let source_id = self.source_id_for_path(path)?;
        self.db.signature_help_at(source_id, byte_offset)
    }

    /// Returns resolved semantic tokens for an editor document.
    pub fn semantic_tokens(&self, path: &str) -> Vec<SemanticToken> {
        let Some(source_id) = self.source_id_for_path(path) else {
            return Vec::new();
        };
        self.db.semantic_tokens(source_id)
    }

    /// Returns type hints for bindings whose annotations are inferred.
    pub fn inlay_hints(&self, path: &str) -> Vec<InlayHint> {
        let Some(source_id) = self.source_id_for_path(path) else {
            return Vec::new();
        };
        self.db.inlay_hints(source_id)
    }

    /// Returns safe structured fixes derived from compiler diagnostic kinds.
    pub fn code_actions(&self, path: &str, range: Span) -> Vec<CodeAction> {
        let Some(source_id) = self.source_id_for_path(path) else {
            return Vec::new();
        };
        self.db.code_actions(source_id, range)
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
        Type::Abi => "Abi".to_string(),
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
        Type::USize => "usize".to_string(),
        Type::ISize => "isize".to_string(),
        Type::F32 => "f32".to_string(),
        Type::F64 => "f64".to_string(),
        Type::String => "string".to_string(),
        Type::Slice {
            element, mutable, ..
        } => format!(
            "[]{}{}",
            if *mutable { "mut " } else { "" },
            display_type(element)
        ),
        Type::UnknownArray {
            element,
            zero_terminated,
            mutable,
            ..
        } => {
            let prefix = if *zero_terminated { "[*:0]" } else { "[*]" };
            format!(
                "{prefix}{}{}",
                if *mutable { "mut " } else { "" },
                display_type(element)
            )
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
        Type::Aggregate(aggregate) | Type::Flags { aggregate, .. } => aggregate.name.to_string(),
        Type::DynamicProtocol(protocol) => format!("@protocol({})", protocol.name),
        Type::Module(_) => "module".to_string(),
        Type::ConstInt => "untyped int".to_string(),
        Type::ConstFloat => "untyped float".to_string(),
        Type::Unit => "unit".to_string(),
        Type::Unknown => "_".to_string(),
    }
}

/// Renders an `@extern` declaration with its GC, recursion, and callback options.
fn display_extern_proc(
    abi: ysa_sema::AbiKind,
    gc_mode: ysa_sema::ExternGcMode,
    contract: ysa_sema::RecursionContract,
    callback_bindings: &[ysa_sema::ExternCallbackBinding],
    symbol: &str,
    ty: &ysa_sema::Type,
) -> String {
    let gc_suffix = match gc_mode {
        ysa_sema::ExternGcMode::Safe => "",
        ysa_sema::ExternGcMode::UnsafeBorrow => ", .gc_unsafe",
    };
    let contract_suffix = match contract {
        ysa_sema::RecursionContract::Unknown => "",
        ysa_sema::RecursionContract::NonRecursive => ", .non_recursive",
    };
    let callback_suffix = callback_bindings
        .iter()
        .map(|binding| match (&binding.mode, &binding.userdata_param) {
            (ysa_sema::ExternCallbackMode::Borrowed, _) => {
                format!(", @callbackBorrowed({:?})", binding.callback_param)
            }
            (ysa_sema::ExternCallbackMode::Retained, Some(userdata)) => {
                format!(
                    ", @callbackRetained({:?}, {userdata:?})",
                    binding.callback_param
                )
            }
            (ysa_sema::ExternCallbackMode::Retained, None) => {
                format!(", @callbackRetained({:?})", binding.callback_param)
            }
        })
        .collect::<String>();
    format!(
        "@extern({}, {symbol:?}, {}{gc_suffix}{contract_suffix}{callback_suffix})",
        abi.display(),
        display_type(ty)
    )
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
        Value::Variant { name, payload, .. } => match payload {
            Some(value) => format!(".{name}({})", display_value(value)),
            None => format!(".{name}"),
        },
        Value::Null(ty) => format!("@null({})", display_type(ty)),
        Value::Abi(value) => value.display().to_string(),
        Value::MemoryOrder(value) => value.display().to_string(),
        Value::OptionNone => "none".to_string(),
        Value::OptionSome(value) => format!("some({})", display_value(value)),
        Value::Builtin(kind) => format!("@{}", kind.name()),
        Value::ExternProc {
            abi,
            gc_mode,
            contract,
            callback_bindings,
            symbol,
            ty,
        } => display_extern_proc(*abi, *gc_mode, *contract, callback_bindings, symbol, ty),
        Value::ExternGcMode(ysa_sema::ExternGcMode::Safe) => ".gc_safe".to_string(),
        Value::ExternGcMode(ysa_sema::ExternGcMode::UnsafeBorrow) => ".gc_unsafe".to_string(),
        Value::RecursionContract(ysa_sema::RecursionContract::Unknown) => {
            ".uncontracted".to_string()
        }
        Value::RecursionContract(ysa_sema::RecursionContract::NonRecursive) => {
            ".non_recursive".to_string()
        }
        Value::ExternCallbackBinding(binding) => match (&binding.mode, &binding.userdata_param) {
            (ysa_sema::ExternCallbackMode::Borrowed, _) => {
                format!("@callbackBorrowed({:?})", binding.callback_param)
            }
            (ysa_sema::ExternCallbackMode::Retained, Some(userdata)) => format!(
                "@callbackRetained({:?}, {userdata:?})",
                binding.callback_param
            ),
            (ysa_sema::ExternCallbackMode::Retained, None) => {
                format!("@callbackRetained({:?})", binding.callback_param)
            }
        },
        Value::ProcRef { canonical_path, .. } => {
            ysa_sema::display_path_segments(&canonical_path.segments, ".")
        }
        Value::Type(ty) => display_type(ty),
    }
}
