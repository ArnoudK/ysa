use std::sync::Arc;

use ysa_syntax as syntax;

use crate::typecheck::format_type_syntax;
use crate::{
    CanonicalPath, InstantiationKey, ParamMode, ProcHead, Provenance, RegistrationRequest, Type,
};

use super::{ComptimeCall, ComptimeValue, VmEffect};

pub(super) fn comptime_instantiation_display(
    proc_head: &ProcHead,
    arg_displays: &[String],
) -> String {
    crate::generated_names::type_name(&proc_head.canonical_path, arg_displays)
}

pub(super) fn origin_comptime_type_path(call: &ComptimeCall<'_>) -> CanonicalPath {
    call.proc_head
        .canonical_path
        .with_instantiation(super::identity::encode_arguments(&call.arg_keys))
}

pub(super) fn public_comptime_type_path(call: &ComptimeCall<'_>) -> CanonicalPath {
    publish_generated_path(
        call.proc_head
            .canonical_path
            .with_instantiation(crate::model::utils::identity_parts(
                "public",
                [
                    super::identity::encode_arguments(&call.arg_keys),
                    InstantiationKey::from_arg_displays(&call.arg_displays).0,
                ],
            )),
        &call.caller_module_key,
    )
}

pub(super) fn publish_generated_path(
    mut path: CanonicalPath,
    module: &crate::ModuleKey,
) -> CanonicalPath {
    if path.module != *module {
        path.segments.insert(
            0,
            crate::generated_names::module_namespace(&path.module).into(),
        );
        path.module = module.clone();
    }
    path
}

pub(super) fn vm_effects_to_requests(effects: Vec<VmEffect>) -> Vec<RegistrationRequest> {
    effects
        .into_iter()
        .map(|effect| match effect {
            VmEffect::Register(request) => request,
        })
        .collect()
}

pub(super) fn call_provenance(call: &ComptimeCall<'_>) -> Provenance {
    Provenance {
        origin_module_key: call.declared.module_key.clone(),
        origin_module_id: call.declared.module_id,
        origin_span: call.call_span,
        origin_decl_id: Some(call.proc_head.decl_id),
        origin_container_id: Some(call.proc_head.container_id),
        instantiation_key: Some(InstantiationKey::new(super::identity::encode_arguments(
            &call.arg_keys,
        ))),
    }
}

