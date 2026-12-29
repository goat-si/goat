//! Peer request-id scoping, provider-flow execution, fleet-routing / device-relay / codex-hooks
//! handlers, and boxed command dispatch helpers for remote settings RPCs.

use goat2_contracts::{
    ClientFrame, CommandError, CommandValue, ProviderAccountEdit, ProviderCodeMode,
    ProviderInstanceId,
};
use goat2_host_core::core::Host;
use serde_json::{Value, json};

use super::filter::PeerSecretFilter;
use crate::api::{Reason, WsHost, command_error};

/// File in the data dir holding this host's salt for peer request keys (32 random bytes, 0600).
pub(super) const PEER_KEY_SALT_FILE: &str = "peer-request-key-salt";

/// Executes a peer-authenticated `codex_hooks` request against `host` and redacts all display
/// fields through [`PeerSecretFilter`] (used by both `UiSettings` and `UiThreadPanel`).
pub(in crate::ws_remote) async fn run_filtered_codex_hooks(
    host: &Host,
    request: goat2_contracts::CodexHooksRequest,
) -> Result<Value, CommandError> {
    let filter = PeerSecretFilter::new(host);
    let mut result = match host.codex_hooks(request).await {
        Some(Ok(result)) => result,
        Some(Err(err)) => return Err(filter.redact_error(err)),
        None => {
            return Err(command_error(
                Reason::NotAvailable,
                "Codex hooks are not available on this host.",
            ));
        }
    };
    filter.redact_codex_hooks_result(&mut result);
    let cmd_value = CommandValue {
        codex_hooks: Some(Box::new(result)),
        ..CommandValue::default()
    };
    serde_json::to_value(cmd_value).map_err(|e| command_error(Reason::Internal, e.to_string()))
}

/// The method a sign-in started from another machine uses when no method was explicitly chosen,
/// or None to keep the requested method. Codex: default (`None`) prefers "chatgpt-device-code"
/// so remote/headless machines work without a browser callback, while an explicit "chatgpt"
/// request stays on browser OAuth (supported via automatic loopback relay and manual callback
/// URL paste).
pub(crate) fn remote_sign_in_method(driver: &str, method: Option<&str>) -> Option<&'static str> {
    match (driver, method) {
        ("codex", None) => Some("chatgpt-device-code"),
        _ => None,
    }
}

/// The owner's key for a peer's provider step: stable for one (sending machine, id) pair across
/// restarts, distinct across machines, and not derivable by a local client: the digest is keyed
/// with this host's private salt ([peer_key_salt]), so no id a local window picks can collide with
/// it (review R1 P2). Hex digest, under the 256-character frame limit.
pub(super) fn peer_scoped_provider_request_id(
    salt: &[u8],
    peer_node_id: &str,
    client_request_id: &str,
) -> String {
    use sha2::Digest;
    let mut digest = sha2::Sha256::new();
    digest.update(b"goat2-peer-provider-flow\0");
    digest.update(salt);
    digest.update(b"\0");
    digest.update(peer_node_id.as_bytes());
    digest.update(b"\0");
    digest.update(client_request_id.as_bytes());
    format!("peer-provider-{:x}", digest.finalize())
}

/// This host's private salt for peer request keys, made once and kept in the data dir so a retry
/// after a restart maps to the same key.
pub(super) fn peer_key_salt(data_dir: &std::path::Path) -> Result<Vec<u8>, Box<CommandError>> {
    let path = data_dir.join(PEER_KEY_SALT_FILE);
    if let Ok(bytes) = std::fs::read(&path)
        && bytes.len() == 32
    {
        return Ok(bytes);
    }
    let mut salt = Vec::with_capacity(32);
    salt.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    salt.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    let unavailable = |_| {
        Box::new(command_error(
            Reason::Internal,
            "this host could not keep its peer key salt",
        ))
    };
    let tmp = data_dir.join(format!("{PEER_KEY_SALT_FILE}.{}", uuid::Uuid::new_v4()));
    {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp).map_err(unavailable)?;
        file.write_all(&salt)
            .and_then(|()| file.sync_all())
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                unavailable(e)
            })?;
    }
    // A salt another step wrote first wins: hard_link fails when the file exists.
    let linked = std::fs::hard_link(&tmp, &path);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(salt),
        Err(_) => match std::fs::read(&path) {
            Ok(bytes) if bytes.len() == 32 => Ok(bytes),
            _ => Err(Box::new(command_error(
                Reason::Internal,
                "this host could not keep its peer key salt",
            ))),
        },
    }
}

