//! Host-backed MCP lifecycle handlers for `provider.add`, `provider.remove`, `provider.install`,
//! `provider.login`, `provider.auth_respond`, and `provider.logout` (Issue #5656).
//!
//! Local (`host == None`) and Remote (`host == Some(remote)` over Pen 2) auth flows are explicitly
//! separated into `auth_local.rs` and `auth_remote.rs` sharing the secret-safe core in
//! `auth_shared.rs`.

use goat2_contracts::MachineRef;
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;

mod auth_local;
mod auth_remote;
mod auth_remote_secret;
mod auth_shared;
mod check_wait;
pub(crate) mod handoff_driver;
mod handoff_receiver;
mod install;
mod instances;

#[cfg(test)]
mod approval_scope_tests;
#[cfg(test)]
mod fence_tests;
#[cfg(test)]
mod handoff_receiver_tests;
#[cfg(test)]
mod page_wait_tests;

/// The answer to an agent while the Vault fence is on. It asked for another program, home folder or sign-in of an account, and
/// GOAT starts some of those without the fence. It holds for another machine as well: an agent there would get around its own
/// fence with the help of this one. None without a fence.
fn refused_by_fence() -> Option<SurfaceResult> {
    goat2_engine_api::vault_fence::installed()?;
    Some(SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "vault_fence",
        "The Vault fence is on, so an agent cannot add, install, sign in or remove a provider account, here or on another machine. Ask the person to do it in GOAT's own window on the computer that has the account, in Settings > Providers.",
        false,
    ))
}

/// Dispatch any of the 6 provider lifecycle MCP paths.
pub(crate) async fn handle_host(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Option<SurfaceResult> {
    match path {
        "provider.add" => Some(instances::handle_add(host, caller, args).await),
        "provider.remove" => Some(instances::handle_remove(host, caller, args).await),
        "provider.install" => Some(install::handle_install(host, caller, args).await),
        "provider.login" => Some(handle_login(host, caller, args).await),
        "provider.auth_respond" => Some(handle_auth_respond(host, caller, args).await),
        "provider.logout" => Some(handle_logout(host, caller, args).await),
        _ => None,
    }
}

async fn handle_login(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let decoded: goat2_host_ports::mcp::provider_lifecycle::ProviderLoginArgs =
        match serde_json::from_value(args) {
            Ok(v) => v,
            Err(err) => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    err.to_string(),
                    false,
                );
            }
        };
    // Cancelling leaves the sign-in as it was.
    if decoded
        .action
        .as_deref()
        .is_none_or(|action| action == "start")
        && let Some(refused) = refused_by_fence()
    {
        return refused;
    }
    let target =
        match crate::control::remote_settings::resolve_target(host, decoded.host.as_deref()) {
            Ok(t) => t,
            Err(res) => return res,
        };
    match target {
        None => auth_local::handle_login(host, caller, decoded).await,
        Some(remote) => auth_remote::handle_login(host, caller, decoded, remote).await,
    }
}

async fn handle_auth_respond(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    if let Some(refused) = refused_by_fence() {
        return refused;
    }
    let decoded: goat2_host_ports::mcp::provider_lifecycle::ProviderAuthRespondArgs =
        match serde_json::from_value(args) {
            Ok(v) => v,
            Err(err) => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    err.to_string(),
                    false,
                );
            }
        };
    let target =
        match crate::control::remote_settings::resolve_target(host, decoded.host.as_deref()) {
            Ok(t) => t,
            Err(res) => return res,
        };
    match target {
        None => auth_local::handle_auth_respond(host, caller, decoded).await,
        Some(remote) => auth_remote::handle_auth_respond(host, caller, decoded, remote).await,
    }
}

async fn handle_logout(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    if let Some(refused) = refused_by_fence() {
        return refused;
    }
    let decoded: goat2_host_ports::mcp::provider_lifecycle::ProviderLogoutArgs =
        match serde_json::from_value(args) {
            Ok(v) => v,
            Err(err) => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    err.to_string(),
                    false,
                );
            }
        };
    let target =
        match crate::control::remote_settings::resolve_target(host, decoded.host.as_deref()) {
            Ok(t) => t,
            Err(res) => return res,
        };
    match target {
        None => auth_local::handle_logout(host, caller, decoded).await,
        Some(remote) => auth_remote::handle_logout(host, caller, decoded, remote).await,
    }
}

/// Record a durable, redacted C4 audit entry in `<dataDir>/logs/host.jsonl`.
/// Never records raw secrets, OAuth URLs, codes, or tokens.
pub(super) fn audit_lifecycle(
    host: &Host,
    caller: &Caller,
    action: &str,
    machine: Option<&MachineRef>,
    instance_id: &str,
    outcome: &str,
    extra: Value,
) {
    let Some(diag) = host.diagnostics() else {
        return;
    };
    let mut fields = json!({
        "action": action,
        "threadId": caller.thread_id.as_str(),
        "instanceId": instance_id,
        "scope": if machine.is_some() { "remote" } else { "local" },
        "outcome": outcome,
    });
    if let Some(m) = machine
        && let Some(obj) = fields.as_object_mut()
    {
        obj.insert("machineNodeId".to_owned(), json!(m.node_id));
    }
    if let (Some(dst), Some(src)) = (fields.as_object_mut(), extra.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    diag.host_log().record(
        crate::diagnostics::HostLogLevel::Info,
        "provider.lifecycle",
        format!("provider lifecycle {action} ({outcome})"),
        Some(fields),
    );
}
