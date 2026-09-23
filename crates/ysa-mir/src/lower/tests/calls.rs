use super::Required;
use crate::{CallTarget, FunctionId, Operand, Rvalue, Statement, lower_to_mir};
use ysa_sema::{ModuleKey, analyze, analyze_with_module_key};
use ysa_syntax::parse;

#[test]
fn lowers_direct_proc_calls() {
    let source = r"
        add_one :: proc(value: i32) i32 {
            return value + 1
        }

        main :: proc() i32 {
            result : i32 : add_one(4)
            return result
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let block = &mir.functions[1].blocks[0];

    let Statement::Assign { value, .. } = &block.statements[0] else {
        panic!("expected call assignment");
    };
    let Rvalue::Call {
        callee,
        abi,
        safepoint,
        args,
        ..
    } = value
    else {
        panic!("expected call rvalue");
    };
    assert_eq!(*callee, CallTarget::Function(FunctionId(0)));
    assert_eq!(*abi, crate::CallAbi::Ysa);
    assert!(!safepoint);
    assert_eq!(args.as_slice(), &[Operand::Const(crate::Constant::Int(4))]);
}

#[test]
fn lowers_extern_proc_calls_to_symbol_name() {
    let source = r#"
        abs :: @extern(.c, "abs", proc(value: i32) i32)

        main :: proc() i32 {
            result : i32 : abs(-7)
            return result
        }
    "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let block = &mir.functions[0].blocks[0];

    let Statement::Assign { value, .. } = &block.statements[0] else {
        panic!("expected call assignment");
    };
    let Rvalue::Call {
        callee,
        abi,
        safepoint,
        args,
        ..
    } = value
    else {
        panic!("expected call rvalue");
    };
    assert_eq!(*callee, CallTarget::Extern("abs".to_string()));
    assert_eq!(*abi, crate::CallAbi::NativeC);
    assert!(!safepoint);
    assert_eq!(args.as_slice(), &[Operand::Const(crate::Constant::Int(-7))]);
}

#[test]
fn marks_calls_to_gc_enabled_callees_as_safepoints() {
    for caller_setup in ["", "@withGC()"] {
        let source = format!(
            r"
            bump :: proc() i32 {{
                @withGC()
                return 1
            }}

            main :: proc() i32 {{
                {caller_setup}
                result : i32 : bump()
                return result
            }}
        "
        );
        let parsed = parse(&source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        assert!(mir.functions[1].gc_enabled);
        let block = &mir.functions[1].blocks[0];

        let Some(Statement::Assign { value, .. }) = block
            .statements
            .iter()
            .find(|statement| matches!(statement, Statement::Assign { .. }))
        else {
            panic!("expected call assignment");
        };
        let Rvalue::Call { safepoint, .. } = value else {
            panic!("expected call rvalue");
        };
        assert!(safepoint);
    }
}

#[test]
fn infers_gc_enabled_callees_from_gc_alloc_without_with_gc() {
    let source = r"
        make_value :: proc() ^mut i32 {
            value := @createGC().allocator().create(i32)
            return value
        }

        main :: proc() ^mut i32 {
            return make_value()
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert!(mir.functions[0].gc_enabled);
    let block = &mir.functions[1].blocks[0];
    let Some(Statement::Assign { value, .. }) = block
        .statements
        .iter()
        .find(|statement| matches!(statement, Statement::Assign { .. }))
    else {
        panic!("expected call assignment");
    };
    let Rvalue::Call { safepoint, .. } = value else {
        panic!("expected call rvalue");
    };
    assert!(safepoint);
}

#[test]
fn named_gc_allocator_keeps_its_runtime_state_operand() {
    let source = r"
        main :: proc() i32 {
            @withGC()
            gc :: @createGC()
            alloc :: gc.allocator()
            value :: alloc.create(i32)
            value^ = 1
            return value^
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let function = &mir.functions[0];

    assert!(function.blocks.iter().any(|block| {
        block.statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::Alloc {
                        allocator_value: Operand::Copy(_),
                        ..
                    },
                    ..
                }
            )
        })
    }));
}

#[test]
fn lowers_generated_struct_methods_with_anonymous_struct_members() {
    let source = r"
        ArrayList :: comptime proc(T: type) type {
            return struct {
                size : u64,
                items : [](.c_alloc)mut T,
                set_first :: proc(self: ^mut ArrayList(T), value: T) void {
                    self^.items[0] = value
                }
                first :: proc(self: ArrayList(T)) T {
                    return self.items[0]
                }
            }
        }

        main :: proc(list: ArrayList(i32)) i32 {
            return list.first()
        }
    ";
    let parsed = parse(source);
    let analysis = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let _mir = lower_to_mir(&analysis.module).required();
}
