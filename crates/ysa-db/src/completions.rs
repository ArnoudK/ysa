use ysa_syntax::BuiltinKind;

use crate::ide::CompletionItem;

/// Completes every builtin that source code may name.
pub(crate) fn builtin_completions(prefix: &str) -> Vec<CompletionItem> {
    BuiltinKind::SOURCE
        .iter()
        .map(BuiltinKind::name)
        .filter(|name| name.starts_with(prefix))
        .map(|name| CompletionItem {
            label: format!("@{name}"),
            detail: Some("builtin".to_string()),
        })
        .collect()
}
