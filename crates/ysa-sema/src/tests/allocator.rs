use super::helpers::*;
use crate::*;

#[test]
fn resolves_allocator_builtins() {
    let source = r"
            main :: proc() {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                single :: alloc.create(i32)
                many :: alloc.alloc(i32, 4)
                head :: many.ptr
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );

    let Decl::Proc(proc) = &analyzed.module.decls[0] else {
        panic!("expected proc");
    };
    let Stmt::Bind { value, .. } = &proc.body.statements[1] else {
        panic!("expected allocator binding");
    };
    assert_eq!(value.ty, Type::Gc);
    let Stmt::Bind { value, .. } = &proc.body.statements[2] else {
        panic!("expected allocator binding");
    };
    assert_eq!(value.ty, Type::Allocator);
    let Stmt::Bind { value, .. } = &proc.body.statements[3] else {
        panic!("expected single allocation binding");
    };
    assert_eq!(
        value.ty,
        Type::Pointer {
            pointee: Arc::new(Type::I32),
            mutable: true,
            gc_managed: true,
            allocator: Some(AllocatorKind::Gc),
        }
    );
    let Stmt::Bind { value, .. } = &proc.body.statements[4] else {
        panic!("expected slice allocation binding");
    };
    assert_eq!(
        value.ty,
        Type::Slice {
            element: Arc::new(Type::I32),
            zero_terminated: false,
            mutable: true,
            gc_managed: true,
            allocator: Some(AllocatorKind::Gc),
        }
    );
}
#[test]
fn resolves_allocator_methods_on_allocator_values() {
    let source = r#"
            std :: @import("std")

            main :: proc() {
                c_alloc :: std.mem.c_allocator
                single :: c_alloc.create(i32)
                many :: c_alloc.alloc(i32, 4)
                head :: many.ptr
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );

    let Decl::Proc(proc) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    let Stmt::Bind { value, .. } = &proc.body.statements[1] else {
        panic!("expected single allocation binding");
    };
    assert_eq!(
        value.ty,
        Type::Pointer {
            pointee: Arc::new(Type::I32),
            mutable: true,
            gc_managed: false,
            allocator: Some(AllocatorKind::C),
        }
    );
    let Stmt::Bind { value, .. } = &proc.body.statements[2] else {
        panic!("expected slice allocation binding");
    };
    assert_eq!(
        value.ty,
        Type::Slice {
            element: Arc::new(Type::I32),
            zero_terminated: false,
            mutable: true,
            gc_managed: false,
            allocator: Some(AllocatorKind::C),
        }
    );
}
#[test]
fn create_alloc_makes_allocator_handles_explicit() {
    let source = r"
            main :: proc() {
                alloc :: @createAlloc(.c_alloc)
                items :: alloc.alloc(i32, 4)
                alloc.free(items)
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn invalid_core_builtin_diagnostics_are_structured() {
    let source = r"
            main :: proc() void {
                @withGC(1)
                _alloc_policy := @createAlloc(1)
                _null_value := @null(i32)
                @compileError(1)
                _cast := @intCast(i32, false)
            }
        ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinArgumentCountMismatch { builtin, expected }
                if builtin == "@withGC" && expected == "no arguments" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinArgumentExpectationMismatch {
                builtin,
                expectation,
            } if builtin == "@createAlloc"
                && expectation == "an allocator policy"
                && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::NullRequiresPointerType { actual }
                if actual == "i32" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinArgumentExpectationMismatch {
                builtin,
                expectation,
            } if builtin == "@compileError"
                && expectation == "a string argument"
                && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinConversionNotAllowed {
                builtin,
                actual,
                target,
            } if builtin == "@intCast"
                && actual == "bool"
                && target == "i32"
                && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn invalid_allocator_builtin_diagnostics_are_structured() {
    let source = r"
            main :: proc() void {
                alloc :: @createAlloc(.c_alloc)
                _bad_create_type := alloc.create(type)
                _bad_alloc_len_type := alloc.alloc(i32, false)
                _bad_alloc_len_value := alloc.alloc(i32, -1)
                _bad_realloc_value := alloc.realloc(1, 4)
                alloc.free(1)
            }
        ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::AllocatorCannotAllocateComptimeOnly { builtin, actual }
                if builtin == "allocator.create"
                    && actual == "type"
                    && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinIntegerArgumentTypeMismatch {
                builtin,
                argument,
                actual,
            } if builtin == "allocator.alloc"
                && argument == "length"
                && actual == "bool"
                && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinIntegerArgumentNegative { builtin, argument }
                if builtin == "allocator.alloc"
                    && argument == "length"
                    && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinArgumentExpectationMismatch {
                builtin,
                expectation,
            } if builtin == "allocator.realloc"
                && expectation == "a slice value"
                && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::AllocatorFreeRequiresPointerOrSlice if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_free_when_allocator_value_does_not_match_allocated_value() {
    let source = r#"
            std :: @import("std")

            main :: proc() i32 {
                gc :: @createGC()
                managed :: gc.allocator().alloc(i32, 1)
                std.mem.c_allocator.free(managed)
                return 0
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::AllocatorValueMismatch {
                builtin,
                allocator,
                value_allocator,
            } if builtin == "allocator.free"
                && allocator == ".c_alloc"
                && value_allocator == "GC allocator"
                && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn accepts_unknown_length_array_types() {
    let source = r"
            main :: proc(bytes: [*:0](.c_alloc)u8) void {
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );

    let Decl::Proc(main) = &analyzed.module.decls[0] else {
        panic!("expected main proc");
    };
    assert!(matches!(
        main.params[0].binding.ty,
        Type::UnknownArray {
            zero_terminated: true,
            allocator: Some(AllocatorKind::C),
            ..
        }
    ));
}
#[test]
fn accepts_free_for_c_alloc_values() {
    let source = r"
            main :: proc() {
                alloc :: @createAlloc(.c_alloc)
                single :: alloc.create(i32)
                items :: alloc.alloc(i32, 4)
                alloc.free(single)
                alloc.free(items)
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn accepts_realloc_for_c_and_gc_slices() {
    let source = r"
            main :: proc() {
                @withGC()
                gc :: @createGC()
                alloc :: @createAlloc(.c_alloc)
                raw := alloc.alloc(i32, 2)
                managed_alloc :: gc.allocator()
                managed := managed_alloc.alloc(i32, 2)
                raw = alloc.realloc(raw, 4)
                managed = managed_alloc.realloc(managed, 4)
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_realloc_for_arena_slices() {
    let source = r"
            main :: proc() {
                alloc :: @createAlloc(.arena_alloc)
                items := alloc.alloc(i32, 2)
                items = alloc.realloc(items, 4)
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::AllocatorUnsupportedOperation { builtin, allocator }
                if builtin == "allocator.realloc"
                    && allocator == ".arena_alloc"
                    && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_stack_allocator_in_struct_fields_and_proc_signatures() {
    let source = r"
            Holder :: struct {
                items: [](.stack)i32,
            }

            take :: proc(items: [](.stack)i32) void {
            }

            give :: proc() [](.stack)i32 {
                alloc :: @createAlloc(.stack)
                items := alloc.alloc(i32, 2)
                return items
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::StructFieldStackAllocatedReference { allocator }
                if allocator == ".stack" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::ProcParamStackAllocatedReference { allocator }
                if allocator == ".stack" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_free_for_non_c_alloc_values() {
    let source = r"
            main :: proc() {
                @withGC()
                gc :: @createGC()
                c_alloc :: @createAlloc(.c_alloc)
                arena_alloc :: @createAlloc(.arena_alloc)
                raw :: c_alloc.create(i32)
                arena :: arena_alloc.create(i32)
                managed :: gc.allocator().create(i32)
                arena_alloc.free(raw)
                gc.allocator().free(managed)
                c_alloc.free(arena)
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::AllocatorFreeUnsupported { supported }
                if supported == ".c_alloc" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::AllocatorValueMismatch {
                builtin,
                allocator,
                value_allocator,
            } if builtin == "allocator.free"
                && allocator == ".c_alloc"
                && value_allocator == ".arena_alloc"
                && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
