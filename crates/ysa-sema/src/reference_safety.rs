//! Reference-lifetime and allocation-invalidation analysis over typed modules.

use std::collections::HashMap;

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax::BuiltinKind;

use crate::{Block, Decl, Expr, ExprKind, ForSource, Place, PlaceProjection, ProcDecl, Stmt, Type};

/// Validates reference lifetimes and allocator invalidation for every module.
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
            let mut analyzer = SafetyAnalyzer::new(proc);
            analyzer.check_block(&proc.body);
            diagnostics.extend(analyzer.diagnostics);
            for diagnostic in crate::reference_borrows::validate_borrows(proc) {
                diagnostics
                    .push(diagnostic.with_source_path(source_path.clone().unwrap_or_default()));
            }
        }
        for diagnostic in &mut diagnostics {
            if diagnostic.source_path.is_none() {
                diagnostic.source_path.clone_from(&source_path);
            }
        }
    }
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
    /// Names whose referenced storage has been invalidated.
    invalidated: HashMap<String, (String, Span)>,
    /// Root names whose storage an inline-assembly statement wrote; assembly
    /// is the same external-contract boundary as FFI, so pointers minted
    /// there may escape the frame.
    asm_written: std::collections::HashSet<String>,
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
            invalidated: HashMap::new(),
            asm_written: std::collections::HashSet::new(),
            diagnostics: Vec::new(),
        }
    }

    fn check_block(&mut self, block: &Block) {
        let outer_references = self.references.clone();
        let outer_invalidated = self.invalidated.keys().cloned().collect::<Vec<_>>();
        for statement in &block.statements {
            self.check_statement(statement);
        }
        self.references
            .retain(|name| outer_references.contains(name));
        // Invalidation inside a nested scope does not outlive it.
        for name in outer_invalidated {
            self.invalidated.remove(&name);
        }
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
                // A plain-name copy aliases the same storage.
                if let ExprKind::Name(source) = &value.kind {
                    let root = self.canonical_root(source);
                    self.alias_roots.insert(binding.name.clone(), root);
                }
                if reference_type(&binding.ty) {
                    self.references.insert(binding.name.clone());
                } else if value.ty == binding.ty {
                    self.clear_invalidation(&binding.name);
                }
            }
            Stmt::Assign {
                target,
                value,
                span,
            } => {
                self.check_expr(value);
                self.check_place_write(target, *span);
            }
            Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    self.check_returned_reference(value);
                    self.check_expr(value);
                }
            }
            Stmt::Give { value, .. } => {
                self.check_expr(value);
            }
            Stmt::Expr(expr) | Stmt::Discard(expr) => self.check_expr(expr),
            Stmt::Defer { block, .. } => self.check_block(block),
            Stmt::Match { value, arms, .. } => {
                self.check_expr(value);
                let before_match = self.invalidated.clone();
                let mut after_match = before_match.clone();
                for arm in arms {
                    // Analyze each arm from the same incoming state. An
                    // invalidation in one arm must not affect a sibling arm,
                    // but it can make a later use after the match invalid.
                    self.invalidated.clone_from(&before_match);
                    // Pattern bindings introduce fresh storage views; a name
                    // bound by the pattern must not inherit invalidation from
                    // a previous loop iteration over the same arm.
                    let mut bound = Vec::new();
                    collect_pattern_bindings(&arm.pattern, &mut bound);
                    for name in &bound {
                        self.invalidated.remove(name);
                    }
                    if let Some(guard) = &arm.guard {
                        self.check_expr(guard);
                    }
                    self.check_block(&arm.block);
                    for name in &bound {
                        self.invalidated.remove(name);
                    }
                    if !block_guarantees_exit(&arm.block) {
                        after_match.extend(self.invalidated.clone());
                    }
                }
                self.invalidated = after_match;
            }
            Stmt::While(item) => {
                self.check_expr(&item.condition);
                self.check_loop_body(&item.body);
            }
            Stmt::For(item) => {
                match &item.source {
                    ForSource::Slice { value, .. } => self.check_expr(value),
                    ForSource::Range { start, end, .. } => {
                        self.check_expr(start);
                        self.check_expr(end);
                    }
                }
                self.check_loop_body(&item.body);
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }

    fn check_loop_body(&mut self, block: &Block) {
        // Checking the body twice models the next loop iteration: invalidations
        // recorded by the first pass are visible to the second pass, which
        // flags reads that only a later iteration could observe. Pattern and
        // binding re-introductions inside the body clear their own names.
        self.check_block(block);
        self.check_block(block);
    }

    fn check_returned_reference(&mut self, value: &Expr) {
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
                            value.span,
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
                            value.span,
                            Some(value.span),
                        ));
                }
            }
            _ => {}
        }
    }

    fn check_expr(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Name(name) => {
                if let Some((operation, invalidated_at)) = self.invalidated.get(name) {
                    self.diagnostics.push(Diagnostic::use_after_invalidation(
                        operation.clone(),
                        *invalidated_at,
                        Some(expr.span),
                    ));
                }
            }
            ExprKind::Field(base, _) => {
                self.field_read_through_reference(base, expr);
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
            ExprKind::Binary(lhs, _, rhs) => {
                self.check_expr(lhs);
                self.check_expr(rhs);
            }
            ExprKind::Call(callee, args) => {
                self.check_call(expr, callee, args);
            }
            _ => {}
        }
    }

    fn check_call(&mut self, expr: &Expr, callee: &Expr, args: &[Expr]) {
        // Check arguments first so the invalidating call's own operand is not
        // reported as a use of the storage it invalidates.
        for arg in args {
            self.check_expr(arg);
        }
        self.check_allocator_call(expr, callee, args);
    }

    /// Detects `alloc.free(x)` / `alloc.realloc(x, ..)` and marks every
    /// reference aliasing `x` as invalidated.
    fn check_allocator_call(&mut self, _expr: &Expr, callee: &Expr, args: &[Expr]) {
        if let Some(operation) = allocator_operation(callee) {
            // Allocator builtins carry `(allocator, value)`; the freed or
            // reallocated reference is the second argument.
            if let Some(target) = args.get(1)
                && let Some(name) = place_root_name(target)
            {
                let root = self.canonical_root(&name);
                for alias in self.storage_aliases(&root) {
                    self.invalidated
                        .insert(alias, (operation.to_string(), callee.span));
                }
            }
        } else if matches!(callee.kind, ExprKind::Builtin(BuiltinKind::GcSpawn)) {
            // A thread entry whose result is a reference can leak frame
            // storage out of the spawning frame, so a frame address handed
            // directly as the transferred value cannot be validated.
            // `worker.ty` may be a ProcRef const value whose type is a
            // procedure; also treat unresolved proc values as returning.

            // Scan transferred arguments (receiver and entry proc come
            // first). A frame address handed to a worker whose entry returns
            // a reference cannot be validated against the spawn contract.
            if let Some(data) = args.get(2) {
                let is_frame_address = matches!(&data.kind,
                    ExprKind::AddressOf(inner) if matches!(inner.kind, ExprKind::Name(_)));
                if is_frame_address {
                    self.diagnostics
                        .push(Diagnostic::invalid_reference_lifetime(
                            "cannot transfer an address into the current frame to a thread"
                                .to_string(),
                            data.span,
                            Some(data.span),
                        ));
                }
            }
        }
    }

    /// Returns every name that aliases `root`, including `root` itself.
    fn storage_aliases(&self, root: &str) -> Vec<String> {
        let mut names = vec![root.to_string()];
        for (alias, target) in &self.alias_roots {
            if target == root && alias != root {
                names.push(alias.clone());
            }
        }
        names
    }

    fn check_place_write(&mut self, target: &Place, span: Span) {
        if target.projections.is_empty() {
            self.clear_invalidation(&target.root);
        }
        for projection in &target.projections {
            if let PlaceProjection::Index(index) = projection {
                self.check_expr(index);
            }
        }
        let _ = span;
    }

    fn clear_invalidation(&mut self, name: &str) {
        self.invalidated.remove(name);
    }
}

