//! `goat2 connect status` and the legacy `goat2-host connect` report: host attachment proof, mesh
//! membership counts and relay mode.

use std::path::Path;

use goat2_contracts::{AccountAuthStatus, AccountState, ConnectRelayMode, ConnectStatus};
use serde_json::{Value, json};

use super::account::{load_local_account_state, merge_account_status, parse_account_from_pen};
use super::pen_control::{PenControlError, PenControlTransport};
use super::validate::non_empty_id;
use crate::cli::CliOutcome;
use crate::cli::client::scrub_text;

/// The verified host record for `data_dir`, or why it is not attachable.
fn verified(data_dir: &Path) -> Result<crate::server::HostJson, &'static str> {
    let record =
        crate::server::read_host_json(&data_dir.join("host.json")).ok_or("no host.json")?;
    if record.instance.is_empty() {
        return Err("host.json is from an older goat2-host (no instance)");
    }
    let wanted = std::fs::canonicalize(data_dir).map_err(|_| "data dir not found")?;
    let same_dir =
        |dir: &str| !dir.is_empty() && std::fs::canonicalize(dir).is_ok_and(|d| d == wanted);
    if !same_dir(&record.data_dir) {
        return Err("host.json names another data dir");
    }
    let health = crate::server::get_health(record.port).ok_or("not answering")?;
    let same_host = health["instance"].as_str() == Some(record.instance.as_str())
        && health["pid"].as_u64() == Some(u64::from(record.pid))
        && health["dataDir"].as_str().is_some_and(same_dir);
    if same_host {
        Ok(record)
    } else {
        Err("another server answers on the port")
    }
}

/// Legacy host attachment report used by `goat2-host connect`.
pub fn report(data_dir: &Path, json: bool) -> (String, bool) {
    let host = verified(data_dir);
    let running = host.is_ok();
    let ws_url = host
        .as_ref()
        .ok()
        .map(|h| format!("ws://127.0.0.1:{}/ws", h.port));
    let hint = if running {
        "The token is in host.json (0600, readable only by this user)."
    } else {
        "Start a host with goat2-host serve or goat2-host service install."
    };
    let result = serde_json::json!({
        "running": running,
        "pid": host.as_ref().ok().map(|h| h.pid),
        "owner": host.as_ref().ok().map(|h| h.owner),
        "version": host.as_ref().ok().map(|h| h.version.clone()),
        "wsUrl": ws_url,
        "dataDir": data_dir,
        "reason": host.as_ref().err().copied(),
        "hint": hint,
    });
    if json {
        (result.to_string(), running)
    } else if running {
        (
            format!(
                "Running: yes\nPID: {}\nOwner: {}\nVersion: {}\nWebSocket: {}\nData directory: {}\n{}",
                result["pid"],
                result["owner"].as_str().unwrap_or("unknown"),
                result["version"].as_str().unwrap_or("unknown"),
                result["wsUrl"].as_str().unwrap_or("unknown"),
                data_dir.display(),
                hint
            ),
            true,
        )
    } else {
        (
            format!(
                "Running: no\nData directory: {}\n{}",
                data_dir.display(),
                hint
            ),
            false,
        )
    }
}

fn count_paired_devices(data_dir: &Path) -> u32 {
    let path = data_dir.join("mesh").join("phones.json");
    let Ok(bytes) = std::fs::read(&path) else {
        return 0;
    };
    let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
        return 0;
    };
    val.get("phones")
        .and_then(Value::as_array)
        .map(|arr| u32::try_from(arr.len()).unwrap_or(u32::MAX))
        .unwrap_or(0)
}

pub(super) fn parse_relay_mode(val: &Value) -> Option<ConnectRelayMode> {
    if let Ok(parsed) = serde_json::from_value::<ConnectRelayMode>(val.clone()) {
        return Some(parsed);
    }
    match val.as_str()?.trim().to_ascii_lowercase().as_str() {
        "directonly" | "direct_only" | "direct-only" => Some(ConnectRelayMode::DirectOnly),
        "directandrelay" | "direct_and_relay" | "direct-and-relay" | "relay-active"
        | "relay_active" => Some(ConnectRelayMode::DirectAndRelay),
        "offline" => Some(ConnectRelayMode::Offline),
        "disabledanonymous"
        | "disabled_anonymous"
        | "disabled-anonymous"
        | "zero-relay-anonymous"
        | "zero_relay_anonymous" => Some(ConnectRelayMode::DisabledAnonymous),
        _ => None,
    }
}

