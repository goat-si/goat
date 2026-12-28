//! Send, wait, stop, interrupt and cancel for threads launched on another machine.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

/// [Host::cancel_task] with the queue held, as a Stop holds it: a plain cancel holds a running
/// thread's queue only for a named stopper.
pub async fn cancel_and_hold(
    host: &Host,
    id: &ThreadId,
    reason: Option<String>,
    stopped_by: Option<goat2_contracts::StoppedBy>,
) -> Result<crate::core::actor::CancelTaskOutcome, crate::core::actor::Refusal> {
    host.cancel_task_with(id, reason, stopped_by, true).await
}

/// [cancel_and_hold] for each thread `root` started or launched here: (stopped, not stopped).
pub async fn cancel_descendants(
    host: &Host,
    root: &ThreadId,
    reason: &Option<String>,
    stopped_by: Option<goat2_contracts::StoppedBy>,
) -> (Vec<ThreadId>, Vec<ThreadId>) {
    let (mut stopped, mut failed) = (Vec::new(), Vec::new());
    for child in descendants_here(host, root) {
        match cancel_and_hold(host, &child, reason.clone(), stopped_by.clone()).await {
            Ok(_) => stopped.push(child),
            Err(_) => failed.push(child),
        }
    }
    (stopped, failed)
}

/// What one remote cancel attempt did ([cancel_dispatched]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CancelAttempt {
    /// The peer cancelled the thread (and the threads it started there).
    Cancelled,
    /// The peer has no launch with that correlation id (yet).
    NotLaunched,
    /// An older peer only stopped the thread's current run; its queue may start another.
    StoppedOnly,
}

/// How long a launch with no answer may still turn up on its peer before a cancel that finds
/// nothing there counts as done.
pub const LAUNCH_ANSWER_GRACE_MS: i64 = 10 * 60_000;

/// A host-initiated cancel of a thread this host started on another machine, sent as its launcher
/// (`d.origin_thread_id`), whose run need not be live: a bot whose tools narrowed (lane
/// goat2_p7_host_events S1; GOAT 1 cancels a bot's remote tasks too,
/// `channelBotToolRevocation.ts:17-41`, through `goat_thread_interrupt` with stopCascade,
/// `ChannelRemoteWorkers.ts:2655-2686` @ 916b5ccc1b2). A peer with [MESH_CAP_REMOTE_CANCEL]
/// cancels it as `task.cancel` does (typed stop, start withdrawn, queue held, its own threads
/// there too), by its remote id or, when the launch's answer never came, by the launch's
/// correlation id; an older peer only stops its current run. Err says why it did not reach the
/// machine.
///
/// [MESH_CAP_REMOTE_CANCEL]: goat2_host_peer::peer::MESH_CAP_REMOTE_CANCEL
pub(crate) async fn cancel_dispatched(
    host: &Host,
    d: &DispatchedThread,
    reason: &str,
    stopped_by: Option<goat2_contracts::StoppedBy>,
) -> Result<CancelAttempt, String> {
    let surface_text = |r: SurfaceResult| match r {
        SurfaceResult::Error { error } => error.message,
        other => format!("{other:?}"),
    };
    let svc = &host.inner.mesh.remote_dispatch();
    let mut client = open_and_handshake_peer_rpc(svc, &d.remote_peer_node_id)
        .await
        .map_err(surface_text)?;
    // Host-origin (the queued cancel of a revoked bot's remote work, its run need not be live):
    // no bot's write, so no brain fence; a cancel only takes work away.
    client
        .stamp(BrainStamp::NotGated)
        .await
        .map_err(surface_text)?;
    let legacy = svc
        .legacy_cancel_for_tests
        .load(std::sync::atomic::Ordering::SeqCst);
    if client.supports_remote_cancel && !legacy {
        let body = PeerRpcBody::CancelThread {
            caller_thread_id: d.origin_thread_id.clone(),
            thread_id: d.remote_thread_id.clone(),
            correlation_id: d
                .remote_thread_id
                .is_none()
                .then(|| d.correlation_id.clone()),
            reason: Some(reason.to_owned()),
            stopped_by,
        };
        return match send_peer_rpc(client, body).await {
            Ok((resp, _, _)) if resp.ok => {
                let not_launched = resp
                    .value
                    .as_ref()
                    .and_then(|v| v.get("status"))
                    .and_then(Value::as_str)
                    == Some("not_launched");
                Ok(if not_launched {
                    CancelAttempt::NotLaunched
                } else {
                    CancelAttempt::Cancelled
                })
            }
            Ok((resp, _, _)) => Err(surface_text(resp.into_surface())),
            Err(err) => Err(surface_text(err)),
        };
    }
    if !client.supports_remote_stop {
        return Err(format!(
            "{} runs a GOAT 2 that cannot stop threads from another machine",
            client.peer_name
        ));
    }
    let Some(thread_id) = d.remote_thread_id.clone() else {
        return Err(format!(
            "the launch on {} never answered and that GOAT 2 cannot cancel by launch",
            client.peer_name
        ));
    };
    tracing::warn!(target: "goat2_host_core::mcp::remote_dispatch", peer = %client.peer_name, "this peer cannot cancel remote work; its current run is stopped and the stop is repeated");
    let body = PeerRpcBody::StopThread {
        caller_thread_id: d.origin_thread_id.clone(),
        thread_id,
        caller_runtime_mode: None,
    };
    match send_peer_rpc(client, body).await {
        Ok((resp, _, _)) if resp.ok => Ok(CancelAttempt::StoppedOnly),
        Ok((resp, _, _)) => Err(surface_text(resp.into_surface())),
        Err(err) => Err(surface_text(err)),
    }
}

