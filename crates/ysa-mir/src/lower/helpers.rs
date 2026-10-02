use super::shapes::field_projection_index;
use super::{
    Expr, ExprKind, LocalId, LocalIds, Place, PlaceProjections, Projection, Rvalue, Span,
    StructLoweringTable, Type,
};

pub(super) fn local_id_for_name(local_ids: &LocalIds, name: &str) -> Result<LocalId, String> {
    local_ids
        .get(name)
        .ok_or_else(|| format!("local `{name}` was not registered before MIR lowering"))
}

pub(super) fn value_source_span(value: &Rvalue) -> Span {
    match value {
        Rvalue::TypeTrace { source, .. }
        | Rvalue::Assert { source, .. }
        | Rvalue::Use { source, .. }
        | Rvalue::AtomicInit { source, .. }
        | Rvalue::AtomicLoad { source, .. }
        | Rvalue::VolatileLoad { source, .. }
        | Rvalue::VolatileStore { source, .. }
        | Rvalue::AtomicStore { source, .. }
        | Rvalue::AtomicRmw { source, .. }
        | Rvalue::AtomicCompareExchange { source, .. }
        | Rvalue::Binary { source, .. }
        | Rvalue::Compare { source, .. }
        | Rvalue::AggregateStruct { source, .. }
        | Rvalue::Variant { source, .. }
        | Rvalue::AddressOf { source, .. }
        | Rvalue::Cast { source, .. }
        | Rvalue::Not { source, .. }
        | Rvalue::GcEnable { source }
        | Rvalue::InitGc { source, .. }
        | Rvalue::GcSpawn { source, .. }
        | Rvalue::GcJoin { source, .. }
        | Rvalue::Alloc { source, .. }
        | Rvalue::Realloc { source, .. }
        | Rvalue::Free { source, .. }
        | Rvalue::SliceIndex { source, .. }
        | Rvalue::SliceFromPtr { source, .. }
        | Rvalue::SliceRange { source, .. }
        | Rvalue::MemCopy { source, .. }
        | Rvalue::MemSet { source, .. }
        | Rvalue::Call { source, .. }
        | Rvalue::CallPtr { source, .. }
        | Rvalue::Closure { source, .. }
        | Rvalue::ProtocolObject { source, .. }
        | Rvalue::ProtocolCall { source, .. } => source.span,
    }
}

pub(super) fn builtin_element_type_at(
    args: &[Expr],
    index: usize,
    builtin_name: &str,
) -> Result<Type, String> {
    match args.get(index).and_then(|arg| arg.const_value.as_ref()) {
        Some(ysa_sema::Value::Type(ty)) => Ok(ty.clone()),
        _ => Err(format!(
            "builtin `@{builtin_name}` is missing its type argument"
        )),
    }
}

pub(super) fn lower_expr_place(
    expr: &Expr,
    struct_info: &StructLoweringTable,
    local_ids: &LocalIds,
) -> Result<Place, String> {
    Ok(match &expr.kind {
        ExprKind::Name(name) => Place {
            local: local_id_for_name(local_ids, name)?,
            projections: PlaceProjections::new(),
        },
        ExprKind::Deref(base) => {
            let mut place = lower_expr_place(base, struct_info, local_ids)?;
            place.projections.push(Projection::Deref);
            place
        }
        ExprKind::Field(base, field) => {
            let mut place = lower_expr_place(base, struct_info, local_ids)?;
            let index = field_projection_index(&base.ty, field, struct_info)?;
            place.projections.push(Projection::Field(index));
            place
        }
        _ => {
            return Err(format!(
                "helper place lowering requires a place expression, found `{:?}` with type `{}`",
                expr.kind,
                expr.ty.display()
            ));
        }
    })
}