fn determine_relay_mode(
    pen_reply: Option<&Value>,
    acct_status_reply: Option<&Value>,
    account: &AccountState,
) -> ConnectRelayMode {
    if let Some(explicit) = acct_status_reply
        .and_then(|v| v.get("relayMode"))
        .and_then(parse_relay_mode)
    {
        return explicit;
    }
    if let Some(explicit) = pen_reply
        .and_then(|v| v.get("relayMode"))
        .and_then(parse_relay_mode)
    {
        return explicit;
    }
    let Some(pen) = pen_reply else {
        return if acct_status_reply.is_none() {
            ConnectRelayMode::Offline
        } else if account.anonymous_mode || account.status == AccountAuthStatus::Anonymous {
            ConnectRelayMode::DisabledAnonymous
        } else {
            ConnectRelayMode::DirectOnly
        };
    };
    if account.anonymous_mode || account.status == AccountAuthStatus::Anonymous {
        return ConnectRelayMode::DisabledAnonymous;
    }
    if account
        .entitlement
        .as_ref()
        .is_some_and(|e| !e.relay_allowed)
    {
        return ConnectRelayMode::DirectOnly;
    }
    let has_relay = pen
        .get("relay")
        .and_then(Value::as_str)
        .is_some_and(|r| !r.is_empty());
    let uplink_up = pen
        .get("uplink")
        .and_then(Value::as_str)
        .or_else(|| acct_status_reply.and_then(|v| v.get("uplink").and_then(Value::as_str)))
        .is_some_and(|u| u.eq_ignore_ascii_case("up") || u.eq_ignore_ascii_case("connected"));
    if has_relay && uplink_up {
        ConnectRelayMode::DirectAndRelay
    } else {
        ConnectRelayMode::DirectOnly
    }
}

pub(super) async fn execute_status(
    data_dir: &Path,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    let data_dir_owned = data_dir.to_path_buf();
    let host = tokio::task::spawn_blocking(move || verified(&data_dir_owned))
        .await
        .unwrap_or(Err("host check failed"));
    let host_running = host.is_ok();
    let (pid, owner, version, ws_url, reason, host_secrets) = match &host {
        Ok(h) => {
            let mut secrets = Vec::new();
            if let Some(tok) = &h.token
                && !tok.is_empty()
            {
                secrets.push(tok.clone());
            }
            let owner_str = serde_json::to_value(h.owner)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned));
            let ver = (!h.version.trim().is_empty()).then(|| h.version.trim().to_owned());
            (
                Some(h.pid),
                owner_str,
                ver,
                Some(format!("ws://127.0.0.1:{}/ws", h.port)),
                None,
                secrets,
            )
        }
        Err(why) => (None, None, None, None, Some((*why).to_owned()), Vec::new()),
    };

    let hint = if host_running {
        "The token is in host.json (0600, readable only by this user)."
    } else {
        "Start a host with goat2-host serve or goat2-host service install."
    };

    let local_account = load_local_account_state(data_dir);
    let pen_reply = match transport.call(json!({ "op": "ls" })).await {
        Ok(v) => Some(v),
        Err(PenControlError::UnsupportedOp(_)) => {
            transport.call(json!({ "op": "status" })).await.ok()
        }
        Err(_) => None,
    };
    let acct_status_reply = if pen_reply.is_some() {
        transport.call(json!({ "op": "account.status" })).await.ok()
    } else {
        None
    };

    let pen_node_id = pen_reply.as_ref().and_then(|v| {
        non_empty_id(
            v.get("self")
                .and_then(Value::as_str)
                .or_else(|| v.get("nodeId").and_then(Value::as_str)),
        )
    });
    let mesh_id = pen_reply
        .as_ref()
        .and_then(|v| non_empty_id(v.get("meshId").and_then(Value::as_str)))
        .or_else(|| {
            acct_status_reply
                .as_ref()
                .and_then(|v| non_empty_id(v.get("meshId").and_then(Value::as_str)))
        });

    let linked_machines = pen_reply
        .as_ref()
        .map(|v| {
            if let Some(members) = v.get("members").and_then(Value::as_array) {
                let peers = members
                    .iter()
                    .filter(|m| m.get("self").and_then(Value::as_bool) != Some(true))
                    .count();
                u32::try_from(peers).unwrap_or(u32::MAX)
            } else if let Some(count) = v.get("members").and_then(Value::as_u64) {
                u32::try_from(count.saturating_sub(1)).unwrap_or(u32::MAX)
            } else {
                0
            }
        })
        .unwrap_or(0);

    let paired_devices = pen_reply
        .as_ref()
        .and_then(|v| v.get("pairedDevices").and_then(Value::as_u64))
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or_else(|| count_paired_devices(data_dir));

    let base_account = match &pen_reply {
        Some(pen) => parse_account_from_pen(pen, mesh_id.as_deref(), &local_account),
        None => local_account,
    };
    let account = match &acct_status_reply {
        Some(acct_status) => merge_account_status(acct_status, &base_account, mesh_id.as_deref()),
        None => base_account,
    };
    let relay_mode = determine_relay_mode(pen_reply.as_ref(), acct_status_reply.as_ref(), &account);

    let status = ConnectStatus {
        host_running,
        pid,
        owner,
        version,
        ws_url,
        data_dir: data_dir.display().to_string(),
        reason,
        hint: hint.to_owned(),
        pen_node_id,
        mesh_id: mesh_id.or_else(|| account.mesh_id.clone()),
        relay_mode,
        linked_machines,
        paired_devices,
        account,
    };

    match serde_json::to_value(&status) {
        Ok(mut val) => {
            crate::control::redact_value(&mut val, &host_secrets);
            CliOutcome::Applied(val)
        }
        Err(err) => CliOutcome::error(
            "serialization_error",
            scrub_text(
                &format!("failed to encode connect status: {err}"),
                &host_secrets,
            ),
        ),
    }
}