pub(crate) fn format_comptime_arg_syntax(expr: &syntax::ExprSyntax) -> String {
    match expr {
        syntax::ExprSyntax::Int(value, _) => value.to_string(),
        syntax::ExprSyntax::Float(bits, _) => f64::from_bits(*bits).to_string(),
        syntax::ExprSyntax::Bool(value, _) => value.to_string(),
        syntax::ExprSyntax::String(value, _) => format!("{value:?}"),
        syntax::ExprSyntax::Type(ty) => format_type_syntax(ty),
        syntax::ExprSyntax::Name(name) => name.name.clone(),
        syntax::ExprSyntax::InferredMember(name) => format!(".{}", name.name),
        syntax::ExprSyntax::Builtin(name) => format!("@{}", name.name),
        syntax::ExprSyntax::Invalid(_) => "<invalid>".to_string(),
        syntax::ExprSyntax::AddressOf(expr, _) => {
            format!("^{}", format_comptime_arg_syntax(expr))
        }
        syntax::ExprSyntax::Deref(expr, _) => {
            format!("{}^", format_comptime_arg_syntax(expr))
        }
        syntax::ExprSyntax::Field(base, field) => {
            format!("{}.{}", format_comptime_arg_syntax(base), field.name)
        }
        syntax::ExprSyntax::Call(callee, args, _) => {
            format!(
                "{}({})",
                format_comptime_arg_syntax(callee),
                format_expr_list(args)
            )
        }
        syntax::ExprSyntax::TagValue(callee, value, _) => {
            let mut formatted = format!("{}{{", format_comptime_arg_syntax(callee));
            if let Some(value) = value {
                formatted.push_str(&format_comptime_arg_syntax(value));
            }
            formatted.push('}');
            formatted
        }
        syntax::ExprSyntax::Try(expr, _) => {
            format!("try {}", format_comptime_arg_syntax(expr))
        }
        syntax::ExprSyntax::OrElse(expr, fallback, _) => format!(
            "{} orelse {}",
            format_comptime_arg_syntax(expr),
            format_comptime_arg_syntax(fallback)
        ),
        syntax::ExprSyntax::Logical(lhs, op, rhs, _) => format!(
            "{} {} {}",
            format_comptime_arg_syntax(lhs),
            op.keyword(),
            format_comptime_arg_syntax(rhs)
        ),
        syntax::ExprSyntax::Catch { expr, .. } => {
            format!("{} catch {{ ... }}", format_comptime_arg_syntax(expr))
        }
        syntax::ExprSyntax::Neg(expr, _) => format!("-{}", format_comptime_arg_syntax(expr)),
        syntax::ExprSyntax::Group(inner, _) => format!("({})", format_comptime_arg_syntax(inner)),
        syntax::ExprSyntax::Not(expr, _) => format!("not {}", format_comptime_arg_syntax(expr)),
        syntax::ExprSyntax::Binary(lhs, op, rhs, _) => format!(
            "{} {} {}",
            format_comptime_arg_syntax(lhs),
            binary_op_symbol(*op),
            format_comptime_arg_syntax(rhs)
        ),
        syntax::ExprSyntax::StructType(members, _) => {
            format!("struct {{ {} }}", format_struct_members(members))
        }
        syntax::ExprSyntax::StructValue(ty, fields, _) => format!(
            "{}.{{ {} }}",
            format_type_syntax(ty),
            format_struct_value_fields(fields)
        ),
        syntax::ExprSyntax::FlagsValue(ty, members, _) => format!(
            "{}.{{{}}}",
            format_type_syntax(ty),
            members
                .iter()
                .map(|member| member.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        syntax::ExprSyntax::ArrayValue(values, _) => format!("[{}]", format_expr_list(values)),
        syntax::ExprSyntax::Index(base, index, _) => format!(
            "{}[{}]",
            format_comptime_arg_syntax(base),
            format_comptime_arg_syntax(index)
        ),
        syntax::ExprSyntax::SliceRange {
            base, start, end, ..
        } => format!(
            "{}[{}..{}]",
            format_comptime_arg_syntax(base),
            format_comptime_arg_syntax(start),
            end.as_ref()
                .map(|end| format_comptime_arg_syntax(end))
                .unwrap_or_default()
        ),
    }
}

fn binary_op_symbol(op: syntax::BinaryOpSyntax) -> &'static str {
    match op {
        syntax::BinaryOpSyntax::Eq => "==",
        syntax::BinaryOpSyntax::Ne => "!=",
        syntax::BinaryOpSyntax::Lt => "<",
        syntax::BinaryOpSyntax::Le => "<=",
        syntax::BinaryOpSyntax::Gt => ">",
        syntax::BinaryOpSyntax::Ge => ">=",
        syntax::BinaryOpSyntax::Add => "+",
        syntax::BinaryOpSyntax::Sub => "-",
        syntax::BinaryOpSyntax::Mul => "*",
        syntax::BinaryOpSyntax::Div => "/",
        syntax::BinaryOpSyntax::Rem => "%",
        syntax::BinaryOpSyntax::FloatAdd => "+.",
        syntax::BinaryOpSyntax::FloatSub => "-.",
        syntax::BinaryOpSyntax::FloatMul => "*.",
        syntax::BinaryOpSyntax::FloatDiv => "/.",
        syntax::BinaryOpSyntax::FloatRem => "%.",
        syntax::BinaryOpSyntax::FloatEq => "==.",
        syntax::BinaryOpSyntax::FloatNe => "!=.",
        syntax::BinaryOpSyntax::FloatLt => "<.",
        syntax::BinaryOpSyntax::FloatLe => "<=.",
        syntax::BinaryOpSyntax::FloatGt => ">.",
        syntax::BinaryOpSyntax::FloatGe => ">=.",
        syntax::BinaryOpSyntax::AddWrap => "+%",
        syntax::BinaryOpSyntax::SubWrap => "-%",
        syntax::BinaryOpSyntax::MulWrap => "*%",
        syntax::BinaryOpSyntax::AddSat => "+|",
        syntax::BinaryOpSyntax::SubSat => "-|",
        syntax::BinaryOpSyntax::MulSat => "*|",
        syntax::BinaryOpSyntax::BitAnd => "bAnd",
        syntax::BinaryOpSyntax::BitOr => "bOr",
        syntax::BinaryOpSyntax::BitXor => "bXor",
        syntax::BinaryOpSyntax::BitShl => "bShl",
        syntax::BinaryOpSyntax::BitShr => "bShr",
        syntax::BinaryOpSyntax::BitRotL => "bRotL",
        syntax::BinaryOpSyntax::BitRotR => "bRotR",
    }
}

fn format_expr_list(values: &[syntax::ExprSyntax]) -> String {
    let mut formatted = String::new();
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            formatted.push_str(", ");
        }
        formatted.push_str(&format_comptime_arg_syntax(value));
    }
    formatted
}

fn format_struct_members(members: &[syntax::StructMemberSyntax]) -> String {
    let mut formatted = String::new();
    for (index, member) in members.iter().enumerate() {
        if index > 0 {
            formatted.push_str(", ");
        }
        match member {
            syntax::StructMemberSyntax::Field(field) => {
                formatted.push_str(&field.name);
                formatted.push_str(": ");
                formatted.push_str(&format_type_syntax(&field.ty));
            }
            syntax::StructMemberSyntax::Item(item) => format_struct_item(&mut formatted, item),
        }
    }
    formatted
}

