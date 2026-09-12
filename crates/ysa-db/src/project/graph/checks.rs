//! Strict decoding of build checks; no coercions or implicit numeric limits.

use crate::{BuildChecks, project::ProjectError};
use std::path::Path;
use ysa_sema::ComptimeValue;

pub(super) fn interpret_checks(
    fields: &[(String, ComptimeValue)],
    script: &Path,
) -> Result<BuildChecks, ProjectError> {
    let Some(fields) = super::optional_struct(fields, "checks", "Checks", script)? else {
        return Ok(BuildChecks::default());
    };
    super::reject_unknown_fields(
        fields,
        &[
            "forbid_recursion",
            "no_external_dependencies",
            "max_line_width",
            "max_function_body_length",
        ],
        "Checks",
        script,
    )?;
    Ok(BuildChecks {
        forbid_recursion: boolean(fields, "forbid_recursion")?,
        no_external_dependencies: boolean(fields, "no_external_dependencies")?,
        max_line_width: limit(fields, "max_line_width")?,
        max_function_body_length: limit(fields, "max_function_body_length")?,
    })
}

fn boolean(fields: &[(String, ComptimeValue)], name: &str) -> Result<bool, ProjectError> {
    match fields.iter().find(|(field, _)| field == name) {
        None => Ok(false),
        Some((_, ComptimeValue::Bool(value))) => Ok(*value),
        Some(_) => Err(ProjectError::Config(format!(
            "Checks.{name} must be a bool"
        ))),
    }
}

fn limit(fields: &[(String, ComptimeValue)], name: &str) -> Result<Option<u32>, ProjectError> {
    match fields.iter().find(|(field, _)| field == name) {
        None | Some((_, ComptimeValue::OptionNone)) => return Ok(None),
        Some((_, ComptimeValue::OptionSome(value))) => {
            if let ComptimeValue::Int(value) = value.as_ref()
                && let Ok(value @ 1..) = u32::try_from(*value)
            {
                return Ok(Some(value));
            }
        }
        Some(_) => {}
    }
    Err(ProjectError::Config(format!(
        "Checks.{name} must be None or Some of a positive u32 (1..4294967295)"
    )))
}
