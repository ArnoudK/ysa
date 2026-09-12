//! Validates the value returned by a build script and decodes its graph.

mod checks;
use super::build_script::BuildGraph;
use super::{
    ProjectError, ProjectLinkConfig, ProjectLlvmConfig, ProjectRuntimeConfig, ProjectTargetConfig,
};
use checks::interpret_checks;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};
use ysa_sema::ComptimeValue;

pub(super) fn interpret_graph(
    value: &ComptimeValue,
    script_path: &Path,
) -> Result<BuildGraph, ProjectError> {
    let fields = struct_fields(value, "Graph", script_path)?;
    reject_unknown_fields(fields, GRAPH_FIELDS, "Graph", script_path)?;

    let executables = match field_values(fields, "executables", script_path)? {
        Some(values) => Some(
            values
                .iter()
                .map(|item| {
                    let fields = struct_fields(item, "Executable", script_path)?;
                    reject_unknown_fields(fields, &["name", "path"], "Executable", script_path)?;
                    Ok((
                        string_field(fields, "name", "Executable", script_path)?,
                        string_field(fields, "path", "Executable", script_path)?,
                    ))
                })
                .collect::<Result<Vec<_>, ProjectError>>()?,
        ),
        None => None,
    };
    let library = match library_fields(fields, script_path)? {
        Some(fields) => {
            reject_unknown_fields(fields, &["path", "soname"], "Library", script_path)?;
            Some((
                string_field(fields, "path", "Library", script_path)?,
                optional_string_field(fields, "soname", "Library", script_path)?
                    .unwrap_or_default(),
            ))
        }
        None => None,
    };
    let dependencies = match field_values(fields, "dependencies", script_path)? {
        Some(values) => values
            .iter()
            .map(|item| {
                let fields = struct_fields(item, "Dependency", script_path)?;
                reject_unknown_fields(
                    fields,
                    &["alias", "path", "git", "rev"],
                    "Dependency",
                    script_path,
                )?;
                Ok((
                    string_field(fields, "alias", "Dependency", script_path)?,
                    optional_string_field(fields, "path", "Dependency", script_path)?
                        .unwrap_or_default(),
                    optional_string_field(fields, "git", "Dependency", script_path)?
                        .unwrap_or_default(),
                    optional_string_field(fields, "rev", "Dependency", script_path)?
                        .unwrap_or_default(),
                ))
            })
            .collect::<Result<Vec<_>, ProjectError>>()?,
        None => Vec::new(),
    };
    let targets = match field_values(fields, "targets", script_path)? {
        Some(values) => values
            .iter()
            .map(|item| interpret_target_options(item, script_path))
            .collect::<Result<Vec<_>, ProjectError>>()?,
        None => Vec::new(),
    };
    validate_target_keys(&targets, script_path)?;
    let (default_target, backend, profile) =
        match optional_struct(fields, "defaults", "Defaults", script_path)? {
            Some(fields) => {
                reject_unknown_fields(
                    fields,
                    &["default_target", "backend", "profile"],
                    "Defaults",
                    script_path,
                )?;
                (
                    optional_target_key_field(fields, script_path)?.unwrap_or_default(),
                    optional_string_field(fields, "backend", "Defaults", script_path)?
                        .unwrap_or_default(),
                    optional_string_field(fields, "profile", "Defaults", script_path)?
                        .unwrap_or_default(),
                )
            }
            None => (String::new(), String::new(), String::new()),
        };

    let checks = interpret_checks(fields, script_path)?;
    let graph = BuildGraph {
        checks,
        name: optional_string_field(fields, "name", "Graph", script_path)?.unwrap_or_default(),
        source: optional_string_field(fields, "source", "Graph", script_path)?.unwrap_or_default(),
        tests: optional_string_field(fields, "tests", "Graph", script_path)?.unwrap_or_default(),
        executables,
        library,
        dependencies,
        default_target,
        backend,
        profile,
        targets,
    };
    validate_graph(&graph, script_path)?;
    Ok(graph)
}

fn validate_graph(graph: &BuildGraph, script_path: &Path) -> Result<(), ProjectError> {
    use ysa_target::{BackendKind, BuildProfile};

    for (field, value, valid) in [
        (
            "backend",
            &graph.backend,
            BackendKind::parse(&graph.backend).is_some(),
        ),
        (
            "profile",
            &graph.profile,
            BuildProfile::parse(&graph.profile).is_some(),
        ),
    ] {
        if !value.is_empty() && !valid {
            return Err(ProjectError::Config(format!(
                "{} unknown Defaults.{field} `{value}`",
                script_path.display()
            )));
        }
    }
    let mut names = HashSet::new();
    for (name, _) in graph.executables.iter().flatten() {
        super::paths::validate_package_name(name, script_path)?;
        if !names.insert(name) {
            return Err(ProjectError::Config(format!(
                "{} duplicate executable target `{name}`",
                script_path.display()
            )));
        }
    }
    let mut aliases = HashSet::new();
    for (alias, _, _, _) in &graph.dependencies {
        super::paths::validate_package_name(alias, script_path)?;
        if !aliases.insert(alias) {
            return Err(ProjectError::Config(format!(
                "{} duplicate dependency alias `{alias}`",
                script_path.display()
            )));
        }
    }
    Ok(())
}

