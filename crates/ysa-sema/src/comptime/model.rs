use std::collections::HashMap;

use ysa_diagnostics::Span;
use ysa_syntax as syntax;

use crate::{
    AllocatorKind, ContainerId, DeclId, DeclTable, DeclaredModule, Diagnostic, FieldDecl,
    InstantiationKey, LinkDirective, MatchPattern, ModuleKey, ProcHead, RegistrationRequest, Type,
};

#[derive(Clone, Debug, PartialEq, Eq)]
/// A value that exists at compile time inside the comptime interpreter.
pub enum ComptimeValue {
    /// The result of a compile-time operation with no value.
    Unit,
    /// A semantic type value.
    Type(Type),
    /// An allocator policy value.
    Allocator(AllocatorKind),
    /// An enum member name.
    Enum(String),
    /// A link directive value.
    Link(LinkDirective),
    /// A set of link directives.
    LinkSet(Vec<LinkDirective>),
    /// An integer literal value.
    Int(i64),
    /// A boolean value.
    Bool(bool),
    /// A string literal value.
    String(String),
    /// An array of comptime values.
    Array(Vec<ComptimeValue>),
    /// A struct value with named fields.
    StructValue(Vec<(String, ComptimeValue)>),
    /// The `None` member of an option.
    OptionNone,
    /// The `Some` member of an option with its payload.
    OptionSome(Box<ComptimeValue>),
    /// The `ok` member of an error union with its payload.
    ErrorOk(Box<ComptimeValue>),
    /// The `err` member of an error union with its payload.
    ErrorErr(Box<ComptimeValue>),
    /// A tag variant with an optional payload.
    Variant {
        /// The declaring aggregate name, when known.
        type_name: Option<String>,
        /// The variant name.
        name: String,
        /// The variant payload, when present.
        payload: Option<Box<ComptimeValue>>,
    },
    /// A generated struct type produced by a comptime procedure.
    StructLiteral {
        /// The generated field declarations.
        fields: Vec<FieldDecl>,
        /// The generated member items.
        items: Vec<syntax::ItemSyntax>,
        /// The source span of the literal.
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ComptimeStmtIr {
    Assign {
        root: String,
        fields: Vec<String>,
        value: ComptimeExprIr,
    },
    Bind {
        name: String,
        value: ComptimeExprIr,
    },
    Expr(ComptimeExprIr),
    Match {
        span: Span,
        value: ComptimeExprIr,
        arms: Vec<ComptimeMatchArmIr>,
    },
    Return(ComptimeExprIr),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ComptimeMatchArmIr {
    pub(super) pattern: MatchPattern,
    pub(super) guard: Option<(ComptimeExprIr, Span)>,
    pub(super) block: Vec<ComptimeStmtIr>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ComptimeExprIr {
    Assert {
        condition: Box<ComptimeExprIr>,
        condition_span: Span,
        message: Option<Box<ComptimeExprIr>>,
        span: Span,
    },
    Int(i64),
    Bool(bool),
    String(String),
    Array(Vec<ComptimeExprIr>, Span),
    StructValue(Vec<(String, ComptimeExprIr)>, Span),
    OptionNone(Span),
    OptionSome(Box<ComptimeExprIr>, Span),
    Variant {
        type_name: Option<String>,
        name: String,
        payload: Option<Box<ComptimeExprIr>>,
        span: Span,
    },
    Type(ComptimeTypeIr),
    Name(String, Span),
    Field {
        base: Box<ComptimeExprIr>,
        field: String,
        field_span: Span,
        span: Span,
    },
    BuiltinCall {
        builtin: String,
        args: Vec<ComptimeExprIr>,
        span: Span,
    },
    Call {
        callee: Vec<String>,
        args: Vec<ComptimeExprIr>,
        span: Span,
    },
    StructType {
        members: Vec<ComptimeStructMemberIr>,
        span: Span,
    },
    Compare(
        Box<ComptimeExprIr>,
        syntax::BinaryOpSyntax,
        Box<ComptimeExprIr>,
        Span,
    ),
    OrElse(Box<ComptimeExprIr>, Box<ComptimeExprIr>, Span),
    Neg(Box<ComptimeExprIr>),
    Not(Box<ComptimeExprIr>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ComptimeFieldIr {
    pub(super) name: String,
    pub(super) definition_span: Span,
    pub(super) mutable: bool,
    pub(super) ty: ComptimeTypeIr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ComptimeStructMemberIr {
    Field(ComptimeFieldIr),
    Item(syntax::ItemSyntax),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ComptimeTypeIr {
    Resolved(Type),
    Named(String),
    Call {
        callee: Vec<String>,
        args: Vec<ComptimeExprIr>,
        span: Span,
    },
    BuiltinCall {
        builtin: String,
        args: Vec<ComptimeExprIr>,
        span: Span,
    },
    Slice {
        element: Box<ComptimeTypeIr>,
        allocator: Option<Box<ComptimeExprIr>>,
        zero_terminated: bool,
        mutable: bool,
    },
    UnknownArray {
        element: Box<ComptimeTypeIr>,
        allocator: Option<Box<ComptimeExprIr>>,
        zero_terminated: bool,
        mutable: bool,
    },
    FixedArray {
        element: Box<ComptimeTypeIr>,
        len: u64,
    },
    Option(Box<ComptimeTypeIr>),
    ErrorUnion(Box<ComptimeTypeIr>, Box<ComptimeTypeIr>),
    Pointer {
        pointee: Box<ComptimeTypeIr>,
        allocator: Option<Box<ComptimeExprIr>>,
        mutable: bool,
    },
    Proc {
        params: Vec<(String, ComptimeTypeIr)>,
        return_type: Box<ComptimeTypeIr>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ComptimeFrame {
    pub(super) proc_head: ProcHead,
    pub(super) scope_module: ModuleKey,
    pub(super) scope_container_id: ContainerId,
    pub(super) locals: HashMap<String, ComptimeValue>,
    pub(super) local_type_syntaxes: HashMap<String, syntax::TypeSyntax>,
    pub(super) arg_displays: Vec<String>,
    pub(super) call_span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum VmEffect {
    Register(RegistrationRequest),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ComptimeVmResult {
    pub(super) value: ComptimeValue,
    pub(super) effects: Vec<VmEffect>,
}

pub(super) struct ComptimeCall<'a> {
    pub(super) declared: &'a DeclaredModule,
    pub(super) proc_syntax: &'a syntax::ProcSyntax,
    pub(super) proc_head: &'a ProcHead,
    pub(super) caller_module_key: ModuleKey,
    pub(super) args: Vec<ComptimeValue>,
    pub(super) arg_type_syntaxes: Vec<Option<syntax::TypeSyntax>>,
    pub(super) arg_displays: Vec<String>,
    pub(super) call_span: Span,
}

pub(super) struct ComptimeVm<'a, 'b> {
    pub(super) assertion_captures: Option<Vec<(Span, Option<ComptimeValue>)>>,
    pub(super) assertion_stack: Vec<(String, ModuleKey, Span)>,
    pub(super) module_envs: &'a ComptimeModuleEnvs<'a>,
    pub(super) seen_instantiations: &'b mut ComptimeInstantiations,
    pub(super) next_decl_id: &'b mut u32,
    pub(super) next_container_id: &'b mut u32,
    pub(super) diagnostics: &'b mut Vec<Diagnostic>,
}

pub(super) struct ComptimeCollectionCtx<'a, 'b> {
    pub(super) module_envs: &'a ComptimeModuleEnvs<'a>,
    pub(super) current_declared: &'a DeclaredModule,
    pub(super) seen_instantiations: &'b mut ComptimeInstantiations,
    pub(super) next_decl_id: &'b mut u32,
    pub(super) next_container_id: &'b mut u32,
    pub(super) requests: &'b mut Vec<RegistrationRequest>,
    pub(super) diagnostics: &'b mut Vec<Diagnostic>,
}

pub(super) struct RegistrationRequestCollector<'a, 'b> {
    pub(super) ctx: &'a mut ComptimeCollectionCtx<'a, 'b>,
}

#[derive(Clone, Copy)]
/// Source syntax and declarations available to one compile-time module environment.
pub struct ComptimeModuleInput<'a> {
    /// Parsed source syntax for the module.
    pub module: &'a syntax::ModuleSyntax,
    /// Declared semantic headers for the module.
    pub declared: &'a DeclaredModule,
}

#[derive(Clone, Copy)]
pub(super) struct ComptimeProcDef<'a> {
    pub(super) proc_syntax: &'a syntax::ProcSyntax,
    pub(super) proc_head: &'a ProcHead,
    pub(super) declared: &'a DeclaredModule,
}

pub(super) struct ComptimeModuleEnv<'a> {
    pub(super) source: &'a str,
    pub(super) declared: &'a DeclaredModule,
    pub(super) decl_table: DeclTable,
    pub(super) proc_defs: ComptimeProcDefsById<'a>,
}

#[derive(Default)]
pub(super) struct ComptimeProcDefsById<'a> {
    entries: Vec<Option<ComptimeProcDef<'a>>>,
}

impl<'a> ComptimeProcDefsById<'a> {
    pub(super) fn insert(&mut self, decl_id: DeclId, def: ComptimeProcDef<'a>) {
        let index = decl_id.0 as usize;
        if self.entries.len() <= index {
            self.entries.resize(index + 1, None);
        }
        assert!(
            self.entries[index].replace(def).is_none(),
            "comptime invariant violation: duplicate proc definition for declaration id {decl_id:?}"
        );
    }

    pub(super) fn get(&self, decl_id: DeclId) -> Option<ComptimeProcDef<'a>> {
        self.entries.get(decl_id.0 as usize).copied().flatten()
    }
}

#[derive(Clone, Copy)]
pub(super) struct ComptimeInstantiation {
    pub(super) decl_id: DeclId,
    pub(super) container_id: ContainerId,
}

#[derive(Clone, Default)]
pub(super) struct ComptimeInstantiations {
    entries: HashMap<(ModuleKey, InstantiationKey), ComptimeInstantiation>,
}

impl ComptimeInstantiations {
    pub(super) fn contains(&self, module: &ModuleKey, key: &InstantiationKey) -> bool {
        self.entries.contains_key(&(module.clone(), key.clone()))
    }

    pub(super) fn get(
        &self,
        module: &ModuleKey,
        key: &InstantiationKey,
    ) -> Option<ComptimeInstantiation> {
        self.entries.get(&(module.clone(), key.clone())).copied()
    }

    pub(super) fn insert(
        &mut self,
        module: ModuleKey,
        key: InstantiationKey,
        instantiation: ComptimeInstantiation,
    ) {
        self.entries.insert((module, key), instantiation);
    }

    pub(super) fn find_by_identity(
        &self,
        module: &ModuleKey,
        decl_id: DeclId,
    ) -> Option<ComptimeInstantiation> {
        self.entries
            .iter()
            .find_map(|((entry_module, _), instantiation)| {
                (entry_module == module && instantiation.decl_id == decl_id)
                    .then_some(*instantiation)
            })
    }
}

#[derive(Default)]
pub(super) struct ComptimeModuleEnvs<'a> {
    entries: HashMap<ModuleKey, ComptimeModuleEnv<'a>>,
}

impl<'a> ComptimeModuleEnvs<'a> {
    pub(super) fn insert(&mut self, module_key: ModuleKey, env: ComptimeModuleEnv<'a>) {
        self.entries.insert(module_key, env);
    }

    pub(super) fn get(&self, module_key: &ModuleKey) -> Option<&ComptimeModuleEnv<'a>> {
        self.entries.get(module_key)
    }
}
