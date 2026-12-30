use goat2_contracts::{CloudAgentLifecycle, CloudAgentModel, CloudAgentSpawnRequest};

use crate::drivers::{DriverError, SessionUpdate};

/// The state of a session its provider does not report to GOAT. Idle, and without an active run.
pub(in crate::drivers) fn not_reported(message: &str) -> SessionUpdate {
    SessionUpdate {
        lifecycle: Some(CloudAgentLifecycle::Unknown("not_reported".into())),
        message: Some(message.to_owned()),
        is_note: true,
        ..SessionUpdate::default()
    }
}

/// A model name that is passed on as one argument.
pub(in crate::drivers) fn model_of(
    input: &CloudAgentSpawnRequest,
) -> Result<Option<String>, DriverError> {
    let Some(model) = input.model.as_deref().map(str::trim) else {
        return Ok(None);
    };
    if model.is_empty() || model.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(DriverError::Refused(
            "This is not a model name, so nothing was started.".into(),
        ));
    }
    Ok(Some(model.to_owned()))
}

/// An effort level that is passed on as one argument: one of the levels the program takes.
pub(in crate::drivers) fn effort_of(
    input: &CloudAgentSpawnRequest,
    levels: &[&str],
) -> Result<Option<String>, DriverError> {
    let Some(effort) = input.effort.as_deref().map(str::trim) else {
        return Ok(None);
    };
    if levels.contains(&effort) {
        return Ok(Some(effort.to_owned()));
    }
    Err(DriverError::Refused(format!(
        "This is not an effort level the program takes ({}), so nothing was started.",
        levels.join(", ")
    )))
}

/// The models with only the effort levels the program's option takes.
pub(in crate::drivers) fn with_levels(
    mut models: Vec<CloudAgentModel>,
    levels: &[&str],
) -> Vec<CloudAgentModel> {
    for model in &mut models {
        model
            .efforts
            .retain(|effort| levels.contains(&effort.as_str()));
    }
    models
}

pub(in crate::drivers) fn not_offered() -> DriverError {
    DriverError::Refused("The provider does not offer this step.".into())
}
