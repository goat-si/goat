//! Closed deserializer and helpers for peer UI settings and provider frames
//! (`PeerRpcBody::UiSettings` and `/mesh/panel_stream` settings/providers feeds).

use goat2_contracts::{ClientFrame, MachineRef};
use serde_json::Value;

const ALLOWED_SETTINGS_TYPES: &[&str] = &[
    "subscribe_settings",
    "subscribe_providers",
    "update_settings",
    "set_provider_instance",
    "delete_provider_instance",
    "refresh_providers",
    // Provider setup on the target (MESH_CAP_UI_REMOTE_PROVIDER_SETUP): install, reinstall,
    // cancel and sign-out carry no secret; sign-in answers and API keys stay off Pen 2.
    "provider_install_start",
    "provider_install_cancel",
    "provider_auth_logout",
];

/// Closed deserializer for `PeerRpcBody::UiSettings`: accepts only the allowlisted settings and
/// provider frames and refuses any frame carrying `machine` (no two-hop forwarding).
pub fn deserialize_ui_settings<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Box<ClientFrame>, D::Error> {
    use serde::Deserialize;
    use serde::de::Error;
    let value = Value::deserialize(d)?;
    let object = value
        .as_object()
        .ok_or_else(|| D::Error::custom("expected UI settings frame"))?;
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| D::Error::custom("missing UI settings frame type"))?;
    if !ALLOWED_SETTINGS_TYPES.contains(&kind) {
        return Err(D::Error::custom("unsupported UI settings frame"));
    }
    if object.contains_key("machine") {
        return Err(D::Error::custom(
            "peer settings frame must not carry machine",
        ));
    }
    let frame: ClientFrame = serde_json::from_value(value).map_err(D::Error::custom)?;
    Ok(Box::new(frame))
}

/// Returns the target `machine` of a settings or provider frame, if present.
pub fn settings_machine(frame: &ClientFrame) -> Option<&MachineRef> {
    match frame {
        ClientFrame::SubscribeSettings { machine, .. }
        | ClientFrame::SubscribeProviders { machine, .. }
        | ClientFrame::UpdateSettings { machine, .. }
        | ClientFrame::SetProviderInstance { machine, .. }
        | ClientFrame::DeleteProviderInstance { machine, .. }
        | ClientFrame::RefreshProviders { machine, .. }
        | ClientFrame::ProviderInstallStart { machine, .. }
        | ClientFrame::ProviderInstallCancel { machine, .. }
        | ClientFrame::ProviderAuthLogout { machine, .. } => machine.as_ref(),
        _ => None,
    }
}

/// Clears `machine` on an allowlisted settings or provider frame before forwarding to the peer.
/// Returns `false` for non-settings frames.
pub fn clear_settings_machine(frame: &mut ClientFrame) -> bool {
    match frame {
        ClientFrame::SubscribeSettings { machine, .. }
        | ClientFrame::SubscribeProviders { machine, .. }
        | ClientFrame::UpdateSettings { machine, .. }
        | ClientFrame::SetProviderInstance { machine, .. }
        | ClientFrame::DeleteProviderInstance { machine, .. }
        | ClientFrame::RefreshProviders { machine, .. }
        | ClientFrame::ProviderInstallStart { machine, .. }
        | ClientFrame::ProviderInstallCancel { machine, .. }
        | ClientFrame::ProviderAuthLogout { machine, .. } => {
            *machine = None;
            true
        }
        _ => false,
    }
}

/// True for the provider setup frames (install, cancel, sign-out) that only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_PROVIDER_SETUP] accepts: older peers decode the allowlist
/// closed and would refuse the whole request.
pub fn is_provider_setup_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::ProviderInstallStart { .. }
            | ClientFrame::ProviderInstallCancel { .. }
            | ClientFrame::ProviderAuthLogout { .. }
    )
}

/// True for settings or provider frames that mutate persisted state on the owning host
/// (transport drop mid-flight must report `unknown_outcome`, and the receiving peer must finish
/// its dedupe record even if the stream closes).
pub fn is_mutating_settings_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::UpdateSettings { .. }
            | ClientFrame::SetProviderInstance { .. }
            | ClientFrame::DeleteProviderInstance { .. }
            | ClientFrame::ProviderInstallStart { .. }
            | ClientFrame::ProviderInstallCancel { .. }
            | ClientFrame::ProviderAuthLogout { .. }
    )
}

#[cfg(test)]
#[path = "remote_settings_tests.rs"]
mod tests;
