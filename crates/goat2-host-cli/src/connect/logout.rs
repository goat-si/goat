//! Owner account sign-out: `logout`, `logout --delete-account` and mesh `unbind`.

use std::path::Path;

use goat2_contracts::{AccountState, ConnectActionResult, ConnectRelayMode};
use serde_json::{Value, json};

use super::account::{clear_local_account_state, save_local_account_state};
use super::pen_control::{PenControlError, PenControlTransport, map_pen_error, serialize_outcome};
use super::status::parse_relay_mode;
use super::validate::non_empty_id;
use crate::cli::CliOutcome;
use crate::cli::client::scrub_text;

fn summarize_incomplete_delete_steps(val: &Value) -> String {
    let mut failed = Vec::new();
    let mut all = Vec::new();
    if let Some(steps) = val.get("steps").and_then(Value::as_array) {
        for step in steps {
            let name = step
                .get("step")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let status = step
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let detail = step
                .get("detail")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let entry = match detail {
                Some(d) => format!("{name}={status} ({d})"),
                None => format!("{name}={status}"),
            };
            if !status.eq_ignore_ascii_case("ok") && !status.eq_ignore_ascii_case("skipped") {
                failed.push(entry.clone());
            }
            all.push(entry);
        }
    }
    if !failed.is_empty() {
        return scrub_text(
            &format!(
                "Account deletion did not complete; local account state preserved for retry. Failed steps: {}",
                failed.join("; ")
            ),
            &[],
        );
    }
    if !all.is_empty() {
        return scrub_text(
            &format!(
                "Account deletion did not complete; local account state preserved for retry. Steps: {}",
                all.join("; ")
            ),
            &[],
        );
    }
    if let Some(msg) = val
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return scrub_text(
            &format!(
                "Account deletion did not complete; local account state preserved for retry: {msg}"
            ),
            &[],
        );
    }
    "Account deletion did not complete; local account state preserved for retry.".to_owned()
}

