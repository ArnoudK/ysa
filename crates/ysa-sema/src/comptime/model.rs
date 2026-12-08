use std::{collections::HashMap, sync::OnceLock};

use ysa_diagnostics::Span;
use ysa_syntax as syntax;

use crate::{
    AggregateKey, AggregateType, ContainerId, DeclId, DeclTable, DeclaredModule, Diagnostic,
    FieldDecl, LinkDirective, MatchPattern, ModuleKey, ProcHead, RegistrationRequest, StructDecl,
    Type,
};

#[derive(Clone, Debug, PartialEq, Eq)]
/// A value that exists at compile time inside the comptime interpreter.
pub enum ComptimeValue {
    /// The result of a compile-time operation with no value.
    Unit,
    /// A semantic type value.
    Type(Type),
    /// An enum member name.
    Enum(String),
    /// A link directive value.
    Link(LinkDirective),
    /// A set of link directives.
    LinkSet(Vec<LinkDirective>),
    /// An integer with its semantic width and signedness.
    Int {
        /// Signed value, or the raw bits of an unsigned 64-bit value.
        value: i64,
        /// `ConstInt` for an untyped literal; otherwise the declared integer type.
        ty: Type,
    },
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
    /// A typed error union containing an error or successful payload.
    ErrorUnion {
        /// The complete error-union type.
        ty: Type,
        /// Whether the value belongs to the error branch.
        is_error: bool,
        /// The error or successful payload.
        value: Box<ComptimeValue>,
    },
    /// A tag variant with an optional payload.
    Variant {
        /// Resolved identity of the declaring tag.
        tag: AggregateType,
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

impl ComptimeValue {
    /// Creates an untyped integer literal.
    #[must_use]
    pub const fn integer(value: i64) -> Self {
        Self::Int {
            value,
            ty: Type::ConstInt,
        }
    }

    /// Returns the integer storage value, when this value is an integer.
    #[must_use]
    pub const fn as_integer(&self) -> Option<i64> {
        match self {
            Self::Int { value, .. } => Some(*value),
            _ => None,
        }
    }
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
        ty: Option<ComptimeTypeIr>,
        value: ComptimeExprIr,
    },
    Defer {
        span: Span,
        error_only: bool,
        block: Vec<ComptimeStmtIr>,
    },
    Expr(ComptimeExprIr),
    Give(Option<ComptimeExprIr>),
    Match {
        span: Span,
        value: ComptimeExprIr,
        arms: Vec<ComptimeMatchArmIr>,
    },
    Return(Option<ComptimeExprIr>),
    Loop(Box<ComptimeLoopIr>),
    Break {
        label: Option<String>,
        span: Span,
    },
    Continue {
        label: Option<String>,
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ComptimeLoopIr {
    pub(super) span: Span,
    pub(super) label: Option<String>,
    pub(super) bindings: Vec<String>,
    pub(super) source: ComptimeLoopSourceIr,
    pub(super) body: Vec<ComptimeStmtIr>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ComptimeLoopSourceIr {
    While(Box<ComptimeExprIr>),
    Values(Box<ComptimeExprIr>),
    Range {
        start: Box<ComptimeExprIr>,
        end: Box<ComptimeExprIr>,
        inclusive: bool,
    },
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
    StructValue(ComptimeTypeIr, Vec<(String, ComptimeExprIr)>, Span),
    OptionNone(Span),
    OptionSome(Box<ComptimeExprIr>, Span),
    Variant {
        owner: Box<ComptimeExprIr>,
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
        crate::CompareOp,
        Box<ComptimeExprIr>,
        Span,
    ),
    Binary(
        Box<ComptimeExprIr>,
        crate::BinaryOp,
        Box<ComptimeExprIr>,
        Span,
    ),
    OrElse(Box<ComptimeExprIr>, Box<ComptimeExprIr>, Span),
    Logical(
        Box<ComptimeExprIr>,
        syntax::LogicalOpSyntax,
        Box<ComptimeExprIr>,
        Span,
    ),
    Try(Box<ComptimeExprIr>, Span),
    Catch {
        value: Box<ComptimeExprIr>,
        binding: Option<String>,
        block: Vec<ComptimeStmtIr>,
        span: Span,
    },
    Neg(Box<ComptimeExprIr>, Span),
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
        zero_terminated: bool,
        mutable: bool,
    },
    UnknownArray {
        element: Box<ComptimeTypeIr>,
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
    pub(super) arg_keys: Vec<super::identity::ComptimeArgKey>,
    pub(super) call_span: Span,
    pub(super) give_type: Option<Type>,
    pub(super) loop_path: Vec<(Span, usize)>,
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
    pub(super) lowered_body: &'a OnceLock<Option<Vec<ComptimeStmtIr>>>,
    pub(super) caller_module_key: ModuleKey,
    pub(super) args: Vec<ComptimeValue>,
    pub(super) arg_type_syntaxes: Vec<Option<syntax::TypeSyntax>>,
    pub(super) arg_displays: Vec<String>,
    pub(super) arg_keys: Vec<super::identity::ComptimeArgKey>,
    pub(super) call_span: Span,
}

pub(super) struct ComptimeVm<'a, 'b> {
    /// All generated declarations belong to the module that applies this VM's effects.
    pub(super) registration_module: ModuleKey,
    pub(super) remaining_loop_iterations: usize,
    pub(super) call_depth: usize,
    pub(super) generated_declaration: bool,
    pub(super) assertion_captures: Option<Vec<(Span, Option<ComptimeValue>)>>,
    pub(super) assertion_stack: Vec<(String, ModuleKey, Span)>,
    pub(super) const_stack: Vec<(ModuleKey, DeclId)>,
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

#[derive(Clone, Copy)]
/// Source syntax and declarations available to one compile-time module environment.
pub struct ComptimeModuleInput<'a> {
    /// Parsed source syntax for the module.
    pub module: &'a syntax::ModuleSyntax,
    /// Declared semantic headers for the module.
    pub declared: &'a DeclaredModule,
}

pub(super) struct ComptimeProcDef<'a> {
    pub(super) proc_syntax: &'a syntax::ProcSyntax,
    pub(super) proc_head: &'a ProcHead,
    pub(super) declared: &'a DeclaredModule,
    // The environment borrows immutable syntax, so replacing its revision also replaces this cache.
    pub(super) lowered_body: OnceLock<Option<Vec<ComptimeStmtIr>>>,
}

pub(super) struct ComptimeModuleEnv<'a> {
    pub(super) source: &'a str,
    pub(super) declared: &'a DeclaredModule,
    pub(super) decl_table: DeclTable,
    pub(super) const_defs: HashMap<DeclId, &'a syntax::ConstSyntax>,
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
            self.entries.resize_with(index + 1, || None);
        }
        assert!(
            self.entries[index].replace(def).is_none(),
            "comptime invariant violation: duplicate proc definition for declaration id {decl_id:?}"
        );
    }