fn block_guarantees_exit(block: &Block) -> bool {
    block.statements.iter().any(|statement| match statement {
        Stmt::Return { .. } | Stmt::Give { .. } => true,
        Stmt::Match { arms, .. } => {
            !arms.is_empty() && arms.iter().all(|arm| block_guarantees_exit(&arm.block))
        }
        _ => false,
    })
}
/// Returns `"free"` or `"realloc"` when `callee` invokes an allocator method
/// that invalidates existing references.
fn allocator_operation(callee: &Expr) -> Option<&'static str> {
    match &callee.kind {
        // Method-form calls (`allocator.free(items)`).
        ExprKind::Field(_, field) => match field.as_str() {
            "free" => Some("free"),
            "realloc" => Some("realloc"),
            _ => None,
        },
        // Builtin-form calls lowered from method syntax.
        ExprKind::Builtin(BuiltinKind::AllocatorFree) => Some("free"),
        ExprKind::Builtin(BuiltinKind::AllocatorRealloc) => Some("realloc"),
        _ => None,
    }
}

/// Returns the root name of a place-like expression, when it has one.
fn place_root_name(expr: &Expr) -> Option<String> {
    match &expr.kind {
        ExprKind::Name(name) => Some(name.clone()),
        _ => None,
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

/// Returns whether `ty` contains any reference component.
fn type_contains_reference(ty: &Type) -> bool {
    match ty {
        Type::Pointer { .. } => true,
        Type::Slice { element, .. } | Type::UnknownArray { element, .. } => {
            matches!(element.as_ref(), Type::Pointer { .. })
        }
        _ => false,
    }
}

fn reference_type(ty: &Type) -> bool {
    matches!(ty, Type::Pointer { .. })
}

/// Resolves an alias chain to its canonical storage root.
fn field_reads_through_reference(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Deref(_) => true,
        ExprKind::Field(base, _) => field_reads_through_reference(base),
        _ => type_contains_reference(&expr.ty),
    }
}

impl SafetyAnalyzer<'_> {
    /// Reading through a field projection that traverses a reference reads the
    /// referenced storage; flag invalidated roots.
    fn field_read_through_reference(&mut self, base: &Expr, expr: &Expr) {
        if field_reads_through_reference(expr)
            && let ExprKind::Name(name) = &base.kind
            && let Some((operation, invalidated_at)) = self.invalidated.get(name.as_str())
        {
            self.diagnostics.push(Diagnostic::use_after_invalidation(
                operation.clone(),
                *invalidated_at,
                Some(expr.span),
            ));
        }
        self.check_expr(base);
    }
}

/// Collects every name introduced by one match pattern, recursively.
fn collect_pattern_bindings(pattern: &crate::MatchPattern, out: &mut Vec<String>) {
    match pattern {
        crate::MatchPattern::Binding(binding) => out.push(binding.name.clone()),
        crate::MatchPattern::TagVariant {
            payload: Some(payload),
            ..
        } => collect_pattern_bindings(payload, out),
        crate::MatchPattern::OptionSome { payload, .. } => {
            collect_pattern_bindings(payload, out);
        }
        crate::MatchPattern::Struct { fields, .. } => {
            for field in fields {
                collect_pattern_bindings(&field.pattern, out);
            }
        }
        _ => {}
    }
}
