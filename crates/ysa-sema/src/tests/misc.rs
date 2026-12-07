use super::helpers::*;
use crate::*;

#[test]
fn analyzes_tag_constructor_with_struct_payload() {
    let source = r"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            MyTag :: tag {
                pair : Pair,
                flag : bool,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.pair{Pair.{
                    left: 10,
                    right: 32,
                }}
                match value {
                    .pair |item| => {
                        return item.right
                    }
                    .flag |_| => {
                        return 0
                    }
                }
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let Decl::Proc(main) = &analyzed.module.decls[2] else {
        panic!("expected proc");
    };
    let Stmt::Bind { value, .. } = &main.body.statements[0] else {
        panic!("expected binding");
    };
    assert!(matches!(
        value.kind,
        ExprKind::TagValueLiteral {
            ref tag_name,
            ref variant_name,
            value: Some(ref value),
        } if tag_name == "MyTag"
            && variant_name == "pair"
            && matches!(&value.ty, Type::Aggregate(aggregate) if aggregate.is_resolved() && aggregate.name.as_ref() == "Pair")
    ));
}
