//! Decodes a type-checked build value and validates configuration constraints.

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
    let fields = struct_fields(value)?;
    let executables = field_values(fields, "executables")?
        .iter()
        .map(|value| {
            let fields = struct_fields(value)?;
            Ok((
                nonempty_string(fields, "name", "Executable")?,
                nonempty_string(fields, "path", "Executable")?,
            ))
        })
        .collect::<Result<Vec<_>, ProjectError>>()?;
    let library = match field(fields, "library")? {
        ComptimeValue::OptionNone => None,
        ComptimeValue::OptionSome(value) => {
            let fields = struct_fields(value)?;
            Some((
                nonempty_string(fields, "path", "Library")?,
                string_field(fields, "soname")?,
            ))
        }
        _ => return Err(invalid_value("library")),
    };
    let dependencies = field_values(fields, "dependencies")?
        .iter()
        .map(|value| {
            let fields = struct_fields(value)?;
            Ok((
                nonempty_string(fields, "alias", "Dependency")?,
                string_field(fields, "path")?,
                string_field(fields, "git")?,
                string_field(fields, "rev")?,
            ))
        })
        .collect::<Result<Vec<_>, ProjectError>>()?;
    let targets = field_values(fields, "targets")?
        .iter()
        .map(interpret_target_options)
        .collect::<Result<Vec<_>, ProjectError>>()?;
    validate_target_keys(&targets, script_path)?;
    let defaults = struct_fields(field(fields, "defaults")?)?;
    let graph = BuildGraph {
        checks: interpret_checks(struct_fields(field(fields, "checks")?)?)?,
        name: string_field(fields, "name")?,
        source: string_field(fields, "source")?,
        tests: string_field(fields, "tests")?,
        executables,
        library,
        dependencies,
        default_target: target_value_key(field(defaults, "default_target")?)?,
        backend: string_field(defaults, "backend")?,
        profile: string_field(defaults, "profile")?,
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
    for (name, _) in &graph.executables {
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

fn interpret_target_options(
    value: &ComptimeValue,
) -> Result<(String, ProjectTargetConfig), ProjectError> {
    let fields = struct_fields(value)?;
    let runner = strings(field_values(fields, "runner")?)?;
    let llvm = struct_fields(field(fields, "llvm")?)?;
    Ok((
        target_value_key(field(fields, "target")?)?,
        ProjectTargetConfig {
            backend: None,
            runtime: ProjectRuntimeConfig {
                runner: (!runner.is_empty()).then_some(runner),
            },
            link: ProjectLinkConfig {
                dynamic_linker: optional_string(fields, "dynamic_linker")?.map(PathBuf::from),
            },
            llvm: ProjectLlvmConfig {
                cpu: optional_string(llvm, "cpu")?,
                features: strings(field_values(llvm, "features")?)?,
                relocation_model: optional_string(llvm, "relocation_model")?,
                code_model: optional_string(llvm, "code_model")?,
            },
        },
    ))
}

// These readers check the interpreter's value representation. Source types,
// field presence, and field names have already passed the shared type checker.
fn invalid_value(field: &str) -> ProjectError {
    ProjectError::Config(format!(
        "compiler produced an invalid interpreted build value for `{field}`"
    ))
}

fn field<'a>(
    fields: &'a [(String, ComptimeValue)],
    name: &str,
) -> Result<&'a ComptimeValue, ProjectError> {
    fields
        .iter()
        .find(|(field, _)| field == name)
        .map(|(_, value)| value)
        .ok_or_else(|| invalid_value(name))
}

fn struct_fields(value: &ComptimeValue) -> Result<&[(String, ComptimeValue)], ProjectError> {
    match value {
        ComptimeValue::StructValue(fields) => Ok(fields),
        _ => Err(invalid_value("struct")),
    }
}

fn field_values<'a>(
    fields: &'a [(String, ComptimeValue)],
    name: &str,
) -> Result<&'a [ComptimeValue], ProjectError> {
    match field(fields, name)? {
        ComptimeValue::Array(values) => Ok(values),
        _ => Err(invalid_value(name)),
    }
}

fn strings(values: &[ComptimeValue]) -> Result<Vec<String>, ProjectError> {
    values
        .iter()
        .map(|value| match value {
            ComptimeValue::String(value) => Ok(value.clone()),
            _ => Err(invalid_value("string array")),
        })
        .collect()
}

fn string_field(fields: &[(String, ComptimeValue)], name: &str) -> Result<String, ProjectError> {
    match field(fields, name)? {
        ComptimeValue::String(value) => Ok(value.clone()),
        _ => Err(invalid_value(name)),
    }
}

fn nonempty_string(
    fields: &[(String, ComptimeValue)],
    name: &str,
    kind: &str,
) -> Result<String, ProjectError> {
    let value = string_field(fields, name)?;
    if value.is_empty() {
        return Err(ProjectError::Config(format!(
            "`{kind}` requires a non-empty `{name}` string"
        )));
    }
    Ok(value)
}

fn optional_string(
    fields: &[(String, ComptimeValue)],
    name: &str,
) -> Result<Option<String>, ProjectError> {
    let value = string_field(fields, name)?;
    Ok((!value.is_empty()).then_some(value))
}

fn target_value_key(value: &ComptimeValue) -> Result<String, ProjectError> {
    let ComptimeValue::Variant {
        name,
        payload: None,
        ..
    } = value
    else {
        return Err(invalid_value("Target"));
    };
    match name.as_str() {
        "x86_64_linux" => Ok("x86_64-linux".to_string()),
        "aarch64_linux" => Ok("aarch64-linux".to_string()),
        "x86_64_windows" => Ok("x86_64-windows".to_string()),
        _ => Err(invalid_value("Target")),
    }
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
