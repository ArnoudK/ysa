//! Non-lexical borrow validation over typed procedure bodies.

use std::collections::{BTreeMap, HashMap, HashSet};

use ysa_diagnostics::{BorrowConflict, Diagnostic, Span};
use ysa_syntax::BuiltinKind;

use crate::{Block, Expr, ExprKind, ForSource, Place, PlaceProjection, ProcDecl, Stmt, Type};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum LoanTarget {
    Local(String),
    Storage(Span),
    Parameter(usize),
    External(Span),
}

type Targets = HashSet<LoanTarget>;

#[derive(Clone)]
struct Loan {
    targets: Targets,
    mutable: bool,
    span: Span,
}

pub(crate) fn validate_borrows(proc: &ProcDecl) -> Vec<Diagnostic> {
    BorrowChecker::new(proc).check()
}

struct BorrowChecker<'a> {
    proc: &'a ProcDecl,
    env: HashMap<String, Targets>,
    loans: BTreeMap<String, Loan>,
    remaining_uses: HashMap<String, usize>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> BorrowChecker<'a> {
    fn new(proc: &'a ProcDecl) -> Self {
        let env = proc
            .params
            .iter()
            .enumerate()
            .filter(|(_, param)| reference_type(&param.binding.ty))
            .map(|(index, param)| {
                (
                    param.binding.name.clone(),
                    HashSet::from([LoanTarget::Parameter(index)]),
                )
            })
            .collect();
        let mut remaining_uses = HashMap::new();
        count_block_uses(&proc.body, &mut remaining_uses);
        Self {
            proc,
            env,
            loans: BTreeMap::new(),
            remaining_uses,
            diagnostics: Vec::new(),
        }
    }

    fn check(mut self) -> Vec<Diagnostic> {
        self.check_block(&self.proc.body);
        self.diagnostics
    }

    fn check_block(&mut self, block: &Block) {
        let outer_names = self.env.keys().cloned().collect::<HashSet<_>>();
        let outer_loans = self.loans.keys().cloned().collect::<HashSet<_>>();
        for statement in &block.statements {
            self.check_statement(statement);
            self.expire_loans();
        }
        self.env.retain(|name, _| outer_names.contains(name));
        self.loans.retain(|name, _| outer_loans.contains(name));
    }

    fn check_statement(&mut self, statement: &Stmt) {
        match statement {
            Stmt::Asm(asm) => {
                for operand in &asm.operands {
                    self.check_expr(&operand.value);
                }
            }
            Stmt::Bind { binding, value, .. } => {
                let targets = self.check_expr(value);
                if reference_type(&binding.ty) {
                    if let Some(loan) = Self::loan_for_expr(value, targets.clone()) {
                        self.check_new_loan(&loan, value.span);
                        self.loans.insert(binding.name.clone(), loan);
                    }
                    self.env.insert(binding.name.clone(), targets);
                }
            }
            Stmt::Assign {
                target,
                value,
                span,
            } => {
                let targets = self.check_expr(value);
                self.check_place_write(target, *span);
                self.check_place_indexes(target);
                if target.projections.is_empty() && reference_type(&target.ty) {
                    self.env.insert(target.root.clone(), targets);
                }
            }
            Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    self.check_expr(value);
                }
            }
            Stmt::Give {
                value: Some(value), ..
            } => {
                self.check_expr(value);
            }
            Stmt::Expr(expr) | Stmt::Discard(expr) => {
                self.check_expr(expr);
            }
            Stmt::Defer { block, .. } => self.check_block(block),
            Stmt::Match { value, arms, .. } => {
                self.check_expr(value);
                let env = self.env.clone();
                let loans = self.loans.clone();
                for arm in arms {
                    self.env = env.clone();
                    self.loans = loans.clone();
                    if let Some(guard) = &arm.guard {
                        self.check_expr(guard);
                    }
                    self.check_block(&arm.block);
                }
                self.env = env;
                self.loans = loans;
            }
            Stmt::While(item) => {
                self.check_expr(&item.condition);
                self.check_block(&item.body);
            }
            Stmt::For(item) => {
                match &item.source {
                    ForSource::Slice { value, .. } => {
                        self.check_expr(value);
                    }
                    ForSource::Range { start, end, .. } => {
                        self.check_expr(start);
                        self.check_expr(end);
                    }
                }
                self.check_block(&item.body);
            }
            Stmt::Give { value: None, .. } | Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }

    fn check_expr(&mut self, expr: &Expr) -> Targets {
        let targets = match &expr.kind {
            ExprKind::Name(name) => {
                self.consume_name(name);
                if !reference_type(&expr.ty) {
                    self.check_local_read(name, expr.span);
                }
                self.env.get(name).cloned().unwrap_or_default()
            }
            ExprKind::AddressOf(inner) => self.address_targets(inner),
            ExprKind::Deref(inner)
            | ExprKind::Try(inner)
            | ExprKind::ErrorUnionOk(inner)
            | ExprKind::ErrorUnionErr(inner)
            | ExprKind::OptionSome(inner)
            | ExprKind::Not(inner) => self.check_expr(inner),
            ExprKind::Field(inner, _) => {
                let targets = self.check_expr(inner);
                if reference_type(&expr.ty) && field_reads_through_reference(inner) {
                    HashSet::from([LoanTarget::External(expr.span)])
                } else {
                    targets
                }
            }
            ExprKind::ProtocolObject { object, .. } | ExprKind::ProtocolMethod { object, .. } => {
                self.check_expr(object)
            }
            ExprKind::SliceIndex(base, index) => {
                let targets = self.check_expr(base);
                self.check_expr(index);
                targets
            }
            ExprKind::SliceRange { base, start, end } => {
                let targets = self.check_expr(base);
                self.check_expr(start);
                if let Some(end) = end {
                    self.check_expr(end);
                }
                targets
            }
            ExprKind::Call(callee, args) => self.check_call(expr, callee, args),
            ExprKind::OrElse(left, right)
            | ExprKind::Binary(left, _, right)
            | ExprKind::Logical(left, _, right)
            | ExprKind::Compare(left, _, right) => {
                let mut targets = self.check_expr(left);
                targets.extend(self.check_expr(right));
                targets
            }
            ExprKind::Catch { expr, block, .. } => {
                let targets = self.check_expr(expr);
                self.check_block(block);
                targets
            }
            ExprKind::ArrayValueLiteral(values) => self.check_exprs(values.iter()),
            ExprKind::StructValueLiteral(fields) => {
                self.check_exprs(fields.iter().map(|field| &field.value))
            }
            ExprKind::TagValueLiteral { value, .. } => value
                .as_ref()
                .map_or_else(Targets::new, |value| self.check_expr(value)),
            ExprKind::String(_) if reference_type(&expr.ty) => {
                HashSet::from([LoanTarget::External(expr.span)])
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::String(_)
            | ExprKind::StructTypeLiteral(_)
            | ExprKind::OptionNone
            | ExprKind::InferredMember(_)
            | ExprKind::Builtin(_) => Targets::new(),
        };
        if reference_type(&expr.ty) {
            targets
        } else {
            Targets::new()
        }
    }

    fn check_call(&mut self, expr: &Expr, callee: &Expr, args: &[Expr]) -> Targets {
        self.check_expr(callee);
        let targets = args
            .iter()
            .map(|arg| self.check_expr(arg))
            .collect::<Vec<_>>();
        let memory_copy = matches!(
            &callee.kind,
            ExprKind::Builtin(BuiltinKind::MemCopy | BuiltinKind::MemCopyN)
        );
        for left in 0..args.len() {
            if !reference_type(&args[left].ty) {
                continue;
            }
            for right in left + 1..args.len() {
                if memory_copy
                    || targets[left].is_disjoint(&targets[right])
                    || (!mutable_reference(&args[left].ty) && !mutable_reference(&args[right].ty))
                {
                    continue;
                }
                self.diagnostics.push(Diagnostic::borrow_conflict(
                    BorrowConflict::Arguments(left + 1, right + 1),
                    args[left].span,
                    args[right].span,
                ));
            }
        }
        let mut result = Targets::new();
        if reference_type(&expr.ty) {
            for target in targets {
                result.extend(target);
            }
            if result.is_empty() {
                result.insert(LoanTarget::External(expr.span));
            }
        }
        result
    }

    fn check_exprs<'b>(&mut self, exprs: impl IntoIterator<Item = &'b Expr>) -> Targets {
        let mut targets = Targets::new();
        for expr in exprs {
            targets.extend(self.check_expr(expr));
        }
        targets
    }

    fn address_targets(&mut self, inner: &Expr) -> Targets {
        match &inner.kind {
            ExprKind::Name(name) => {
                self.consume_name(name);
                HashSet::from([LoanTarget::Local(name.clone())])
            }
            ExprKind::Field(base, _) | ExprKind::Deref(base) => self.check_expr(base),
            ExprKind::SliceIndex(base, index) => {
                let targets = self.check_expr(base);
                self.check_expr(index);
                targets
            }
            _ => HashSet::from([LoanTarget::Storage(inner.span)]),
        }
    }

    fn loan_for_expr(expr: &Expr, targets: Targets) -> Option<Loan> {
        let borrowed = matches!(
            expr.kind,
            ExprKind::AddressOf(_) | ExprKind::SliceRange { .. } | ExprKind::Name(_)
        );
        (borrowed && !targets.is_empty()).then(|| Loan {
            targets,
            mutable: mutable_reference(&expr.ty),
            span: expr.span,
        })
    }

    fn check_new_loan(&mut self, loan: &Loan, span: Span) {
        for (holder, existing) in &self.loans {
            if loan.targets.is_disjoint(&existing.targets) || (!loan.mutable && !existing.mutable) {
                continue;
            }
            self.diagnostics.push(Diagnostic::borrow_conflict(
                BorrowConflict::Overlap {
                    holder: holder.clone(),
                    new_is_mutable: loan.mutable,
                },
                existing.span,
                span,
            ));
        }
    }

    fn check_place_write(&mut self, target: &Place, span: Span) {
        self.consume_name(&target.root);
        if target
            .projections
            .iter()
            .any(|projection| matches!(projection, PlaceProjection::Deref))
            && self.loans.contains_key(&target.root)
        {
            return;
        }
        let local = LoanTarget::Local(target.root.clone());
        for (holder, loan) in &self.loans {
            if loan.targets.contains(&local) {
                self.diagnostics.push(Diagnostic::borrow_conflict(
                    BorrowConflict::Write {
                        owner: target.root.clone(),
                        holder: holder.clone(),
                    },
                    loan.span,
                    span,
                ));
            }
        }
    }

    fn check_local_read(&mut self, name: &str, span: Span) {
        let local = LoanTarget::Local(name.to_string());
        for (holder, loan) in &self.loans {
            if loan.mutable && loan.targets.contains(&local) {
                self.diagnostics.push(Diagnostic::borrow_conflict(
                    BorrowConflict::Read {
                        owner: name.to_string(),
                        holder: holder.clone(),
                    },
                    loan.span,
                    span,
                ));
            }
        }
    }

    fn check_place_indexes(&mut self, target: &Place) {
        for projection in &target.projections {
            if let PlaceProjection::Index(index) = projection {
                self.check_expr(index);
            }
        }
    }

    fn consume_name(&mut self, name: &str) {
        if let Some(remaining) = self.remaining_uses.get_mut(name) {
            *remaining = remaining.saturating_sub(1);
        }
    }

    fn expire_loans(&mut self) {
        self.loans
            .retain(|holder, _| self.remaining_uses.get(holder).copied().unwrap_or(0) > 0);
    }
}

