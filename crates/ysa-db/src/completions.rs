use crate::ide::CompletionItem;

pub(crate) fn builtin_completions(prefix: &str) -> Vec<CompletionItem> {
    [
        "This",
        "assert",
        "createAlloc",
        "createGC",
        "closure",
        "protocol",
        "extern",
        "export",
        "import",
        "intCast",
        "jsModule",
        "linkSet",
        "memCopy",
        "memCopyN",
        "memSet",
        "ptrCast",
        "systemLibrary",
        "target",
        "truncate",
        "typeTrace",
        "withGC",
    ]
    .into_iter()
    .filter(|name| name.starts_with(prefix))
    .map(|name| CompletionItem {
        label: format!("@{name}"),
        detail: Some("builtin".to_string()),
    })
    .collect()
}
