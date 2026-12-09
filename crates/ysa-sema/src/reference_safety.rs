//! Reference-lifetime analysis over typed modules.

use std::collections::HashMap;

use ysa_diagnostics::{Diagnostic, Span};

use crate::{Block, Decl, Expr, ExprKind, ForSource, Place, PlaceProjection, ProcDecl, Stmt, Type};

/// Validates reference lifetimes and borrows for every module.
pub fn validate_reference_safety<'a>(
    modules: impl IntoIterator<Item = &'a crate::SemanticModule>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for module in modules {
        let source_path = match &module.module_key {
            crate::ModuleKey::SourcePath(path) => Some(path.to_string()),
            _ => None,
        };
        for proc in module_procs(module) {
            diagnostics.extend(validate_proc_reference_safety(proc));
        }
        for diagnostic in &mut diagnostics {
            if diagnostic.source_path.is_none() {
                diagnostic.source_path.clone_from(&source_path);
            }
        }
    }
    diagnostics
}

/// Validates reference lifetimes and borrows in one procedure body. The
/// diagnostics carry no source path; the caller knows the declaring module.
#[must_use]
pub fn validate_proc_reference_safety(proc: &ProcDecl) -> Vec<Diagnostic> {
    let mut analyzer = SafetyAnalyzer::new(proc);
    analyzer.check_block(&proc.body);
    let mut diagnostics = analyzer.diagnostics;
    diagnostics.extend(crate::reference_borrows::validate_borrows(proc));
    diagnostics
}

fn module_procs(module: &crate::SemanticModule) -> Vec<&ProcDecl> {
    module
        .decls
        .iter()
        .filter_map(|decl| match decl {
            Decl::Proc(proc) => Some(proc.as_ref()),
            _ => None,
        })
        .collect()
}