fn mutable_reference(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Pointer { mutable: true, .. }
            | Type::Slice { mutable: true, .. }
            | Type::UnknownArray { mutable: true, .. }
    )
}

fn reference_type(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Pointer { .. }
            | Type::Slice { .. }
            | Type::UnknownArray { .. }
            | Type::DynamicProtocol(_)
    )
}

fn field_reads_through_reference(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Deref(_) => true,
        ExprKind::Field(base, _) => field_reads_through_reference(base),
        _ => reference_type(&expr.ty),
    }
}

fn count_block_uses(block: &Block, counts: &mut HashMap<String, usize>) {
    for statement in &block.statements {
        match statement {
            Stmt::Bind { value, .. } => count_expr_uses(value, counts),
            Stmt::Assign { target, value, .. } => {
                *counts.entry(target.root.clone()).or_default() += 1;
                for projection in &target.projections {
                    if let PlaceProjection::Index(index) = projection {
                        count_expr_uses(index, counts);
                    }
                }
                count_expr_uses(value, counts);
            }
            Stmt::Match { value, arms, .. } => {
                count_expr_uses(value, counts);
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        count_expr_uses(guard, counts);
                    }
                    count_block_uses(&arm.block, counts);
                }
            }
            Stmt::For(item) => {
                match &item.source {
                    ForSource::Slice { value, .. } => count_expr_uses(value, counts),
                    ForSource::Range { start, end, .. } => {
                        count_expr_uses(start, counts);
                        count_expr_uses(end, counts);
                    }
                }
                count_block_uses(&item.body, counts);
            }
            Stmt::While(item) => {
                count_expr_uses(&item.condition, counts);
                count_block_uses(&item.body, counts);
            }
            Stmt::Defer { block, .. } => count_block_uses(block, counts),
            Stmt::Give { value, .. } | Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    count_expr_uses(value, counts);
                }
            }
            Stmt::Asm(asm) => {
                for operand in &asm.operands {
                    count_expr_uses(&operand.value, counts);
                }
            }
            Stmt::Discard(expr) | Stmt::Expr(expr) => count_expr_uses(expr, counts),
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
}

