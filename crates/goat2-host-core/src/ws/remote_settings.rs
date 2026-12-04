//! Host-side execution of authenticated peer `PeerRpcBody::UiSettings` frames
//! (`MESH_CAP_UI_REMOTE_SETTINGS`, `PeerCapability::ManageSettings`).
//!
//! Unary settings/provider reads (`subscribe_settings`, `subscribe_providers`), refreshes
//! (`refresh_providers`), and mutations (`update_settings`, `set_provider_instance`,
//! `delete_provider_instance`) travel over `/mesh/rpc` (`PeerRpcBody::UiSettings`).
//! Live subscriptions travel over `/mesh/panel_stream`. Never bounces two hops; never logs
//! or echoes provider `environment` or secret config values.

use goat2_contracts::{ClientFrame, CommandError};
use serde_json::{Value, json};

use crate::api::{Reason, WsHost, command_error};
use crate::core::Host;

pub(crate) use goat2_host_peer::remote_settings::{
    clear_settings_machine, is_mutating_settings_frame, settings_machine,
};

/// Executes one authenticated peer `UiSettings` frame locally on this host.
pub(crate) async fn execute_peer_settings_frame(
    host: &Host,
    mut frame: Box<ClientFrame>,
) -> Result<Value, CommandError> {
    if settings_machine(&frame).is_some() {
        return Err(command_error(
            Reason::InvalidRequest,
            "peer settings frame must not carry machine",
        ));
    }
    if !clear_settings_machine(&mut frame) {
        return Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote settings frame",
        ));
    }

    match *frame {
        ClientFrame::SubscribeSettings { .. } => {
            let settings = host.inner.settings.get();
            Ok(json!({
                "settings": settings,
                "externalMcpInjectionEnabled": true,
            }))
        }
        ClientFrame::SubscribeProviders { .. } => {
            let Some(providers) = host
                .providers_ready(crate::providers::FIRST_LIST_WAIT)
                .await
            else {
                return Err(goat2_contracts::CommandError {
                    code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                    reason: "providers_unavailable".into(),
                    message: "Provider checks are still running; call again in a minute.".into(),
                    retryable: true,
                    details: None,
                });
            };
            Ok(json!({
                "providers": providers,
                "providerHandoff": WsHost::provider_handoff(host),
            }))
        }
        ClientFrame::RefreshProviders { .. } => {
            let value = Box::pin(WsHost::command(host, *frame)).await?;
            let providers = host.inner.providers.current().unwrap_or_default();
            Ok(json!({
                "providers": providers,
                "providerHandoff": WsHost::provider_handoff(host),
                "value": value,
            }))
        }
        ClientFrame::UpdateSettings { .. }
        | ClientFrame::SetProviderInstance { .. }
        | ClientFrame::DeleteProviderInstance { .. } => {
            let value = Box::pin(WsHost::command(host, *frame)).await?;
            serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))
        }
        _ => Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote settings frame",
        )),
    }
}
