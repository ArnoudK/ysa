//! Source declarations and lexical lookup available to compile-time evaluation.

use std::collections::{HashMap, HashSet};
use ysa_syntax::{self as syntax, syntax_visit::SyntaxVisitor};

use super::{ComptimeModuleEnv, ComptimeModuleEnvs, ComptimeModuleInput, ComptimeProcDef, model};
use crate::module_identity::resolve_import_target;
use crate::typecheck::syntax_expr_span;
use crate::{
    AggregateType, CanonicalPath, ConstHead, ContainerId, DeclHead, DeclId, DeclInfo, DeclTable,
    DeclaredModule, Diagnostic, ModuleKey, ModuleRoots, ProcHead, Type, Value, collect_decl_table,
};

pub(super) fn build_comptime_module_env<'a>(
    input: ComptimeModuleInput<'a>,
    roots: &ModuleRoots,
    diagnostics: &mut Vec<Diagnostic>,
) -> ComptimeModuleEnv<'a> {
    let mut decl_table =
        collect_decl_table(input.declared.source_heads.iter(), input.declared.module_id);
    let mut const_defs = HashMap::new();
    collect_comptime_const_values(input, roots, &mut decl_table, &mut const_defs, diagnostics);
    let mut proc_defs = model::ComptimeProcDefsById::default();
    collect_comptime_proc_defs(input, &mut proc_defs, diagnostics);

    ComptimeModuleEnv {
        source: &input.module.source,
        declared: input.declared,
        decl_table,
        const_defs,
        proc_defs,
    }
}

struct ComptimeConstValueCollector<'a, 'b> {
    input: ComptimeModuleInput<'a>,
    roots: &'b ModuleRoots,
    heads: &'a [DeclHead],
    matched: HashSet<DeclId>,
    decl_table: &'b mut DeclTable,
    const_defs: &'b mut HashMap<DeclId, &'a syntax::ConstSyntax>,
    diagnostics: &'b mut Vec<Diagnostic>,
}

impl<'a> ComptimeConstValueCollector<'a, '_> {
    fn const_head_for_syntax(&self, item: &syntax::ConstSyntax) -> Option<&'a ConstHead> {
        self.heads.iter().find_map(|head| match head {
            DeclHead::Const(head)
                if head.name == item.name && head.source_name.span == item.name_span =>
            {
                Some(head.as_ref())
            }
            _ => None,
        })
    }

    fn finish(self) {
        for head in self.heads {
            if let DeclHead::Const(head) = head
                && !self.matched.contains(&head.decl_id)
            {
                self.diagnostics.push(Diagnostic::compile_error(
                    format!(
                        "compiler could not associate declaration `{}` with its source syntax",
                        head.name
                    ),
                    Some(head.source_name.span),
                ));
            }
        }
    }
}

impl<'a> SyntaxVisitor<'a> for ComptimeConstValueCollector<'a, '_> {
    // Declarations embedded in type expressions are evaluated during instantiation.
    fn visit_type(&mut self, _: &'a syntax::TypeSyntax) {}

    fn visit_expr(&mut self, expr: &'a syntax::ExprSyntax) {
        if !matches!(expr, syntax::ExprSyntax::StructType(..)) {
            syntax::syntax_visit::walk_expr(self, expr);
        }
    }

    fn visit_const(&mut self, item: &'a syntax::ConstSyntax) {
        let Some(const_head) = self.const_head_for_syntax(item) else {
            self.diagnostics.push(Diagnostic::compile_error(
                format!(
                    "compiler could not associate constant `{}` with its declaration",
                    item.name
                ),
                Some(item.name_span),
            ));
            return;
        };
        self.matched.insert(const_head.decl_id);
        self.const_defs.insert(const_head.decl_id, item);
        if let Some(value) = comptime_decl_const_value(
            &item.value,
            const_head,
            self.input.declared,
            self.roots,
            self.diagnostics,
        ) {
            let ty = match &value {
                Value::Type(ty) => ty.clone(),
                _ => self
                    .decl_table
                    .get_by_id(const_head.decl_id)
                    .map_or(Type::Unknown, |decl| decl.ty.clone()),
            };
            self.decl_table
                .update_value(const_head.decl_id, ty, Some(value));
        }
    }
}

fn collect_comptime_const_values<'a>(
    input: ComptimeModuleInput<'a>,
    roots: &ModuleRoots,
    decl_table: &mut DeclTable,
    const_defs: &mut HashMap<DeclId, &'a syntax::ConstSyntax>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut collector = ComptimeConstValueCollector {
        input,
        roots,
        heads: &input.declared.source_heads,
        matched: HashSet::new(),
        decl_table,
        const_defs,
        diagnostics,
    };
    collector.visit_module(input.module);
    collector.finish();
}

