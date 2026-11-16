use super::{
    AggregateKey, AggregateKind, BasicBlockId, Block, Constant, Expr, FunctionId, HashMap, Local,
    LocalId, MirLowerError, Place, Projection, Span, Statement, Terminator, Type, try_index_u32,
};

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct FunctionIds {
    by_key: HashMap<FunctionKey, FunctionId>,
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct FunctionKey {
    module_id: ysa_sema::ModuleId,
    decl_id: ysa_sema::DeclId,
    instantiation: Option<std::sync::Arc<str>>,
}

#[derive(Clone, Copy)]
pub(super) struct RuntimeProc<'a> {
    pub(super) module_id: ysa_sema::ModuleId,
    pub(super) proc: &'a std::sync::Arc<ysa_sema::ProcDecl>,
    pub(super) export: Option<&'a ysa_sema::ExportDecl>,
}

impl FunctionIds {
    pub(super) fn for_proc_index(
        procs: &[RuntimeProc<'_>],
        source_path: Option<&str>,
    ) -> Result<Self, MirLowerError> {
        let mut by_key = HashMap::new();
        for (index, proc) in procs.iter().enumerate() {
            let function_id = FunctionId(try_index_u32(
                index,
                "MIR function arena",
                source_path,
                Some(proc.proc.source_name.span),
                Some(proc.proc.canonical_path.mangle().as_str()),
            )?);
            let instantiation = proc.proc.canonical_path.instantiation.clone();
            by_key.insert(
                FunctionKey {
                    module_id: proc.module_id,
                    decl_id: proc.proc.decl_id,
                    instantiation: instantiation.clone(),
                },
                function_id,
            );
            if let Some(origin_decl_id) = proc.proc.origin_decl_id {
                by_key.insert(
                    FunctionKey {
                        module_id: proc.module_id,
                        decl_id: origin_decl_id,
                        instantiation,
                    },
                    function_id,
                );
            }
        }
        Ok(Self { by_key })
    }

    pub(super) fn get_proc(
        &self,
        module_id: ysa_sema::ModuleId,
        decl_id: ysa_sema::DeclId,
        instantiation: Option<&std::sync::Arc<str>>,
    ) -> Option<FunctionId> {
        self.by_key
            .get(&FunctionKey {
                module_id,
                decl_id,
                instantiation: instantiation.cloned(),
            })
            .copied()
    }

    pub(super) fn get_resolved(&self, resolved: &ysa_sema::ResolvedName) -> Option<FunctionId> {
        let decl_id = resolved.decl_id?;
        let instantiation = resolved
            .canonical_path
            .as_ref()
            .and_then(|path| path.instantiation.as_ref());
        self.get_proc(resolved.definition_module_id, decl_id, instantiation)
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct LocalIds {
    by_name: HashMap<String, LocalId>,
}

impl LocalIds {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn insert(&mut self, name: String, id: LocalId) {
        self.by_name.insert(name, id);
    }

    pub(super) fn get(&self, name: &str) -> Option<LocalId> {
        self.by_name.get(name).copied()
    }
}

pub(super) fn proc_ref_constant_from_expr(
    expr: &Expr,
    function_ids: &FunctionIds,
) -> Option<Constant> {
    match expr.const_value.as_ref()? {
        ysa_sema::Value::ProcRef {
            canonical_path,
            module_id,
            decl_id,
            ty,
        } => function_ids
            .get_proc(*module_id, *decl_id, canonical_path.instantiation.as_ref())
            .map(|function| Constant::ProcRef {
                function,
                ty: ty.clone(),
            }),
        _ => None,
    }
}

pub(super) fn place_with_projection(mut place: Place, projection: Projection) -> Place {
    place.projections.push(projection);
    place
}

pub(super) fn place_clone_with_projection(place: &Place, projection: Projection) -> Place {
    let mut place = place.clone();
    place.projections.push(projection);
    place
}

#[derive(Debug)]
pub(super) struct BasicBlockDraft {
    pub(super) statements: Vec<Statement>,
    pub(super) terminator: Option<Terminator>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct StructLoweringInfo {
    pub(super) name: String,
    pub(super) kind: AggregateKind,
    pub(super) field_names: Vec<String>,
    pub(super) field_types: Vec<Type>,
    pub(super) field_indices: HashMap<String, u32>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct StructLoweringTable {
    by_key: HashMap<AggregateKey, StructLoweringInfo>,
    generated: HashMap<ysa_sema::CanonicalPath, AggregateKey>,
}

impl StructLoweringTable {
    pub(super) fn insert(
        &mut self,
        key: AggregateKey,
        generated_identity: Option<ysa_sema::CanonicalPath>,
        info: StructLoweringInfo,
    ) {
        if let Some(identity) = generated_identity {
            self.generated.insert(identity, key.clone());
        }
        self.by_key.insert(key, info);
    }

    pub(super) fn get(&self, aggregate: &ysa_sema::AggregateType) -> Option<&StructLoweringInfo> {
        if let Some(key) = aggregate.resolved_key()
            && let Some(info) = self.by_key.get(&key)
        {
            return Some(info);
        }
        if let Some(identity) = aggregate.generated_identity.as_ref()
            && let Some(key) = self.generated.get(identity)
            && let Some(info) = self.by_key.get(key)
        {
            return Some(info);
        }
        let mut matches = self.by_key.values().filter(|info| {
            info.name == aggregate.name.as_ref()
                || aggregate
                    .name
                    .rsplit_once('.')
                    .is_some_and(|(_, name)| info.name == name)
        });
        let info = matches.next()?;
        matches.next().is_none().then_some(info)
    }

    pub(super) fn entries(&self) -> impl Iterator<Item = (&AggregateKey, &StructLoweringInfo)> {
        self.by_key.iter()
    }
}

pub(super) struct FunctionLowerer<'sema, 'context> {
    pub(super) source_path: Option<&'context str>,
    pub(super) function: &'context str,
    pub(super) struct_info: &'sema StructLoweringTable,
    pub(super) gc_enabled_procs: &'sema [bool],
    pub(super) runtime_proc_param_types: &'sema [std::sync::Arc<[Type]>],
    pub(super) function_ids: &'sema FunctionIds,
    pub(super) return_type: Type,
    pub(super) locals: Vec<Local>,
    pub(super) blocks: Vec<BasicBlockDraft>,
    pub(super) defer_scopes: Vec<Vec<(&'sema Block, bool)>>,
    pub(super) loop_targets: Vec<LoopTarget>,
    pub(super) assertion_captures: Option<Vec<crate::AssertionCapture>>,
}

impl FunctionLowerer<'_, '_> {
    pub(super) fn error(&self, span: Option<Span>, message: impl Into<String>) -> MirLowerError {
        super::lower_error(self.source_path, span, Some(self.function), message)
    }

    pub(super) fn index_u32(
        &self,
        index: usize,
        arena: &str,
        span: Option<Span>,
    ) -> Result<u32, MirLowerError> {
        try_index_u32(index, arena, self.source_path, span, Some(self.function))
    }
}

#[derive(Clone, Copy)]
pub(super) struct GiveTarget {
    pub(super) local: LocalId,
    pub(super) block: BasicBlockId,
    pub(super) defer_depth: usize,
}

#[derive(Clone)]
pub(super) struct LoopTarget {
    pub(super) label: Option<String>,
    pub(super) break_block: BasicBlockId,
    pub(super) continue_block: BasicBlockId,
    pub(super) defer_depth: usize,
}

#[derive(Clone, Copy)]
pub(super) struct ForRangeLowering<'a> {
    pub(super) statement: &'a ysa_sema::ForStmt,
    pub(super) start: &'a Expr,
    pub(super) end: &'a Expr,
    pub(super) inclusive: bool,
    pub(super) ty: &'a Type,
}

pub(super) struct PayloadSwitchLowering<'a> {
    pub(super) span: Span,
    pub(super) source: &'a Expr,
    pub(super) payload_ty: Type,
    pub(super) payload_field: u32,
    pub(super) source_description: &'a str,
}

pub(super) struct CatchOperandLowering<'a> {
    pub(super) span: Span,
    pub(super) source: &'a Expr,
    pub(super) binding: Option<&'a ysa_sema::Binding>,
    pub(super) block: &'a Block,
    pub(super) payload_ty: Type,
}