const GRAPH_FIELDS: &[&str] = &[
    "name",
    "source",
    "tests",
    "executables",
    "library",
    "dependencies",
    "defaults",
    "targets",
    "checks",
];

fn interpret_target_options(
    value: &ComptimeValue,
    script_path: &Path,
) -> Result<(String, ProjectTargetConfig), ProjectError> {
    let fields = struct_fields(value, "TargetOptions", script_path)?;
    reject_unknown_fields(
        fields,
        &["target", "dynamic_linker", "runner", "llvm"],
        "TargetOptions",
        script_path,
    )?;
    let dynamic_linker =
        optional_string_field(fields, "dynamic_linker", "TargetOptions", script_path)?
            .map(PathBuf::from);
    let runner = match field_values(fields, "runner", script_path)? {
        Some([]) | None => None,
        Some(values) => Some(
            values
                .iter()
                .map(|item| match item {
                    ComptimeValue::String(value) => Ok(value.clone()),
                    _ => Err(ProjectError::Config(format!(
                        "{} field `runner` must hold string values",
                        script_path.display()
                    ))),
                })
                .collect::<Result<Vec<_>, ProjectError>>()?,
        ),
    };
    let llvm = match optional_struct(fields, "llvm", "LlvmOptions", script_path)? {
        Some(fields) => {
            reject_unknown_fields(
                fields,
                &["cpu", "features", "relocation_model", "code_model"],
                "LlvmOptions",
                script_path,
            )?;
            let features = match field_values(fields, "features", script_path)? {
                Some(values) => values
                    .iter()
                    .map(|item| match item {
                        ComptimeValue::String(value) => Ok(value.clone()),
                        _ => Err(ProjectError::Config(format!(
                            "{} field `features` must hold string values",
                            script_path.display()
                        ))),
                    })
                    .collect::<Result<Vec<_>, ProjectError>>()?,
                None => Vec::new(),
            };
            ProjectLlvmConfig {
                cpu: optional_string_field(fields, "cpu", "LlvmOptions", script_path)?,
                features,
                relocation_model: optional_string_field(
                    fields,
                    "relocation_model",
                    "LlvmOptions",
                    script_path,
                )?,
                code_model: optional_string_field(
                    fields,
                    "code_model",
                    "LlvmOptions",
                    script_path,
                )?,
            }
        }
        None => ProjectLlvmConfig::default(),
    };
    Ok((
        target_key_field(fields, script_path)?,
        ProjectTargetConfig {
            backend: None,
            runtime: ProjectRuntimeConfig { runner },
            llvm,
            link: ProjectLinkConfig { dynamic_linker },
        },
    ))
}

fn target_key_field(
    fields: &[(String, ComptimeValue)],
    script_path: &Path,
) -> Result<String, ProjectError> {
    let Some((_, value)) = fields.iter().find(|(field, _)| field == "target") else {
        return Err(ProjectError::Config(format!(
            "{} `TargetOptions` requires a `target` enum",
            script_path.display()
        )));
    };
    target_value_key(value, "TargetOptions.target", script_path)
}

fn optional_target_key_field(
    fields: &[(String, ComptimeValue)],
    script_path: &Path,
) -> Result<Option<String>, ProjectError> {
    let Some((_, value)) = fields.iter().find(|(field, _)| field == "default_target") else {
        return Ok(None);
    };
    target_value_key(value, "Defaults.default_target", script_path).map(Some)
}

fn target_value_key(
    value: &ComptimeValue,
    field_name: &str,
    script_path: &Path,
) -> Result<String, ProjectError> {
    let ComptimeValue::Variant {
        type_name: Some(type_name),
        name,
        payload: None,
    } = value
    else {
        return Err(ProjectError::Config(format!(
            "{} `{field_name}` must be a `Target` enum member",
            script_path.display()
        )));
    };
    if type_name != "Target" {
        return Err(ProjectError::Config(format!(
            "{} `{field_name}` must be a `Target` enum member, found `{type_name}`",
            script_path.display()
        )));
    }
    match name.as_str() {
        "x86_64_linux" => Ok("x86_64-linux".to_string()),
        "aarch64_linux" => Ok("aarch64-linux".to_string()),
        "x86_64_windows" => Ok("x86_64-windows".to_string()),
        _ => Err(ProjectError::Config(format!(
            "{} unknown `Target` enum member `{name}` in `{field_name}`",
            script_path.display()
        ))),
    }
}

fn struct_fields<'a>(
    value: &'a ComptimeValue,
    expected: &str,
    script_path: &Path,
) -> Result<&'a [(String, ComptimeValue)], ProjectError> {
    match value {
        ComptimeValue::StructValue(fields) => Ok(fields),
        _ => Err(ProjectError::Config(format!(
            "{} expected a `{expected}` struct value",
            script_path.display()
        ))),
    }
}