/// Validates and scopes a non-empty peer `client_request_id` using this host's private salt and
/// the Pen-proved `peer_node_id`.
pub(super) fn scope_peer_request_id(
    host: &Host,
    peer_node_id: &str,
    client_request_id: &mut String,
) -> Result<(), Box<CommandError>> {
    if client_request_id.trim().is_empty() {
        return Err(Box::new(command_error(
            Reason::InvalidRequest,
            "clientRequestId is required",
        )));
    }
    let salt = peer_key_salt(&host.options().data_dir)?;
    *client_request_id = peer_scoped_provider_request_id(&salt, peer_node_id, client_request_id);
    Ok(())
}

/// Executes one authenticated peer `UiProviderFlow` frame (install, sign-in, sign-out, ACP
/// registry) on this host, the machine that owns the provider: its own CLI, credential store and
/// install folder. `peer_node_id` is the Pen-proved sender; it scopes the step's request key. The
/// reply carries only the step's state (a sign-in link and device code are what the provider shows
/// a person); this host's own secrets are redacted from it and from any error.
pub(crate) async fn execute_peer_provider_flow_frame(
    host: &Host,
    mut frame: Box<ClientFrame>,
    peer_node_id: &str,
) -> Result<Value, CommandError> {
    use goat2_host_peer::remote_settings::{
        is_provider_flow_frame, provider_flow_machine, provider_flow_request_id_mut,
    };
    if provider_flow_machine(&frame).is_some() {
        return Err(command_error(
            Reason::InvalidRequest,
            "peer provider step frame must not carry machine",
        ));
    }
    if !is_provider_flow_frame(&frame) {
        return Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote provider step",
        ));
    }
    if let Some(client_request_id) = provider_flow_request_id_mut(&mut frame) {
        scope_peer_request_id(host, peer_node_id, client_request_id).map_err(|e| *e)?;
    }
    // A sign-in whose provider finishes it on this machine's own loopback (Codex's ChatGPT browser
    // login: Codex's local login server) cannot finish in a browser on the person's machine; the
    // same account signs in with that provider's device code instead (owner 2026-12-07).
    if let ClientFrame::ProviderAuthStart {
        instance_id,
        method_id,
        ..
    } = &mut *frame
    {
        let driver = host
            .provider_registry()
            .current()
            .unwrap_or_default()
            .into_iter()
            .find(|e| e.instance_id == *instance_id)
            .map(|e| e.driver);
        if let Some(device) = driver.and_then(|d| remote_sign_in_method(&d, method_id.as_deref())) {
            *method_id = Some(device.to_owned());
        }
    }
    let filter = PeerSecretFilter::new(host);
    let result: Result<Value, CommandError> = async {
        let mut value = boxed_command(host, *frame).await?;
        if let Some(state) = value.auth_state.as_mut() {
            filter.sanitize_auth_state(state);
        }
        if let Some(state) = value.install_state.as_mut() {
            filter.sanitize_install_state(state);
        }
        let mut value_json = serde_json::to_value(value)
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
        crate::control::redact_host_value(host, &mut value_json);
        Ok(value_json)
    }
    .await;
    result.map_err(|err| filter.redact_error(err))
}

