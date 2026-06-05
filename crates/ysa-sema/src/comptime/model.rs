use std::collections::HashMap;

use ysa_diagnostics::Span;
use ysa_syntax as syntax;
use ysa_target::Target;

use crate::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ComptimeValue {
    Type(Type),
    Allocator(AllocatorKind),
    Enum(String),
    Target(Target),
    TargetKind(TargetKindValue),
    TargetArch(TargetArchValue),
    TargetOs(TargetOsValue),
    Link(LinkDirective),
    LinkSet(Vec<LinkDirective>),
    Int(i64),
    Bool(bool),
    String(String),
    StructLiteral {
        fields: Vec<FieldDecl>,
        items: Vec<syntax::ItemSyntax>,
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ComptimeStmtIr {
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
    pub(super) pattern: syntax::MatchPatternSyntax,
    pub(super) block: Vec<ComptimeStmtIr>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ComptimeExprIr {
    Int(i64),
    Bool(bool),
    String(String),
    Name(String),
    Field(Box<ComptimeExprIr>, String, Span),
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
    CompareEq(Box<ComptimeExprIr>, Box<ComptimeExprIr>),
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
    pub(super) module_envs: &'a HashMap<ModuleKey, ComptimeModuleEnv<'a>>,
    pub(super) target: Option<Target>,
    pub(super) seen_instantiations: &'b mut HashMap<String, (DeclId, ContainerId)>,
    pub(super) next_decl_id: &'b mut u32,
    pub(super) next_container_id: &'b mut u32,
    pub(super) diagnostics: &'b mut Vec<Diagnostic>,
}

pub(super) struct ComptimeCollectionCtx<'a, 'b> {
    pub(super) module_envs: &'a HashMap<ModuleKey, ComptimeModuleEnv<'a>>,
    pub(super) current_declared: &'a DeclaredModule,
    pub(super) seen_instantiations: &'b mut HashMap<String, (DeclId, ContainerId)>,
    pub(super) next_decl_id: &'b mut u32,
    pub(super) next_container_id: &'b mut u32,
    pub(super) requests: &'b mut Vec<RegistrationRequest>,
    pub(super) diagnostics: &'b mut Vec<Diagnostic>,
}

pub(super) struct RegistrationRequestCollector<'a, 'b> {
    pub(super) ctx: &'a mut ComptimeCollectionCtx<'a, 'b>,
}

#[derive(Clone, Copy)]
pub struct ComptimeModuleInput<'a> {
    pub module: &'a syntax::ModuleSyntax,
    pub declared: &'a DeclaredModule,
}

#[derive(Clone, Copy)]
pub(super) struct ComptimeProcDef<'a> {
    pub(super) proc_syntax: &'a syntax::ProcSyntax,
    pub(super) proc_head: &'a ProcHead,
    pub(super) declared: &'a DeclaredModule,
}

pub(super) struct ComptimeModuleEnv<'a> {
    pub(super) declared: &'a DeclaredModule,
    pub(super) decl_table: DeclTable,
    pub(super) proc_defs: HashMap<CanonicalPath, ComptimeProcDef<'a>>,
}
