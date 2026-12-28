//! The parameters every device call starts with, and the last look at the pauses before one that acts.

use serde_json::{Value, json};

use crate::protocol::{CommandTarget, PhoneCommand, PhoneError};

/// [target_params] for a call that acts on the device. Fails, with nothing sent, when the device was paused since the command
/// was given. Every such call takes its parameters from here, so none goes out unchecked.
pub(super) fn input_params(target: &CommandTarget) -> Result<Value, PhoneError> {
    target.check_pause()?;
    Ok(target_params(target))
}

/// The same for one command. Looking and letting go stay possible.
pub(super) fn command_params(
    target: &CommandTarget,
    commands: &[PhoneCommand],
) -> Result<Value, PhoneError> {
    let harmless = |c: &PhoneCommand| {
        matches!(
            c,
            PhoneCommand::Observe
                | PhoneCommand::ReleaseHid
                | PhoneCommand::WaitFor { .. }
                | PhoneCommand::WaitGone { .. }
                | PhoneCommand::WaitStable { .. }
        )
    };
    if commands.iter().all(harmless) {
        return Ok(target_params(target));
    }
    input_params(target)
}

pub(super) fn target_params(target: &CommandTarget) -> Value {
    let mut map = serde_json::Map::new();
    map.insert(
        "deviceId".to_owned(),
        Value::String(target.device_id.clone()),
    );
    if let Some(epoch) = target.control_epoch {
        map.insert("controlEpoch".to_owned(), json!(epoch));
    }
    if let Some(ref cid) = target.command_id {
        map.insert("commandId".to_owned(), Value::String(cid.clone()));
    }
    if let Some(ref pin) = target.device_pin {
        map.insert("devicePin".to_owned(), Value::String(pin.clone()));
    }
    Value::Object(map)
}