/// Fleet > Routing's Remote MCP Connect on this machine for a person on another one: the same calls as
/// the local `/api/fleet/remote-mcp/*` routes. Runs outside the request-key store, so a new client
/// token is never kept here (a retried mint makes a second token, which the person can revoke).
pub(super) async fn peer_fleet_routing(
    host: &Host,
    request: goat2_contracts::FleetRoutingRequest,
) -> Result<Value, CommandError> {
    use goat2_contracts::FleetRoutingRequest as R;
    use goat2_host_kit::fleet_routing::{
        OpenCodexInputs, UpdateRoutingSettingsBody, apply_routing_update, build_runtime_status,
    };
    // This machine's routing: the same checks as its own routes, with its own Tailscale read.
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
                apply_routing_update(host.settings_store(), patch, &tailscale).map_err(|err| {
                    let reason = if err.status == 409 {
                        Reason::NotAvailable
                    } else {
                        Reason::InvalidRequest
                    };
                    command_error(reason, err.message)
                })?
            }
            _ => host.settings_store().get(),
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
        R::RuntimeStatus | R::RoutingSettings { .. } => Err(crate::api::RemoteMcpHttpError::new(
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

/// A peer's phone picture or input (the relay kinds of `device_settings`): every string passes the
/// filter except a phone picture, which is pixels the device service decoded and re-encoded as a bare
/// JPEG (`phone_relay::reencode_frame`), not text.
#[inline(never)]
pub(super) async fn peer_device_relay(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
    own: ClientFrame,
) -> Result<Value, CommandError> {
    let picture = matches!(
        &own,
        ClientFrame::DeviceSettings {
            request: goat2_contracts::DeviceSettingsRequest::PhoneFrame { .. },
            ..
        }
    );
    if !picture {
        return run_filtered(host, filter, own).await;
    }
    let value = boxed_command(host, own).await?;
    let mut value_json =
        serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    let pixels = value_json
        .pointer_mut("/deviceSettings/frame/dataBase64")
        .map(Value::take);
    filter.redact_host_and_value(&mut value_json);
    if let (Some(pixels), Some(slot)) = (
        pixels,
        value_json.pointer_mut("/deviceSettings/frame/dataBase64"),
    ) {
        *slot = pixels;
    }
    Ok(value_json)
}

/// [WsHost::command] built and polled in its own boxed frame, its answer boxed. A debug build keeps
/// every temporary of an async fn in its stack frame: a 7.3 KB `CommandValue` held inline at each
/// call in the settings match made that frame (and every command run below it) about 300 KiB.
pub(crate) fn boxed_command(
    host: &Host,
    frame: ClientFrame,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Box<CommandValue>, CommandError>> + Send + '_>,
> {
    Box::pin(async move { WsHost::command(host, frame).await.map(Box::new) })
}

/// Runs a frame as this host's own command and passes every string of the reply through the
/// host-wide redaction and the peer short-secret filter.
pub(super) async fn run_filtered(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
    frame: ClientFrame,
) -> Result<Value, CommandError> {
    let value = boxed_command(host, frame).await?;
    filtered_value(filter, &value).map_err(|e| *e)
}

/// A command's answer as another machine may see it.
pub(super) fn filtered_value(
    filter: &PeerSecretFilter<'_>,
    value: &CommandValue,
) -> Result<Value, Box<CommandError>> {
    let mut value_json = serde_json::to_value(value)
        .map_err(|e| Box::new(command_error(Reason::Internal, e.to_string())))?;
    filter.redact_host_and_value(&mut value_json);
    Ok(value_json)
}

/// Target-side atomic partial patch of an existing provider instance (`enabled` and/or
/// `code_mode`), serialized under `command_lock`, deduplicated by `client_request_id`, and
/// applied under the providers writer lock so concurrent renames, enables, or deletes are never
/// clobbered or undone.
pub(crate) async fn execute_peer_patch_provider_instance(
    host: &Host,
    client_request_id: String,
    instance_id: ProviderInstanceId,
    enabled: Option<bool>,
    code_mode: Option<ProviderCodeMode>,
) -> Result<Value, CommandError> {
    let filter = PeerSecretFilter::new(host);
    let id = instance_id.as_str().to_owned();
    let result: Result<Value, CommandError> = async {
        let (next_enabled, effective_code_mode) =
            goat2_host_core::core::commands::patch_existing_provider_instance_idempotent(
                host,
                client_request_id,
                id.clone(),
                enabled,
                code_mode,
            )
            .await?;
        let mut out = json!({
            "instanceId": id,
            "enabled": next_enabled,
            "codeMode": effective_code_mode,
        });
        crate::control::redact_host_value(host, &mut out);
        Ok(out)
    }
    .await;
    result.map_err(|err| filter.redact_error(err))
}

/// One account edit from another machine, applied here under this host's command lock. The answer is the
/// CommandValue the same edit gets on this machine, with this host's secrets taken out.
pub(crate) async fn execute_peer_patch_provider_accounts(
    host: &Host,
    client_request_id: String,
    driver: String,
    edit: ProviderAccountEdit,
) -> Result<Value, CommandError> {
    let filter = PeerSecretFilter::new(host);
    let edited = Box::pin(
        goat2_host_core::core::commands::patch_provider_accounts_for_peer(
            host,
            client_request_id,
            driver,
            edit,
        ),
    )
    .await
    .map_err(|err| filter.redact_error(err))?;
    let mut value =
        serde_json::to_value(edited).map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    filter.redact_host_and_value(&mut value);
    Ok(value)
}
