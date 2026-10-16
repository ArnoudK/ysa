//! Generated declaration names preserve their factory's origin module.

use crate::{CanonicalPath, ModuleKey, display_path_segments};

pub(crate) fn factory_name(path: &CanonicalPath) -> String {
    let name = display_path_segments(&path.segments, ".");
    format!("{}::{name}", module_namespace(&path.module))
}

pub(crate) fn module_namespace(module: &ModuleKey) -> String {
    let kind = match module {
        ModuleKey::SourcePath(_) => "source",
        ModuleKey::Builtin(_) => "builtin",
        ModuleKey::Synthetic(_) => "synthetic",
    };
    format!("{kind}:{:?}", module.display())
}

pub(crate) fn call_name(name: &str, args: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let mut display = format!("{name}(");
    for (index, arg) in args.into_iter().enumerate() {
        if index != 0 {
            display.push_str(", ");
        }
        display.push_str(arg.as_ref());
    }
    display.push(')');
    display
}

pub(crate) fn type_name(
    path: &CanonicalPath,
    args: impl IntoIterator<Item = impl AsRef<str>>,
) -> String {
    call_name(&factory_name(path), args)
}

/// Splits a generated call without treating quoted module paths as syntax.
pub(crate) fn call_parts(name: &str) -> Option<(&str, &str)> {
    let mut quoted = false;
    let mut escaped = false;
    for (index, ch) in name.char_indices() {
        if escaped {
            escaped = false;
        } else if quoted && ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            quoted = !quoted;
        } else if !quoted && ch == '(' {
            let arguments = name[index + 1..].strip_suffix(')')?;
            return Some((&name[..index], arguments));
        }
    }
    None
}
