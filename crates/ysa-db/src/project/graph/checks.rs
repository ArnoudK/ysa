//! Decodes typed build checks and validates source-limit lower bounds.

use crate::{BuildChecks, project::ProjectError};
use ysa_sema::ComptimeValue;

pub(super) fn interpret_checks(
    fields: &[(String, ComptimeValue)],
) -> Result<BuildChecks, ProjectError> {
    Ok(BuildChecks {
        forbid_recursion: boolean(fields, "forbid_recursion")?,
        no_external_dependencies: boolean(fields, "no_external_dependencies")?,
        require_fixed_width_integers: boolean(fields, "require_fixed_width_integers")?,
        max_line_width: limit(fields, "max_line_width", 1)?,
        max_function_body_length: limit(fields, "max_function_body_length", 1)?,
        max_nesting: limit(fields, "max_nesting", 0)?,
    })
}

fn boolean(fields: &[(String, ComptimeValue)], name: &str) -> Result<bool, ProjectError> {
    match super::field(fields, name)? {
        ComptimeValue::Bool(value) => Ok(*value),
        _ => Err(super::invalid_value(name)),
    }
}

fn limit(
    fields: &[(String, ComptimeValue)],
    name: &str,
    minimum: u32,
) -> Result<Option<u32>, ProjectError> {
    match super::field(fields, name)? {
        ComptimeValue::OptionNone => Ok(None),
        ComptimeValue::OptionSome(value) => {
            let ComptimeValue::Int(value) = value.as_ref() else {
                return Err(super::invalid_value(name));
            };
            let value = u32::try_from(*value).map_err(|_| super::invalid_value(name))?;
            if value < minimum {
                return Err(ProjectError::Config(format!(
                    "Checks.{name} must be in {minimum}..4294967295"
                )));
            }
            Ok(Some(value))
        }
        _ => Err(super::invalid_value(name)),
    }
}