struct ComptimeProcDefCollector<'a, 'b> {
    input: ComptimeModuleInput<'a>,
    heads: &'a [DeclHead],
    matched: HashSet<DeclId>,
    proc_defs: &'b mut model::ComptimeProcDefsById<'a>,
    diagnostics: &'b mut Vec<Diagnostic>,
}

impl<'a> ComptimeProcDefCollector<'a, '_> {
    fn proc_head_for_syntax(&self, item: &syntax::ProcSyntax) -> Option<&'a ProcHead> {
        self.heads.iter().find_map(|head| match head {
            DeclHead::Proc(head)
                if head.name == item.name && head.source_name.span == item.name_span =>
            {
                Some(head.as_ref())
            }
            _ => None,
        })
    }

    fn finish(self) {
        for head in self.heads {
            if let DeclHead::Proc(head) = head
                && !self.matched.contains(&head.decl_id)
            {
                self.diagnostics.push(Diagnostic::compile_error(
                    format!(
                        "compiler could not associate procedure `{}` with its source syntax",
                        head.name
                    ),
                    Some(head.source_name.span),
                ));
            }
        }
    }
}

impl<'a> SyntaxVisitor<'a> for ComptimeProcDefCollector<'a, '_> {
    // Declarations embedded in type expressions are registered during instantiation.
    fn visit_type(&mut self, _: &'a syntax::TypeSyntax) {}

    fn visit_proc(&mut self, item: &'a syntax::ProcSyntax) {
        let Some(proc_head) = self.proc_head_for_syntax(item) else {
            self.diagnostics.push(Diagnostic::compile_error(
                format!(
                    "compiler could not associate procedure `{}` with its declaration",
                    item.name
                ),
                Some(item.name_span),
            ));
            return;
        };
        self.matched.insert(proc_head.decl_id);
        if proc_head.comptime {
            self.proc_defs.insert(
                proc_head.decl_id,
                ComptimeProcDef {
                    proc_syntax: item,
                    proc_head,
                    declared: self.input.declared,
                    lowered_body: std::sync::OnceLock::new(),
                },
            );
        }
    }
}

fn collect_comptime_proc_defs<'a>(
    input: ComptimeModuleInput<'a>,
    proc_defs: &mut model::ComptimeProcDefsById<'a>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut collector = ComptimeProcDefCollector {
        input,
        heads: &input.declared.source_heads,
        matched: HashSet::new(),
        proc_defs,
        diagnostics,
    };
    collector.visit_module(input.module);
    collector.finish();
}

fn comptime_decl_const_value(
    expr: &syntax::ExprSyntax,
    const_head: &ConstHead,
    declared: &DeclaredModule,
    roots: &ModuleRoots,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Value> {
    match expr {
        syntax::ExprSyntax::Call(callee, args, _) => match callee.as_ref() {
            syntax::ExprSyntax::Builtin(builtin) if builtin.name == "import" => {
                let [syntax::ExprSyntax::String(target, span)] = args.as_slice() else {
                    diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
                        "@import",
                        "one string argument",
                        Some(syntax_expr_span(expr)),
                    ));
                    return None;
                };
                let module_key =
                    resolve_import_target(roots, &declared.module_key, target, *span, diagnostics)?;
                let path = CanonicalPath::new(module_key);
                Some(Value::Type(Type::Module(path)))
            }
            syntax::ExprSyntax::Builtin(builtin) if builtin.name == "This" => {
                let ty = this_type_for_container(const_head.container_id, declared)?;
                Some(Value::Type(ty))
            }
            _ => None,
        },
        _ => None,
    }
}

fn this_type_for_container(container_id: ContainerId, declared: &DeclaredModule) -> Option<Type> {
    if container_id == declared.root_container {
        return Some(Type::Module(CanonicalPath::new(
            declared.module_key.clone(),
        )));
    }

    let container = declared
        .containers
        .iter()
        .find(|container| container.container_id == container_id)?;
    let decl_id = container.decl_id?;
    declared.source_heads.iter().find_map(|head| match head {
        DeclHead::Struct(item) if item.decl_id == decl_id => Some(Type::Aggregate(AggregateType {
            decl_id: item.decl_id,
            module_key: Some(item.canonical_path.module.clone()),
            generated_identity: item.generated_identity.clone(),
            name: item.name.clone().into(),
        })),
        DeclHead::Protocol(_) | DeclHead::Const(_) | DeclHead::Proc(_) | DeclHead::Struct(_) => {
            None
        }
    })
}