/// Try the queued remote cancels once (`force`: whatever their backoff; tests and the answer of a
/// launch that was in flight). Done: the peer cancelled it, the dispatch is gone, or a launch
/// older than [LAUNCH_ANSWER_GRACE_MS] is not on its peer. Kept with backoff: a failure, a launch
/// not on its peer yet, or an older peer that could only stop the current run (the stop is
/// repeated, so a queued follow-up that starts there is stopped again).
pub async fn run_pending_cancels(host: &Host, now_ms: i64, force: bool) {
    let svc = &host.inner.mesh.remote_dispatch();
    for (id, pending, dispatched) in svc.due_cancels(now_ms, force) {
        let Some(d) = dispatched else {
            svc.cancel_done(&id);
            continue;
        };
        match cancel_dispatched(host, &d, &pending.reason, pending.stopped_by.clone()).await {
            Ok(CancelAttempt::Cancelled) => svc.cancel_done(&id),
            Ok(CancelAttempt::NotLaunched) => {
                let launched_ms = chrono::DateTime::parse_from_rfc3339(&d.created_at)
                    .map(|t| t.timestamp_millis())
                    .unwrap_or(0);
                if now_ms.saturating_sub(launched_ms) >= LAUNCH_ANSWER_GRACE_MS {
                    svc.cancel_done(&id);
                } else {
                    svc.cancel_failed(&id, now_ms);
                }
            }
            Ok(CancelAttempt::StoppedOnly) => svc.cancel_failed(&id, now_ms),
            Err(err) => {
                tracing::warn!(target: "goat2_host_core::mcp::remote_dispatch", peer = %d.remote_peer_name, attempts = pending.attempts + 1, %err, "remote cancel not delivered; will retry");
                svc.cancel_failed(&id, now_ms);
            }
        }
    }
}

/// Hook (host start): retry queued remote cancels every [CANCEL_RETRY_TICK].
pub(crate) fn start_cancel_retries(host: &Host) {
    let h = host.clone();
    let task = tokio::spawn(async move {
        let mut every = tokio::time::interval(CANCEL_RETRY_TICK);
        loop {
            every.tick().await;
            run_pending_cancels(&h, chrono::Utc::now().timestamp_millis(), false).await;
        }
    });
    host.track(&task);
}

/// Threads on this machine that `root` started (local children) or launched here, and theirs,
/// breadth first (at most 16 levels deep).
pub fn descendants_here(host: &Host, root: &ThreadId) -> Vec<ThreadId> {
    let cards = host.inner.store.cards();
    let mut out: Vec<ThreadId> = Vec::new();
    let mut seen: std::collections::HashSet<ThreadId> = std::collections::HashSet::new();
    seen.insert(root.clone());
    let mut frontier = vec![root.clone()];
    for _ in 0..16 {
        let mut next = Vec::new();
        for card in &cards {
            if seen.contains(&card.id) {
                continue;
            }
            let from_parent = card
                .parent
                .as_ref()
                .is_some_and(|p| frontier.contains(&p.thread_id));
            let launched = card
                .launched_by
                .as_ref()
                .is_some_and(|l| frontier.iter().any(|f| f.as_str() == l.thread_id.as_str()));
            if from_parent || launched {
                seen.insert(card.id.clone());
                next.push(card.id.clone());
            }
        }
        if next.is_empty() {
            break;
        }
        out.extend(next.iter().cloned());
        frontier = next;
    }
    out
}