fn count_expr_uses(expr: &Expr, counts: &mut HashMap<String, usize>) {
    match &expr.kind {
        ExprKind::Name(name) => *counts.entry(name.clone()).or_default() += 1,
        ExprKind::AddressOf(inner)
        | ExprKind::Deref(inner)
        | ExprKind::Field(inner, _)
        | ExprKind::Try(inner)
        | ExprKind::ErrorUnionOk(inner)
        | ExprKind::ErrorUnionErr(inner)
        | ExprKind::OptionSome(inner)
        | ExprKind::Not(inner) => count_expr_uses(inner, counts),
        ExprKind::ProtocolObject { object, .. } | ExprKind::ProtocolMethod { object, .. } => {
            count_expr_uses(object, counts);
        }
        ExprKind::SliceIndex(base, index) => {
            count_expr_uses(base, counts);
            count_expr_uses(index, counts);
        }
        ExprKind::SliceRange { base, start, end } => {
            count_expr_uses(base, counts);
            count_expr_uses(start, counts);
            if let Some(end) = end {
                count_expr_uses(end, counts);
            }
        }
        ExprKind::Call(callee, args) => {
            count_expr_uses(callee, counts);
            for arg in args {
                count_expr_uses(arg, counts);
            }
        }
        ExprKind::OrElse(left, right)
        | ExprKind::Binary(left, _, right)
        | ExprKind::Logical(left, _, right)
        | ExprKind::Compare(left, _, right) => {
            count_expr_uses(left, counts);
            count_expr_uses(right, counts);
        }
        ExprKind::Catch { expr, block, .. } => {
            count_expr_uses(expr, counts);
            count_block_uses(block, counts);
        }
        ExprKind::ArrayValueLiteral(values) => {
            for value in values {
                count_expr_uses(value, counts);
            }
        }
        ExprKind::StructValueLiteral(fields) => {
            for field in fields {
                count_expr_uses(&field.value, counts);
            }
        }
        ExprKind::TagValueLiteral { value, .. } => {
            if let Some(value) = value {
                count_expr_uses(value, counts);
            }
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::StructTypeLiteral(_)
        | ExprKind::OptionNone
        | ExprKind::InferredMember(_)
        | ExprKind::Builtin(_) => {}
    }
}
