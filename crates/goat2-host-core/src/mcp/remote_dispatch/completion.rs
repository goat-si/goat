//! Completion watchers and wakes for launched threads, and caller fences.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

mod local;
mod remote;

pub use local::spawn_local_completion_watcher;
#[cfg(test)]
pub(super) use local::{LocalWakeOutcome, classify_local_wake_refusal, set_local_wake_test_hook};
pub(super) use remote::legacy_resume_seq;
pub use remote::spawn_remote_completion_watcher;

fn run_outcome_status(outcome: &RunOutcome) -> OriginReportStatus {
    match outcome {
        RunOutcome::Completed => OriginReportStatus::Completed,
        _ => OriginReportStatus::Failed,
    }
}

/// Backoff schedule when a local launcher refuses a GOAT-observed wake (Audit #6 P1-4), stopping
/// 10 Hz catch-up/recheck spin while still retrying transient refusals promptly.
const LOCAL_WAKE_REFUSAL_BACKOFFS: [Duration; 6] = [
    Duration::from_millis(250),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
];

fn local_wake_backoff(attempt: usize) -> Duration {
    LOCAL_WAKE_REFUSAL_BACKOFFS
        .get(attempt)
        .copied()
        .unwrap_or(COMPLETION_WAKE_RETRY_MAX)
}

/// Shared initial cursor for remote and local completion watchers: a new binding starts at the
/// log's end and records it; a restored one resumes where delivery last stood.
fn initial_completion_seq(host: &Host, thread_id: &ThreadId, completion_seq: Option<u64>) -> u64 {
    let now_seq = host.inner.store.last_seq(thread_id).unwrap_or(0);
    match completion_seq {
        Some(done) => done.min(now_seq),
        None => {
            host.inner
                .mesh
                .remote_dispatch()
                .record_completion_handled(thread_id, now_seq);
            now_seq
        }
    }
}

enum NextWatcherBatch {
    Lines(Vec<goat2_contracts::LogLine>),
    CatchUp,
    Closed,
}

async fn recv_next_batch(
    rx: &mut tokio::sync::broadcast::Receiver<Arc<goat2_contracts::LogLine>>,
    wait: Duration,
) -> NextWatcherBatch {
    match tokio::time::timeout(wait, rx.recv()).await {
        // No line for a while: check a held run end below.
        Err(_) => NextWatcherBatch::Lines(Vec::new()),
        Ok(Ok(line)) => NextWatcherBatch::Lines(vec![Arc::unwrap_or_clone(line)]),
        Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => NextWatcherBatch::CatchUp,
        Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => NextWatcherBatch::Closed,
    }
}

pub fn active_project_roots(host: &Host) -> Vec<String> {
    host.watch_projects()
        .map(|rx| {
            goat2_host_ports::mcp::remote_dispatch::collect_active_project_roots(&rx.borrow())
        })
        .unwrap_or_default()
}

pub(super) async fn completion_summary(
    host: &Host,
    thread_id: &ThreadId,
    finished: &goat2_contracts::RunFinished,
) -> String {
    let store = host.inner.store.clone();
    let tid = thread_id.clone();
    let run_id = finished.run_id.clone();
    let scanned = tokio::task::spawn_blocking(move || {
        store.read_after(&tid, 0).ok().map(|lines| {
            goat2_host_ports::mcp::remote_dispatch::scan_run_completion_items(lines, &run_id)
        })
    })
    .await
    .ok()
    .flatten();
    let (answer, notice, item_count) = scanned.unwrap_or((None, None, 0));
    let card = answer
        .is_none()
        .then(|| host.inner.store.card(thread_id))
        .flatten();
    let cwd_note = card.as_ref().map(|c| {
        let roots = active_project_roots(host);
        goat2_host_ports::mcp::remote_dispatch::format_remote_cwd_context(c.resolved_cwd(), &roots)
    });
    let excerpt = card.map(|c| c.latest_answer_excerpt);
    goat2_host_ports::mcp::remote_dispatch::format_remote_completion_summary(
        finished, answer, notice, item_count, excerpt, cwd_note,
    )
}

// ------------------------------------------------------------------ Helpers

pub async fn fence_caller(
    host: &Host,
    caller: &Caller,
) -> Result<tokio::sync::OwnedMutexGuard<()>, SurfaceResult> {
    host.fence(caller).await.map_err(|e| *e)
}

/// Check caller run liveness under `fence_lock` and immediately release the lock before any remote
/// network RPC, avoiding actor freeze or cross-peer AB-BA deadlock (P0-1).
pub async fn verify_caller_active(host: &Host, caller: &Caller) -> Result<(), SurfaceResult> {
    let _guard = fence_caller(host, caller).await?;
    Ok(())
}

/// The runtime mode a remote send carries as its ceiling: an outside client's token ceiling (none
/// for a read-only token, which may not send), else the calling thread's current mode.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub fn remote_send_ceiling(host: &Host, caller: &Caller) -> Result<RuntimeMode, SurfaceResult> {
    if let Some(client) = goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller) {
        return client.runtime_mode_ceiling().ok_or_else(|| {
            SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This tool changes the environment, and this MCP client was approved for read-only access.",
                false,
            )
        });
    }
    host.inner
        .store
        .card(&caller.thread_id)
        .map(|card| card.engine.runtime_mode)
        .ok_or_else(|| {
            SurfaceResult::err(
                ErrorCode::NotFound,
                "thread_not_found",
                "caller thread not found",
                false,
            )
        })
}

pub fn status_json(host: &Host, card: ThreadCard) -> Value {
    let card = host.inner.with_fence(card);
    let rt = host.runtime_of(&card.id);
    let phase = match card.status {
        ThreadStatus::Idle => "idle",
        ThreadStatus::Queued => "queued",
        ThreadStatus::Running => "running",
        ThreadStatus::NeedsYou => "waiting_input",
        ThreadStatus::Failed => "failed",
        ThreadStatus::Unknown(_) => "idle",
    };
    let mut out = json!({
        "threadId": card.id,
        "title": card.title,
        "phase": phase,
        "status": card.status,
        "busy": rt.as_ref().is_some_and(|r| r.busy),
        "activeRunId": rt.as_ref().and_then(|r| r.active_run.clone()),
        "needsYou": card.needs_you,
        "lastActivityAt": card.updated_at,
        "lastExcerpt": card.latest_answer_excerpt,
        "link": format!("[{}](goat-thread://v1/{})", card.title, card.id),
    });
    if let Some(fenced) = &card.fenced {
        out["fenced"] = json!(fenced);
    }
    if let Some(wait) = &card.provider_wait {
        out["providerWait"] = json!(wait);
    }
    out
}