    pub(super) fn get(&self, decl_id: DeclId) -> Option<&ComptimeProcDef<'a>> {
        self.entries.get(decl_id.0 as usize)?.as_ref()
    }
}

#[derive(Clone, Copy)]
pub(super) struct ComptimeInstantiation {
    pub(super) decl_id: DeclId,
    pub(super) container_id: ContainerId,
}

#[derive(Clone, Default)]
pub(super) struct ComptimeInstantiations {
    entries: HashMap<crate::CanonicalPath, ComptimeInstantiation>,
    structs: HashMap<AggregateKey, std::sync::Arc<StructDecl>>,
    /// Instantiations whose evaluation already failed and was reported.
    failed: std::collections::HashSet<crate::CanonicalPath>,
}

impl ComptimeInstantiations {
    pub(super) fn record_struct(&mut self, head: &StructDecl) {
        self.structs.insert(
            AggregateKey {
                module: head.canonical_path.module.clone(),
                decl_id: head.decl_id,
                generated_identity: head.generated_identity.clone(),
            },
            std::sync::Arc::new(head.clone()),
        );
    }

    pub(super) fn struct_definition(
        &self,
        ty: &AggregateType,
    ) -> Option<std::sync::Arc<StructDecl>> {
        self.structs
            .get(&ty.resolved_key()?)
            .map(std::sync::Arc::clone)
    }

    pub(super) fn contains(&self, path: &crate::CanonicalPath) -> bool {
        self.entries.contains_key(path)
    }

    /// Records that evaluating `path` failed, so later uses do not report it again.
    pub(super) fn record_failure(&mut self, path: crate::CanonicalPath) {
        self.failed.insert(path);
    }

    pub(super) fn has_failed(&self, path: &crate::CanonicalPath) -> bool {
        self.failed.contains(path)
    }

    pub(super) fn get(&self, path: &crate::CanonicalPath) -> Option<ComptimeInstantiation> {
        self.entries.get(path).copied()
    }

    pub(super) fn insert(
        &mut self,
        path: crate::CanonicalPath,
        instantiation: ComptimeInstantiation,
    ) {
        self.entries.insert(path, instantiation);
    }

    pub(super) fn find_by_identity(
        &self,
        module: &ModuleKey,
        decl_id: DeclId,
    ) -> Option<ComptimeInstantiation> {
        self.entries.iter().find_map(|(path, instantiation)| {
            (&path.module == module && instantiation.decl_id == decl_id).then_some(*instantiation)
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