fn format_struct_item(formatted: &mut String, item: &syntax::ItemSyntax) {
    match item {
        syntax::ItemSyntax::Public { item, .. } => {
            formatted.push_str("pub ");
            format_struct_item(formatted, item);
        }
        syntax::ItemSyntax::Test(item) => {
            formatted.push_str("test \"");
            formatted.push_str(&item.display_name);
            formatted.push_str("\" { .. }");
        }
        syntax::ItemSyntax::Directive(_) => formatted.push_str("@directive"),
        syntax::ItemSyntax::Proc(item) => {
            formatted.push_str(&item.name);
            formatted.push_str(" :: proc(..)");
        }
        syntax::ItemSyntax::Const(item) => {
            formatted.push_str(&item.name);
            formatted.push_str(" :: ...");
        }
        syntax::ItemSyntax::Struct(item) => {
            formatted.push_str(&item.name);
            formatted.push_str(" :: struct { .. }");
        }
        syntax::ItemSyntax::Tag(item) => {
            formatted.push_str(&item.name);
            formatted.push_str(" :: tag { .. }");
        }
        syntax::ItemSyntax::Union(item) => {
            formatted.push_str(&item.name);
            formatted.push_str(" :: union { .. }");
        }
        syntax::ItemSyntax::Flags(item) => {
            formatted.push_str(&item.name);
            formatted.push_str(" :: flags(..) { .. }");
        }
        syntax::ItemSyntax::Error(item) => {
            formatted.push_str(&item.name);
            formatted.push_str(" :: error { .. }");
        }
        syntax::ItemSyntax::Protocol(item) => {
            formatted.push_str(&item.name);
            formatted.push_str(" :: protocol { .. }");
        }
        syntax::ItemSyntax::Opaque(item) => {
            formatted.push_str(&item.name);
            formatted.push_str(" :: opaque");
        }
    }
}

fn format_struct_value_fields(fields: &[syntax::StructValueFieldSyntax]) -> String {
    let mut formatted = String::new();
    for (index, field) in fields.iter().enumerate() {
        if index > 0 {
            formatted.push_str(", ");
        }
        formatted.push_str(&field.name);
        formatted.push_str(": ");
        formatted.push_str(&format_comptime_arg_syntax(&field.value));
    }
    formatted
}

pub(super) fn builtin_named_comptime_value(name: &str) -> Option<ComptimeValue> {
    match name {
        ".native" => return Some(ComptimeValue::Enum("native".to_string())),
        ".javascript" => return Some(ComptimeValue::Enum("javascript".to_string())),
        ".none" => return Some(ComptimeValue::Enum("none".to_string())),
        ".linux" => return Some(ComptimeValue::Enum("linux".to_string())),
        ".windows" => return Some(ComptimeValue::Enum("windows".to_string())),
        ".x86_64" => return Some(ComptimeValue::Enum("x86_64".to_string())),
        ".aarch64" => return Some(ComptimeValue::Enum("aarch64".to_string())),
        _ => {}
    }
    Some(ComptimeValue::Type(match name {
        "type" => Type::Type,
        "Abi" => Type::Abi,
        "Link" => Type::Link,
        "LinkSet" => Type::LinkSet,
        "bool" => Type::Bool,
        "i8" => Type::I8,
        "i16" => Type::I16,
        "i32" => Type::I32,
        "i64" => Type::I64,
        "u8" => Type::U8,
        "u16" => Type::U16,
        "u32" => Type::U32,
        "u64" => Type::U64,
        "usize" => Type::USize,
        "isize" => Type::ISize,

        "f32" => Type::F32,
        "f64" => Type::F64,
        "string" => Type::String,
        "void" => Type::Unit,
        _ => return None,
    }))
}

pub(super) fn comptime_proc_param_mode(proc_is_comptime: bool, ty: &Type) -> ParamMode {
    if proc_is_comptime || ty.is_compile_time_only() {
        ParamMode::Comptime
    } else {
        ParamMode::Runtime
    }
}

pub(super) fn substitute_this_type(ty: &mut Type, this_ty: &Type) {
    match ty {
        Type::Slice { element, .. }
        | Type::UnknownArray { element, .. }
        | Type::FixedArray { element, .. } => substitute_this_type(Arc::make_mut(element), this_ty),
        Type::Option(inner) | Type::Atomic(inner) => {
            substitute_this_type(Arc::make_mut(inner), this_ty);
        }
        Type::ErrorUnion { error, payload } => {
            substitute_this_type(Arc::make_mut(error), this_ty);
            substitute_this_type(Arc::make_mut(payload), this_ty);
        }
        Type::Pointer { pointee, .. } => substitute_this_type(Arc::make_mut(pointee), this_ty),
        Type::Proc {
            params,
            return_type,
        } => {
            for param in Arc::make_mut(params) {
                substitute_this_type(&mut param.ty, this_ty);
            }
            substitute_this_type(Arc::make_mut(return_type), this_ty);
        }
        Type::Aggregate(aggregate)
            if !aggregate.is_resolved() && aggregate.name.as_ref() == "@This()" =>
        {
            *ty = this_ty.clone();
        }
        _ => {}
    }
}
