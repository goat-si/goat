//! Settings > Devices steps (`device_settings`): the same device service calls as the local
//! `/api/device/*` routes, for a person on another machine (its host forwards them here over Pen 2).

use goat2_contracts::{CommandError, DeviceSettingsRequest, DeviceSettingsTool};
use serde_json::Value;

use crate::api::{Reason, command_error};
use crate::core::Host;
use crate::device::toolchain::DeviceToolKind;
use crate::device::{DeviceConfigureInput, DeviceError, PhysicalIosListError};

/// A phone relay refusal keeps the device service's reason (`device_locked`,
/// `secure_screen_active`, `input_unavailable`, `invalid_input`, ...) so the asking window can
/// latch its secure-screen state on it.
fn relay_error(err: DeviceError) -> CommandError {
    let reason = if err.code == "invalid_input" {
        Reason::InvalidRequest
    } else if err.reason.starts_with("live_access_") {
        Reason::NotAllowed
    } else {
        Reason::NotAvailable
    };
    let mut error = command_error(reason, err.message);
    error.reason = err.reason;
    error.retryable = err.retryable;
    error
}

/// The refusal of a remote live request this machine's live access does not (or no longer) allow.
pub(crate) fn live_access_error(
    denied: goat2_host_kit::live_access::LiveAccessDenied,
) -> CommandError {
    let mut error = command_error(Reason::NotAllowed, denied.message());
    error.reason = denied.reason().to_owned();
    error
}

/// A failed `physicalIosList`: the public message, plus `details.recovery` when the person has a
/// next step on that machine (Linux usbmuxd), so the asking window can name it for that machine.
fn physical_ios_list_error(err: PhysicalIosListError) -> CommandError {
    let mut error = command_error(Reason::NotAvailable, err.message);
    if let Some(recovery) = err.recovery {
        error.details = Some(serde_json::json!({ "recovery": recovery }));
    }
    error
}

pub(crate) async fn run(
    host: &Host,
    request: &DeviceSettingsRequest,
) -> Result<Value, CommandError> {
    let devices = host.devices().clone();
    let unavailable = |message: String| command_error(Reason::NotAvailable, message);
    let internal = |message: String| command_error(Reason::Internal, message);
    let as_json = |state| serde_json::to_value(state).map_err(|e| e.to_string());
    match request {
        DeviceSettingsRequest::State => as_json(devices.state().await).map_err(internal),
        DeviceSettingsRequest::List {
            inspect_only,
            retry_host_id,
            update_tool,
        } => {
            let state = match update_tool {
                Some(tool) => {
                    devices
                        .update_tool(match tool {
                            DeviceSettingsTool::Hub => DeviceToolKind::Hub,
                            DeviceSettingsTool::Agent => DeviceToolKind::Agent,
                        })
                        .await
                }
                None => devices.list(*inspect_only, retry_host_id.as_deref()).await,
            }
            .map_err(|e| unavailable(e.to_string()))?;
            as_json(state).map_err(internal)
        }
        DeviceSettingsRequest::Configure {
            enable_device_support,
            enable_agent_device_access,
            onboarding_completed,
            block_sensitive_apps,
            project_agent_access,
        } => {
            let state = devices
                .configure(DeviceConfigureInput {
                    enabled: *enable_device_support,
                    agent_access_enabled: *enable_agent_device_access,
                    onboarding_completed: *onboarding_completed,
                    block_sensitive_apps: *block_sensitive_apps,
                    project_agent_access: project_agent_access.clone(),
                })
                .await
                .map_err(|e| unavailable(e.to_string()))?;
            as_json(state).map_err(internal)
        }
        DeviceSettingsRequest::PhysicalIosList => devices
            .settings_physical_ios_devices()
            .await
            .map_err(physical_ios_list_error),
        DeviceSettingsRequest::PhysicalIosControlMode {
            udid,
            allow_control,
        } => devices
            .settings_physical_ios_control_mode(udid, *allow_control)
            .await
            .map_err(unavailable),
        // A peer's picture or input runs with the remote live access ticket its arm admitted
        // (crate::ws::remote_settings): a picture taken while devices were lowered is dropped, and
        // the input is checked again right before it reaches the device.
        DeviceSettingsRequest::PhoneFrame { host_id, device_id } => {
            let ticket = goat2_host_kit::live_access::scoped_ticket();
            let frame = Box::pin(devices.relay_phone_frame(host_id.as_deref(), device_id))
                .await
                .map_err(relay_error)?;
            if let Some(Err(denied)) = ticket.as_ref().map(|t| t.check()) {
                return Err(live_access_error(denied));
            }
            serde_json::to_value(frame).map_err(|e| internal(e.to_string()))
        }
        DeviceSettingsRequest::PhoneInput {
            host_id,
            device_id,
            input,
        } => Box::pin(devices.relay_phone_input_fenced(
            host_id.as_deref(),
            device_id,
            input,
            goat2_host_kit::live_access::scoped_ticket(),
        ))
        .await
        .map_err(relay_error),
    }
}
