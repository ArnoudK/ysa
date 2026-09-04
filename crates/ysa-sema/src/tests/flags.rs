use super::helpers::*;
use crate::*;

#[test]
fn flags_members_literals_and_bitwise_operations_are_nominal() {
    let source = r"
        Access :: flags(u8) {
            read,
            write,
        }

        combine :: proc() Access {
            literal :: Access.{ read, write }
            combined :: Access.read bOr Access.write
            return combined bAnd literal
        }
    ";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let heads = collect_decl_heads(&parsed.module, &ModuleKey::SourcePath("test.ysa".into()));
    assert!(matches!(
        heads.first(),
        Some(DeclHead::Struct(item)) if item.kind == AggregateKind::Flags(FlagsRepr::U8)
    ));
    let table = collect_decl_table(&heads, ModuleId(0));
    let access = table
        .resolve_in_scope(ContainerId(0), "Access")
        .unwrap_or_else(|| panic!("flags declaration must be registered"));
    assert!(matches!(
        access.const_value,
        Some(Value::Type(Type::Flags {
            repr: FlagsRepr::U8,
            ..
        }))
    ));

    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn flags_intrinsic_methods_typecheck() {
    let parsed = parse(
        r"
        Access :: flags(u16) { read, write }
        inspect :: proc(value Access) bool {
            remaining :: value.without(Access.write)
            return value.has_all(Access.read) == remaining.has_any(Access.read)
        }
        ",
    );
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn flags_reject_unknown_duplicate_and_cross_type_members() {
    let parsed = parse(
        r"
        Access :: flags(u8) { read, write }
        Mode :: flags(u8) { read }
        broken :: proc() Access {
            duplicate :: Access.{ read, read }
            unknown :: Access.{ execute }
            return Access.read bOr Mode.read
        }
        ",
    );
    let analyzed = analyze(&parsed.module);
    let rendered = format!("{:?}", analyzed.diagnostics);
    assert!(
        rendered.contains("duplicate flag member `read`"),
        "{rendered}"
    );
    assert!(rendered.contains("has no member `execute`"), "{rendered}");
    assert!(
        rendered.contains("operands `Access` and `Mode` are not compatible"),
        "{rendered}"
    );
}