pub(super) fn resolve_comptime_proc<'a>(
    module_envs: &'a ComptimeModuleEnvs<'a>,
    current_module: &ModuleKey,
    container_id: ContainerId,
    callee: &[String],
) -> Option<&'a ComptimeProcDef<'a>> {
    resolve_comptime_proc_path(
        module_envs,
        current_module,
        container_id,
        callee,
        &mut Vec::new(),
    )
}

/// Resolves `callee` in the scope of `container_id`. `aliases` holds the
/// constants already followed, so an alias cycle resolves to nothing instead
/// of recursing forever.
fn resolve_comptime_proc_path<'a>(
    module_envs: &'a ComptimeModuleEnvs<'a>,
    current_module: &ModuleKey,
    container_id: ContainerId,
    callee: &[String],
    aliases: &mut Vec<CanonicalPath>,
) -> Option<&'a ComptimeProcDef<'a>> {
    let first = callee.first()?;
    let current_env = module_envs.get(current_module)?;
    let mut member_decl = current_env
        .decl_table
        .resolve_in_scope(container_id, first)?;
    if callee.len() == 1 {
        return resolve_comptime_proc_decl(module_envs, current_env, member_decl, aliases);
    }

    let mut current_ty = member_decl
        .const_value
        .as_ref()
        .and_then(|value| match value {
            Value::Type(ty) => Some(ty.clone()),
            _ => None,
        })
        .unwrap_or_else(|| member_decl.ty.clone());
    let mut current_module_key = member_decl.canonical_path.module.clone();
    for segment in &callee[1..] {
        member_decl = match &current_ty {
            Type::Module(path) => module_envs
                .get(&path.module)
                .and_then(|env| env.decl_table.resolve_member(ContainerId(0), segment)),
            Type::Aggregate(aggregate) => {
                let module_key = aggregate.module_key.as_ref()?;
                let env = module_envs.get(module_key)?;
                let decl = env.decl_table.get_by_id(aggregate.decl_id)?;
                env.decl_table.resolve_member(decl.container_id, segment)
            }
            _ => None,
        }?;

        current_module_key = member_decl.canonical_path.module.clone();
        current_ty = member_decl
            .const_value
            .as_ref()
            .and_then(|value| match value {
                Value::Type(ty) => Some(ty.clone()),
                _ => None,
            })
            .unwrap_or_else(|| member_decl.ty.clone());
    }

    let owner = module_envs.get(&current_module_key)?;
    resolve_comptime_proc_decl(module_envs, owner, member_decl, aliases)
}

fn resolve_comptime_proc_decl<'a>(
    module_envs: &'a ComptimeModuleEnvs<'a>,
    owner: &'a ComptimeModuleEnv<'a>,
    decl: &DeclInfo,
    aliases: &mut Vec<CanonicalPath>,
) -> Option<&'a ComptimeProcDef<'a>> {
    match decl.const_value.as_ref() {
        Some(Value::ProcRef {
            canonical_path,
            decl_id,
            ..
        }) => module_envs
            .get(&canonical_path.module)?
            .proc_defs
            .get(*decl_id),
        _ => owner
            .proc_defs
            .get(decl.decl_id)
            .or_else(|| resolve_comptime_proc_alias(module_envs, owner, decl, aliases)),
    }
}

/// A constant whose value names a compile-time procedure, as in
/// `Vec :: std.vec.Vec`, is another name for that procedure.
fn resolve_comptime_proc_alias<'a>(
    module_envs: &'a ComptimeModuleEnvs<'a>,
    owner: &'a ComptimeModuleEnv<'a>,
    decl: &DeclInfo,
    aliases: &mut Vec<CanonicalPath>,
) -> Option<&'a ComptimeProcDef<'a>> {
    let item = owner.const_defs.get(&decl.decl_id)?;
    let target = super::lower_comptime_callee(&item.value)?;
    if aliases.contains(&decl.canonical_path) {
        return None;
    }
    aliases.push(decl.canonical_path.clone());
    resolve_comptime_proc_path(
        module_envs,
        &owner.declared.module_key,
        decl.container_id,
        &target,
        aliases,
    )
}
