use ysa_backend_llvm::ENTRY_WRAPPER_NAME;
use ysa_mir::{CallAbi, MirFunction, MirModule};
use ysa_sema::Type;

use crate::types::NativeBuildError;

/// Returns the procedure exported as `_start`, if the module defines one.
///
/// An exported `_start` switches the executable to freestanding mode: the
/// program owns process startup, and no host entry shim, entry wrapper, or
/// YSA runtime is linked.
#[must_use]
pub(crate) fn freestanding_start(mir: &MirModule) -> Option<&MirFunction> {
    mir.functions.iter().find(|function| {
        function.export.as_ref().is_some_and(|export| {
            matches!(export.abi, CallAbi::NativeC)
                && (export.symbol == "_start"
                    || export.aliases.iter().any(|alias| alias == "_start"))
        })
    })
}

/// Validates a freestanding `_start` procedure.
///
/// Freestanding startup runs on the bare kernel stack with no runtime; the
/// milestone shape is a zero-parameter procedure returning nothing. Startup
/// state (argc/argv/envp) is read through inline assembly until the layer
/// grows explicit parameter support.
pub(crate) fn validate_freestanding_entry(start: &MirFunction) -> Result<(), NativeBuildError> {
    if start.param_count != 0 {
        return Err(NativeBuildError::Unsupported(
            "freestanding `_start` currently supports no parameters; read argc/argv/envp with inline assembly".to_string(),
        ));
    }
    if start.return_type != Type::Unit {
        return Err(NativeBuildError::Unsupported(format!(
            "freestanding `_start` must return nothing, found `{}`",
            start.return_type.display()
        )));
    }
    Ok(())
}

pub(crate) fn validate_native_entry(mir: &MirModule) -> Result<(), NativeBuildError> {
    let main = mir
        .functions
        .iter()
        .find(|function| function.name == "main")
        .ok_or_else(|| NativeBuildError::Unsupported("no `main` procedure found".to_string()))?;
    if main.param_count > 1 {
        return Err(NativeBuildError::Unsupported(
            "native codegen currently supports only `main()` or `main(args: []string)`".to_string(),
        ));
    }
    if main.param_count == 1
        && !matches!(
            main.locals.first().map(|local| &local.ty),
            Some(Type::Slice { element, .. }) if matches!(element.as_ref(), Type::String)
        )
    {
        return Err(NativeBuildError::Unsupported(
            "native codegen only supports a single `[]string` parameter for `main`".to_string(),
        ));
    }
    match main.return_type {
        Type::Unit
        | Type::Bool
        | Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::USize
        | Type::ISize => Ok(()),
        ref other => Err(NativeBuildError::Unsupported(format!(
            "native entry status handling for `main` returning `{}` is not implemented yet",
            other.display()
        ))),
    }
}

pub(crate) fn build_entry_shim(main: &MirFunction) -> Result<String, NativeBuildError> {
    let arg_prefix = if main.param_count == 1 {
        "#include <stdint.h>\n#include <stdlib.h>\n#include <string.h>\ntypedef struct { uint64_t len; const void *ptr; } ysa_string;\ntypedef struct { uint64_t len; const ysa_string *ptr; } ysa_slice_string;\n"
    } else {
        ""
    };
    let source = match main.return_type {
        Type::Unit => format!(
            "{arg_prefix}{decl}\nint main(int argc, char **argv) {{\n{setup}    {ENTRY_WRAPPER_NAME}({call_args});\n    return 0;\n}}\n",
            decl = entry_decl(main, "void"),
            setup = entry_setup(main),
            call_args = entry_call_args(main),
        ),
        Type::Bool => format!(
            "{arg_prefix}#include <stdbool.h>\n{decl}\nint main(int argc, char **argv) {{\n{setup}    _Bool value = {ENTRY_WRAPPER_NAME}({call_args});\n    return value ? 0 : 1;\n}}\n",
            decl = entry_decl(main, "_Bool"),
            setup = entry_setup(main),
            call_args = entry_call_args(main),
        ),
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::ISize => format!(
            "{arg_prefix}{decl}\nint main(int argc, char **argv) {{\n{setup}    long long value = {ENTRY_WRAPPER_NAME}({call_args});\n    return (int)value;\n}}\n",
            decl = entry_decl(main, "long long"),
            setup = entry_setup(main),
            call_args = entry_call_args(main),
        ),
        Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::USize => format!(
            "{arg_prefix}{decl}\nint main(int argc, char **argv) {{\n{setup}    unsigned long long value = {ENTRY_WRAPPER_NAME}({call_args});\n    return (int)value;\n}}\n",
            decl = entry_decl(main, "unsigned long long"),
            setup = entry_setup(main),
            call_args = entry_call_args(main),
        ),
        ref other => {
            return Err(NativeBuildError::Unsupported(format!(
                "native entry shim for `main` returning `{}` is not implemented yet",
                other.display()
            )));
        }
    };
    Ok(source)
}

fn entry_decl(main: &MirFunction, return_ty: &str) -> String {
    if main.param_count == 1 {
        format!("extern {return_ty} {ENTRY_WRAPPER_NAME}(ysa_slice_string args);")
    } else {
        format!("extern {return_ty} {ENTRY_WRAPPER_NAME}(void);")
    }
}

fn entry_setup(main: &MirFunction) -> &'static str {
    if main.param_count == 1 {
        "    int count = argc > 0 ? argc - 1 : 0;\n    ysa_string *items = count > 0 ? (ysa_string *)malloc(sizeof(ysa_string) * (size_t)count) : NULL;\n    for (int i = 0; i < count; ++i) {\n        items[i].len = (uint64_t)strlen(argv[i + 1]);\n        items[i].ptr = argv[i + 1];\n    }\n    ysa_slice_string args = { (uint64_t)count, items };\n"
    } else {
        ""
    }
}

fn entry_call_args(main: &MirFunction) -> &'static str {
    if main.param_count == 1 { "args" } else { "" }
}