struct SafetyAnalyzer<'a> {
    proc: &'a ProcDecl,
    /// Maps copy bindings (`alias :: items`) to their storage root.
    alias_roots: HashMap<String, String>,
    references: std::collections::HashSet<String>,
    /// Root names whose storage an inline-assembly statement wrote; assembly
    /// is the same external-contract boundary as FFI, so pointers minted
    /// there may escape the frame.
    asm_written: std::collections::HashSet<String>,
    /// Bindings that hold a pointer, slice, or `[*]T` view of storage owned by
    /// the current frame; see [`SafetyAnalyzer::frame_view`].
    frame_views: std::collections::HashSet<String>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> SafetyAnalyzer<'a> {
    fn canonical_root(&self, name: &str) -> String {
        let mut current = name.to_string();
        while let Some(root) = self.alias_roots.get(&current) {
            current = root.clone();
        }
        current
    }

    fn is_parameter(&self, name: &str) -> bool {
        self.proc
            .params
            .iter()
            .any(|param| param.binding.name == name)
    }

    fn new(proc: &'a ProcDecl) -> Self {
        Self {
            alias_roots: HashMap::new(),
            proc,
            references: std::collections::HashSet::new(),
            asm_written: std::collections::HashSet::new(),
            frame_views: std::collections::HashSet::new(),
            diagnostics: Vec::new(),
        }
    }

    /// Returns whether `place` is storage owned by the current frame: a local
    /// or by-value parameter, a field or fixed-array element of one, or an
    /// element reached through a view of such storage.
    fn in_frame(&self, place: &Expr) -> bool {
        match &place.kind {
            ExprKind::Name(_) => place
                .resolved_to
                .as_ref()
                .is_some_and(|resolved| resolved.kind == crate::ResolvedKind::Local),
            ExprKind::Field(base, _) => self.in_frame(base),
            ExprKind::SliceIndex(base, _) => match &base.ty {
                Type::FixedArray { .. } => self.in_frame(base),
                _ => self.frame_view(base),
            },
            ExprKind::Deref(base) => self.frame_view(base),
            _ => false,
        }
    }

    /// Returns whether `expr` is a pointer, slice, or `[*]T` view of storage
    /// owned by the current frame, such as `^local`, `array[0..2]`, or a
    /// binding that holds one.
    fn frame_view(&self, expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::AddressOf(inner) => self.in_frame(inner),
            ExprKind::Name(name) => self.frame_views.contains(name.as_str()),
            ExprKind::SliceRange { base, .. } => self.frame_view(base),
            ExprKind::Call(callee, args) => match &callee.kind {
                ExprKind::Builtin(ysa_syntax::BuiltinKind::SliceFromPtr) => {
                    args.first().is_some_and(|pointer| self.frame_view(pointer))
                }
                ExprKind::Builtin(ysa_syntax::BuiltinKind::PtrCast) => {
                    args.get(1).is_some_and(|pointer| self.frame_view(pointer))
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn check_block(&mut self, block: &Block) {
        let outer_references = self.references.clone();
        let outer_frame_views = self.frame_views.clone();
        for statement in &block.statements {
            self.check_statement(statement);
        }
        self.references
            .retain(|name| outer_references.contains(name));
        self.frame_views
            .retain(|name| outer_frame_views.contains(name));
    }

    fn check_statement(&mut self, statement: &Stmt) {
        match statement {
            Stmt::Asm(asm) => {
                for operand in &asm.operands {
                    self.check_expr(&operand.value);
                    if operand.direction != crate::AsmDirection::In
                        && let ExprKind::Name(root) = &operand.value.kind
                    {
                        self.asm_written.insert(root.clone());
                    }
                }
            }
            Stmt::Bind { binding, value, .. } => {
                self.check_expr(value);
                if self.frame_view(value) {
                    self.frame_views.insert(binding.name.clone());
                }
                // A plain-name copy aliases the same storage.
                if let ExprKind::Name(source) = &value.kind {
                    let root = self.canonical_root(source);
                    self.alias_roots.insert(binding.name.clone(), root);
                }
                if reference_type(&binding.ty) {
                    self.references.insert(binding.name.clone());
                }
            }
            Stmt::Assign {
                target,
                value,
                span,
            } => {
                self.check_expr(value);
                self.check_place_write(target, *span);
                self.check_stored_view(target, value);
            }
            Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    self.check_returned_reference(value);
                    self.check_expr(value);
                }
            }
            Stmt::Give { value, .. } => {
                if let Some(value) = value {
                    self.check_expr(value);
                }
            }
            Stmt::Expr(expr) | Stmt::Discard(expr) => self.check_expr(expr),
            Stmt::Defer { block, .. } => self.check_block(block),
            Stmt::Match { value, arms, .. } => {
                self.check_expr(value);
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        self.check_expr(guard);
                    }
                    self.check_block(&arm.block);
                }
            }
            Stmt::While(item) => {
                self.check_expr(&item.condition);
                self.check_block(&item.body);
            }
            Stmt::For(item) => {
                match &item.source {
                    ForSource::Slice { value, .. } => self.check_expr(value),
                    ForSource::Range { start, end, .. } => {
                        self.check_expr(start);
                        self.check_expr(end);
                    }
                }
                self.check_block(&item.body);
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }

    fn check_returned_reference(&mut self, value: &Expr) {
        if matches!(value.ty, Type::Slice { .. } | Type::UnknownArray { .. })
            && self.frame_view(value)
        {
            self.diagnostics
                .push(Diagnostic::invalid_reference_lifetime(
                    "cannot return a view of storage in the current frame; it ends when the procedure returns",
                    Some(value.span),
                ));
            return;
        }
        if !reference_type(&value.ty) {
            return;
        }
        match &value.kind {
            // `return ^local` hands out an address into the current frame.
            ExprKind::AddressOf(inner) => {
                let borrowed_from_parameter = expression_root_name(inner).is_some_and(|name| {
                    let root = self.canonical_root(name);
                    self.is_parameter(&root)
                });
                if !borrowed_from_parameter {
                    self.diagnostics
                        .push(Diagnostic::invalid_reference_lifetime(
                            "cannot return an address into the current frame".to_string(),
                            Some(value.span),
                        ));
                }
            }
            // `return alias` where `alias` borrows frame storage escapes too;
            // returning a borrowed parameter is legal.
            ExprKind::Name(name) => {
                let frame_bound = self.references.contains(name.as_str());
                if frame_bound
                    && !self.is_parameter(name.as_str())
                    && !self.asm_written.contains(name.as_str())
                {
                    self.diagnostics
                        .push(Diagnostic::invalid_reference_lifetime(
                            "cannot return a reference bound to the current frame".to_string(),
                            Some(value.span),
                        ));
                }
            }
            _ => {}
        }
    }

    /// Reports a view of frame storage written where the caller can reach it
    /// after this procedure returns: through a pointer, or into the elements
    /// of a slice or `[*]T`, that a parameter holds. Such a parameter cannot be
    /// reassigned, so the storage it reaches is the caller's.
    fn check_stored_view(&mut self, target: &Place, value: &Expr) {
        let Some(param) = self
            .proc
            .params
            .iter()
            .find(|param| param.binding.name == target.root && !param.binding.mutable)
        else {
            return;
        };
        let through_view = matches!(target.projections.first(), Some(PlaceProjection::Index(_)))
            && matches!(
                param.binding.ty,
                Type::Slice { .. } | Type::UnknownArray { .. }
            );
        let through_pointer = target
            .projections
            .iter()
            .any(|projection| matches!(projection, PlaceProjection::Deref));
        if (through_view || through_pointer) && self.holds_frame_view(value) {
            self.diagnostics
                .push(Diagnostic::invalid_reference_lifetime(
                    format!(
                        "cannot store a view of storage in the current frame through parameter `{}`; the storage ends when the procedure returns, but the caller can still reach the view",
                        target.root
                    ),
                    Some(value.span),
                ));
        }
    }

    /// Whether `expr` is a view of frame storage, or an aggregate or option
    /// value that contains one.
    fn holds_frame_view(&self, expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::StructValueLiteral(fields) => fields
                .iter()
                .any(|field| self.holds_frame_view(&field.value)),
            ExprKind::ArrayValueLiteral(elements) => elements
                .iter()
                .any(|element| self.holds_frame_view(element)),
            ExprKind::OptionSome(inner) => self.holds_frame_view(inner),
            _ => self.frame_view(expr),
        }
    }

    fn check_expr(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Field(base, _) => {
                self.check_expr(base);
            }
            ExprKind::AddressOf(inner)
            | ExprKind::Deref(inner)
            | ExprKind::Not(inner)
            | ExprKind::OptionSome(inner)
            | ExprKind::ErrorUnionOk(inner)
            | ExprKind::ErrorUnionErr(inner) => {
                self.check_expr(inner);
            }
            ExprKind::SliceIndex(base, index) => {
                self.check_expr(base);
                self.check_expr(index);
            }
            ExprKind::SliceRange {
                base, start, end, ..
            } => {
                self.check_expr(base);
                self.check_expr(start);
                if let Some(end) = end {
                    self.check_expr(end);
                }
            }
            ExprKind::Binary(lhs, _, rhs) | ExprKind::Logical(lhs, _, rhs) => {
                self.check_expr(lhs);
                self.check_expr(rhs);
            }
            ExprKind::Call(callee, args) => {
                self.check_expr(callee);
                self.check_call(args);
            }
            _ => {}
        }
    }

    fn check_call(&mut self, args: &[Expr]) {
        for arg in args {
            self.check_expr(arg);
        }
    }

    fn check_place_write(&mut self, target: &Place, span: Span) {
        for projection in &target.projections {
            if let PlaceProjection::Index(index) = projection {
                self.check_expr(index);
            }
        }
        let _ = span;
    }
}

fn expression_root_name(expr: &Expr) -> Option<&str> {
    match &expr.kind {
        ExprKind::Name(name) => Some(name),
        ExprKind::Field(base, _)
        | ExprKind::Deref(base)
        | ExprKind::SliceIndex(base, _)
        | ExprKind::SliceRange { base, .. } => expression_root_name(base),
        _ => None,
    }
}

fn reference_type(ty: &Type) -> bool {
    matches!(ty, Type::Pointer { .. })
}
