//! Fleet > Routing on this machine: its proxy routing and its Remote MCP Connect, for a person on another machine and
//! for a control plan.

use goat2_contracts::CommandError;
use goat2_host_kit::settings::SettingsStore;
use serde_json::{Value, json};

use crate::api::{Reason, RemoteMcpHttpError, WsHost, command_error};

/// The same calls as the local `/api/fleet/*` routes. Runs outside the request-key store, so a new client token is
/// never kept here (a retried mint makes a second token, which the person can revoke).
pub async fn apply_fleet_routing<H: WsHost>(
    host: &H,
    settings_store: &SettingsStore,
    request: goat2_contracts::FleetRoutingRequest,
) -> Result<Value, CommandError> {
    use goat2_contracts::FleetRoutingRequest as R;
    use goat2_host_kit::fleet_routing::{
        OpenCodexInputs, UpdateRoutingSettingsBody, apply_routing_update, build_runtime_status,
    };
    if matches!(request, R::RuntimeStatus | R::RoutingSettings { .. }) {
        let tailscale = tokio::task::spawn_blocking(goat2_fleet::naming::read_tailscale)
            .await
            .unwrap_or_else(|_| goat2_fleet::naming::TailscaleRead::missing());
        let providers = WsHost::current_providers(host);
        let codex = OpenCodexInputs {
            providers_known: providers.is_some(),
            has_enabled_codex: providers
                .as_ref()
                .is_some_and(|list| list.iter().any(|p| p.driver == "codex" && p.enabled)),
            follows_home: WsHost::auto_update_state(host).map(|auto| auto.follows_home.is_some()),
        };
        let settings = match request {
            R::RoutingSettings {
                tailscale_proxy_routing,
                cli_proxy_enabled,
                cli_proxy_endpoint,
            } => {
                let patch = UpdateRoutingSettingsBody {
                    tailscale_proxy_routing,
                    cli_proxy_enabled,
                    cli_proxy_endpoint: cli_proxy_endpoint.map(Some),
                };
                apply_routing_update(settings_store, patch, &tailscale).map_err(|err| {
                    let reason = if err.status == 409 {
                        Reason::NotAvailable
                    } else {
                        Reason::InvalidRequest
                    };
                    command_error(reason, err.message)
                })?
            }
            _ => settings_store.get(),
        };
        return serde_json::to_value(build_runtime_status(&codex, &settings, &tailscale))
            .map_err(|e| command_error(Reason::Internal, e.to_string()));
    }
    let out = match request {
        R::RemoteMcpStatus => WsHost::remote_mcp_status(host).await,
        R::RemoteMcpSettings {
            enabled,
            default_scope,
        } => {
            let mut body = serde_json::Map::new();
            if let Some(enabled) = enabled {
                body.insert("enabled".into(), json!(enabled));
            }
            if let Some(scope) = default_scope {
                body.insert("defaultScope".into(), json!(scope));
            }
            WsHost::remote_mcp_update_settings(host, Value::Object(body)).await
        }
        R::RemoteMcpGrant {
            label,
            scope,
            ttl_days,
            confirm_autonomous,
        } => {
            let mut body = json!({ "label": label, "scope": scope, "ttlDays": ttl_days });
            if let Some(confirm) = confirm_autonomous {
                body["confirmAutonomous"] = json!(confirm);
            }
            WsHost::remote_mcp_create_grant(host, body).await
        }
        R::RemoteMcpRevoke { grant_id } => WsHost::remote_mcp_revoke_grant(host, &grant_id).await,
        R::RemoteMcpRevokeAll => WsHost::remote_mcp_revoke_all(host).await,
        R::RuntimeStatus | R::RoutingSettings { .. } => Err(RemoteMcpHttpError::new(
            500,
            "internal",
            "routing is answered above",
        )),
    };
    out.map_err(|err| {
        let reason = match err.status {
            400 | 422 => Reason::InvalidRequest,
            401 | 403 => Reason::NotAllowed,
            404 | 409 | 503 => Reason::NotAvailable,
            _ => Reason::Internal,
        };
        command_error(reason, err.message)
    })
}
