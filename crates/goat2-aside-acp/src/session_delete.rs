//! `session/delete`: ends the session's turn, then deletes its Aside session where that lives.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::catalog::TransportMode;
use crate::cli;
use crate::errors::AsideError;
use crate::remote::RemoteControlClient;
use crate::server::ServerContext;

pub(crate) async fn admit_and_spawn_delete(
    ctx: &Arc<ServerContext>,
    id: Option<Value>,
    params: Value,
) {
    let Some(session_id) = params
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        if let Some(req_id) = id {
            ctx.send_error(req_id, &AsideError::invalid_selection("Missing sessionId"));
        }
        return;
    };
    ctx.deleting_sessions
        .lock()
        .await
        .insert(session_id.clone());
    let task_ctx = Arc::clone(ctx);
    tokio::spawn(async move {
        handle_session_delete(task_ctx, session_id, id).await;
    });
}

async fn handle_session_delete(ctx: Arc<ServerContext>, session_id: String, id: Option<Value>) {
    // Cancel any active turn on this session and wait on its durable watch channel (fail closed on timeout).
    let maybe_done_rx = {
        let active = ctx.active_turns.lock().await;
        active.get(&session_id).map(|handle| {
            let _ = handle.cancel_tx.send(true);
            handle.done_rx.clone()
        })
    };
    if let Some(mut done_rx) = maybe_done_rx {
        let settled = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            done_rx.wait_for(|&done| done),
        )
        .await
        .is_ok();
        if !settled {
            ctx.deleting_sessions.lock().await.remove(&session_id);
            if let Some(req_id) = id {
                ctx.send_error(
                    req_id,
                    &AsideError::internal(
                        "Timed out waiting for active Aside turn to finish before deleting session.",
                    ),
                );
            }
            return;
        }
    }

    let removed = ctx.sessions.lock().await.remove(&session_id);
    let stored = ctx.state.load_sessions().remove(&session_id);
    let aside_sid = removed
        .as_ref()
        .and_then(|s| s.aside_session_id.clone())
        .or_else(|| stored.as_ref().and_then(|r| r.aside_session_id.clone()));
    let remote_transport = match (&removed, &stored) {
        (Some(live), _) => live.transport == TransportMode::RemoteControl,
        (None, Some(record)) => record.transport == TransportMode::RemoteControl.as_str(),
        (None, None) => false,
    };
    let remote_host_id = removed
        .as_ref()
        .and_then(|s| s.remote_host_id.clone())
        .or_else(|| stored.and_then(|r| r.remote_host_id));

    if let Some(sid) = aside_sid {
        let backend_res = match &ctx.remote {
            // The CLI knows nothing of a session of another host.
            Some(remote) if remote_transport => archive(remote, remote_host_id, &sid).await,
            remote => match cli::delete_session(&ctx.config, &sid).await {
                Ok(()) => Ok(()),
                Err(cli_err) => match remote {
                    Some(remote) => match archive(remote, remote_host_id, &sid).await {
                        Err(AsideError::RemoteUnavailable { .. }) => Err(cli_err),
                        archived => archived,
                    },
                    None => Err(cli_err),
                },
            },
        };
        if let Err(err) = backend_res {
            if let Some(sess) = removed {
                ctx.sessions.lock().await.insert(session_id.clone(), sess);
            }
            ctx.deleting_sessions.lock().await.remove(&session_id);
            if let Some(req_id) = id {
                ctx.send_error(req_id, &err);
            }
            return;
        }
        let _ = ctx.state.clear_active_session(&sid);
    }

    let _ = ctx.state.remove_session(&session_id);
    ctx.state.remove_session_lock(&session_id);
    ctx.deleting_sessions.lock().await.remove(&session_id);
    if let Some(req_id) = id {
        ctx.send_response(req_id, json!({}));
    }
}

async fn archive(
    remote: &RemoteControlClient,
    host_id: Option<String>,
    session_id: &str,
) -> Result<(), AsideError> {
    let host_id = match host_id {
        Some(host_id) => host_id,
        None => remote.discover_host_id().await?,
    };
    remote.archive_session(&host_id, session_id).await
}