fn reject_unknown_fields(
    fields: &[(String, ComptimeValue)],
    known: &[&str],
    kind: &str,
    script_path: &Path,
) -> Result<(), ProjectError> {
    let mut seen = HashSet::new();
    for (name, _) in fields {
        if !seen.insert(name) {
            return Err(ProjectError::Config(format!(
                "{} duplicate `{kind}` field `{name}`",
                script_path.display()
            )));
        }
        if !known.contains(&name.as_str()) {
            return Err(ProjectError::Config(format!(
                "{} unknown `{kind}` field `{name}`",
                script_path.display()
            )));
        }
    }
    Ok(())
}

/// Reads an array field without coercing scalar values into arrays.
fn field_values<'a>(
    fields: &'a [(String, ComptimeValue)],
    name: &str,
    script_path: &Path,
) -> Result<Option<&'a [ComptimeValue]>, ProjectError> {
    match fields.iter().find(|(field, _)| field == name) {
        Some((_, ComptimeValue::Array(items))) => Ok(Some(items)),
        None => Ok(None),
        Some(_) => Err(ProjectError::Config(format!(
            "{} field `{name}` must be an array",
            script_path.display()
        ))),
    }
}

/// Reads a nested struct field. Absence uses the graph's declared defaults.
fn optional_struct<'a>(
    fields: &'a [(String, ComptimeValue)],
    name: &str,
    expected: &str,
    script_path: &Path,
) -> Result<Option<&'a [(String, ComptimeValue)]>, ProjectError> {
    match fields.iter().find(|(field, _)| field == name) {
        None => Ok(None),
        Some((_, value)) => struct_fields(value, expected, script_path).map(Some),
    }
}

fn library_fields<'a>(
    fields: &'a [(String, ComptimeValue)],
    script_path: &Path,
) -> Result<Option<&'a [(String, ComptimeValue)]>, ProjectError> {
    match fields.iter().find(|(field, _)| field == "library") {
        None | Some((_, ComptimeValue::OptionNone)) => Ok(None),
        Some((_, ComptimeValue::OptionSome(value))) => {
            struct_fields(value, "Library", script_path).map(Some)
        }
        Some(_) => Err(ProjectError::Config(format!(
            "{} field `library` must be an option containing a `Library`",
            script_path.display()
        ))),
    }
}

fn string_field(
    fields: &[(String, ComptimeValue)],
    name: &str,
    kind: &str,
    script_path: &Path,
) -> Result<String, ProjectError> {
    optional_string_field(fields, name, kind, script_path)?.ok_or_else(|| {
        ProjectError::Config(format!(
            "{} `{kind}` requires a non-empty `{name}` string",
            script_path.display()
        ))
    })
}

fn read_string_field(
    fields: &[(String, ComptimeValue)],
    name: &str,
    kind: &str,
    script_path: &Path,
) -> Result<Option<String>, ProjectError> {
    match fields.iter().find(|(field, _)| field == name) {
        Some((_, ComptimeValue::String(value))) => Ok(Some(value.clone())),
        Some(_) => Err(ProjectError::Config(format!(
            "{} `{kind}` field `{name}` must be a string",
            script_path.display()
        ))),
        None => Ok(None),
    }
}

fn optional_string_field(
    fields: &[(String, ComptimeValue)],
    name: &str,
    kind: &str,
    script_path: &Path,
) -> Result<Option<String>, ProjectError> {
    Ok(read_string_field(fields, name, kind, script_path)?.filter(|value| !value.is_empty()))
}

fn validate_target_keys(
    targets: &[(String, ProjectTargetConfig)],
    script_path: &Path,
) -> Result<(), ProjectError> {
    let mut target_keys = HashSet::new();
    for (key, config) in targets {
        if !target_keys.insert(key) {
            return Err(ProjectError::Config(format!(
                "{} duplicate target options for `{key}`",
                script_path.display()
            )));
        }
        let target = ysa_target::Target::parse_native(key).ok_or_else(|| {
            ProjectError::Config(format!("{} unknown target `{key}`", script_path.display()))
        })?;
        if target.os() != ysa_target::TargetOs::Linux && config.link.dynamic_linker.is_some() {
            return Err(ProjectError::Config(format!(
                "{} target `{key}` cannot set an ELF dynamic linker",
                script_path.display()
            )));
        }
        if config
            .runtime
            .runner
            .as_ref()
            .is_some_and(|runner| runner[0].is_empty())
        {
            return Err(ProjectError::Config(format!(
                "{} target `{key}` runner command must not be empty",
                script_path.display()
            )));
        }
        for (field, value, valid) in [
            (
                "relocation_model",
                config.llvm.relocation_model.as_deref(),
                config
                    .llvm
                    .relocation_model
                    .as_deref()
                    .is_none_or(|s| ysa_target::LlvmRelocationModel::parse(s).is_some()),
            ),
            (
                "code_model",
                config.llvm.code_model.as_deref(),
                config
                    .llvm
                    .code_model
                    .as_deref()
                    .is_none_or(|s| ysa_target::LlvmCodeModel::parse(s).is_some()),
            ),
        ] {
            if !valid && let Some(value) = value {
                return Err(ProjectError::Config(format!(
                    "unknown llvm.{field} `{value}`"
                )));
            }
        }
    }
    Ok(())
}
