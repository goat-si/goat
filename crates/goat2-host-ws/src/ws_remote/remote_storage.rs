//! Target side of a peer's Settings > Storage Delete now (`MESH_CAP_UI_REMOTE_STORAGE`): the run
//! starts only after a durable, pending-first receipt for its request key is stored, so a retry
//! after a lost answer (even across a restart of this host) is answered from that receipt and never
//! starts a second cleanup run.

use goat2_contracts::{AgentSurfaceErrorCode, ClientFrame, CommandError};
use serde_json::{Value, json};

use super::remote_settings::{PeerSecretFilter, RUN_TEXT, filtered, filtered_cleanup_answer};
use crate::api::{Reason, WsHost, command_error};
use goat2_host_core::core::Host;

/// Receipt keys of peer cleanup runs, apart from every other command's keys.
const KEY_PREFIX: &str = "peer-storage-cleanup:";

fn refusal(reason: &str, message: &str) -> CommandError {
    CommandError {
        code: AgentSurfaceErrorCode::FailedPrecondition,
        reason: reason.to_owned(),
        message: message.to_owned(),
        retryable: false,
        details: None,
    }
}

fn already_ran() -> CommandError {
    refusal(
        "cleanup_already_ran",
        "This cleanup request already ran on this machine; its result is in Settings > Storage, Last run.",
    )
}

fn earlier_attempt_unknown() -> CommandError {
    refusal(
        "previous_outcome_unknown",
        "An earlier cleanup request with this key may have run on this machine; check Settings > Storage before cleaning again.",
    )
}

/// The run a saved answer names, with its state as this host's feed shows it now (filtered as
/// every answer is), or `None` once the feed no longer keeps that run.
fn current_run(host: &Host, filter: &PeerSecretFilter<'_>, run_id: &str) -> Option<Value> {
    let feed = WsHost::watch_storage_cleanup_run(host)?;
    let feed = feed.borrow();
    let run = feed
        .latest
        .as_ref()
        .filter(|(_, run)| run.run_id.0 == run_id)
        .map(|(_, run)| run.clone())
        .or_else(|| feed.ended_run(run_id))?;
    filtered(filter, serde_json::to_value(run.as_ref()).ok()?, RUN_TEXT)
}

/// The answer saved for a retried key, as the asking host gets it now.
fn replay(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
    saved: Value,
) -> Result<Value, Box<CommandError>> {
    if saved.get("pending") == Some(&Value::Bool(true)) {
        return Err(Box::new(earlier_attempt_unknown()));
    }
    if let Some(error) = saved.get("error") {
        let error: CommandError = serde_json::from_value(error.clone())
            .map_err(|_| Box::new(earlier_attempt_unknown()))?;
        return Err(Box::new(error));
    }
    let Some(mut answer) = saved.get("answer").cloned() else {
        return Err(Box::new(already_ran()));
    };
    let run_id = answer
        .pointer("/storageCleanupRun/runId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(run_id) = run_id {
        let run = current_run(host, filter, &run_id).ok_or_else(|| Box::new(already_ran()))?;
        answer["storageCleanupRun"] = run;
    }
    Ok(answer)
}

/// Runs a peer's `run_storage_cleanup` (its `machine` already cleared) on this host.
pub(super) async fn peer_run_storage_cleanup(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
    frame: ClientFrame,
) -> Result<Value, CommandError> {
    let ClientFrame::RunStorageCleanup {
        client_request_id,
        background,
        ..
    } = &frame
    else {
        return Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote settings frame",
        ));
    };
    let key = format!("{KEY_PREFIX}{client_request_id}");
    let args = json!({ "type": "run_storage_cleanup", "background": background });
    let key_host = host.clone();
    let keys = tokio::task::spawn_blocking(move || key_host.keys())
        .await
        .map_err(|_| command_error(Reason::NotAvailable, "command receipt store unavailable"))?;
    let reserved =
        crate::core::command_receipts::reserve_raw(&keys, &key, &args, &json!({ "pending": true }))
            .await
            .map_err(|()| {
                command_error(Reason::NotAvailable, "command receipt store unavailable")
            })?;
    match reserved {
        Some(crate::core::command_receipts::RawFound::Replay(saved)) => {
            return replay(host, filter, saved).map_err(|e| *e);
        }
        Some(crate::core::command_receipts::RawFound::Conflict) => {
            return Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            ));
        }
        None => {}
    }
    let reply = Box::pin(WsHost::command(host, frame)).await;
    // What this key answers from now on: the answer as sent, the refusal, or, when the run started
    // but its answer cannot cross unchanged, that it ran (the asking host learns its outcome is
    // unknown now and gets "already ran" on a retry).
    let (receipt, result) = match reply {
        Err(error) => (json!({ "error": error }), Err(error)),
        Ok(value) => match serde_json::to_value(value)
            .ok()
            .and_then(|value| filtered_cleanup_answer(filter, value))
        {
            Some(answer) => (json!({ "answer": answer }), Ok(answer)),
            None => (
                json!({ "unsendable": true }),
                Err(command_error(
                    Reason::UnknownOutcome,
                    "The cleanup started, but its answer could not be sent without changing it; check Settings > Storage on that machine",
                )),
            ),
        },
    };
    if crate::core::command_receipts::finalize_raw(&keys, &key, &args, &receipt)
        .await
        .is_err()
    {
        return Err(command_error(
            Reason::UnknownOutcome,
            "The cleanup request was handled, but its receipt could not be stored",
        ));
    }
    result
}