pub(super) async fn execute_logout(
    data_dir: &Path,
    delete_account: bool,
    confirm_delete: bool,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    if delete_account {
        if !confirm_delete {
            return CliOutcome::NeedsApproval {
                handoff_id: None,
                message: "Deleting your account is permanent and will revoke paired clients, unbind this mesh, and delete your remote account; re-run with --delete-account --confirm-delete to confirm.".to_owned(),
                details: Some(json!({
                    "action": "account.delete",
                    "irreversible": true,
                    "confirmFlag": "--confirm-delete",
                })),
            };
        }

        let delete_req = json!({
            "op": "account.delete",
            "deleteAccount": {
                "confirm": true,
                "confirmPhrase": "DELETE ACCOUNT",
                "disconnectRelay": true,
            }
        });

        match transport.call(delete_req).await {
            Ok(val) => {
                if val.get("needsApproval").and_then(Value::as_bool) == Some(true)
                    || val.get("status").and_then(Value::as_str) == Some("needs_approval")
                {
                    let handoff_id = val
                        .get("handoffId")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let message = val
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("Confirm account deletion in GOAT before removing your account.")
                        .to_owned();
                    let mut details = val.get("details").cloned().unwrap_or_else(|| {
                        json!({
                            "action": "account.delete",
                            "irreversible": true,
                            "confirmFlag": "--confirm-delete",
                        })
                    });
                    crate::control::redact_value(&mut details, &[]);
                    return CliOutcome::NeedsApproval {
                        handoff_id,
                        message: scrub_text(&message, &[]),
                        details: Some(details),
                    };
                }

                let completed = val.get("completed").and_then(Value::as_bool);
                let deleted = val.get("deleted").and_then(Value::as_bool);
                let is_complete =
                    completed == Some(true) || (completed.is_none() && deleted == Some(true));
                if !is_complete {
                    return CliOutcome::error(
                        "account_delete_incomplete",
                        summarize_incomplete_delete_steps(&val),
                    );
                }

                if let Err(err) = clear_local_account_state(data_dir) {
                    return CliOutcome::error("storage_error", scrub_text(&err, &[]));
                }
                // Clear persisted paired-phone records so a host restart never re-admits
                // the deleted account's phones with Owner scopes.
                let phones_file = data_dir.join("mesh").join("phones.json");
                if let Err(err) = std::fs::remove_file(&phones_file)
                    && err.kind() != std::io::ErrorKind::NotFound
                {
                    tracing::warn!(%err, "failed to remove mesh/phones.json on account delete");
                }
                let result = ConnectActionResult {
                    action: "delete-account".to_owned(),
                    ok: true,
                    message: val
                        .get("message")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("Account deleted and local session cleared.")
                        .trim()
                        .to_owned(),
                    mesh_id: None,
                    target_id: None,
                    account: Some(AccountState::anonymous()),
                };
                return serialize_outcome(&result);
            }
            Err(PenControlError::UnsupportedOp(_)) => {
                return CliOutcome::error(
                    "unsupported_daemon_op",
                    "running Pen daemon does not support account.delete yet",
                );
            }
            Err(PenControlError::Refused(msg))
                if msg.contains("approval_required") || msg.contains("needs_human") =>
            {
                return CliOutcome::NeedsApproval {
                    handoff_id: None,
                    message: scrub_text(&msg, &[]),
                    details: Some(json!({
                        "action": "account.delete",
                        "irreversible": true,
                        "confirmFlag": "--confirm-delete",
                    })),
                };
            }
            Err(err) => return map_pen_error(err, &[]),
        }
    }

    // Standard local sign-out: notify Pen FIRST, then clear local account state and report truthfully.
    let pen_reply = transport.call(json!({ "op": "account.logout" })).await;
    let (message, mesh_id) = match pen_reply {
        Ok(val) => {
            let mesh_bound = val
                .get("meshBound")
                .and_then(Value::as_bool)
                .or_else(|| val.get("bound").and_then(Value::as_bool));
            let relay_mode = val.get("relayMode").and_then(parse_relay_mode);
            let mesh_id = non_empty_id(val.get("meshId").and_then(Value::as_str));
            let msg = match (mesh_bound, relay_mode) {
                (Some(true), _) => {
                    "Signed out locally; mesh remains bound until you run 'goat2 connect unbind'."
                        .to_owned()
                }
                (
                    Some(false),
                    Some(ConnectRelayMode::DisabledAnonymous | ConnectRelayMode::DirectOnly),
                ) => "Signed out locally; switched to anonymous direct-only mode.".to_owned(),
                (Some(false), Some(mode)) => {
                    format!("Signed out locally (relay mode: {mode}).")
                }
                (Some(false), None) => {
                    "Signed out locally; mesh is unbound (run 'goat2 connect status' to verify relay mode).".to_owned()
                }
                (
                    None,
                    Some(ConnectRelayMode::DisabledAnonymous | ConnectRelayMode::DirectOnly),
                ) => "Signed out locally; switched to anonymous direct-only mode.".to_owned(),
                (None, _) => {
                    "Signed out locally; run 'goat2 connect status' to verify mesh binding and relay mode.".to_owned()
                }
            };
            (msg, mesh_id)
        }
        Err(PenControlError::UnsupportedOp(_)) => (
            "Signed out locally; running Pen daemon does not support account.logout so mesh binding remains unchanged until you run 'goat2 connect unbind'.".to_owned(),
            None,
        ),
        Err(PenControlError::NotRunning(_)) => (
            "Signed out locally; Pen daemon is not running so mesh binding was not modified."
                .to_owned(),
            None,
        ),
        Err(err) => return map_pen_error(err, &[]),
    };

    if let Err(err) = clear_local_account_state(data_dir) {
        return CliOutcome::error("storage_error", scrub_text(&err, &[]));
    }

    let result = ConnectActionResult {
        action: "logout".to_owned(),
        ok: true,
        message,
        mesh_id,
        target_id: None,
        account: Some(AccountState::anonymous()),
    };
    serialize_outcome(&result)
}

pub(super) async fn execute_unbind(
    data_dir: &Path,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    let reply = match transport.call(json!({ "op": "account-unbind" })).await {
        Ok(val) => val,
        Err(err) => return map_pen_error(err, &[]),
    };

    let mesh_id = non_empty_id(
        reply
            .get("status")
            .and_then(|s| s.get("meshId"))
            .and_then(Value::as_str)
            .or_else(|| reply.get("meshId").and_then(Value::as_str)),
    );

    let local = AccountState::anonymous();
    if let Err(err) = save_local_account_state(data_dir, &local) {
        return CliOutcome::error(
            "account_state_write_failed",
            format!("Unable to clear local account state: {err}"),
        );
    }

    let result = ConnectActionResult {
        action: "unbind".to_owned(),
        ok: true,
        message: "Mesh unbound from linked account.".to_owned(),
        mesh_id,
        target_id: None,
        account: Some(local),
    };
    serialize_outcome(&result)
}
