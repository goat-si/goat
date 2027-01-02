//! Durable GOAT human-review lifecycle for outbound secret egress holds (`ehld_*`).
//!
//! When any outbound channel, connector, webhook, or hosted MCP surface holds a payload via
//! [`goat2_host_secrets::scan_outbound_egress`], this bridge opens a durable value-free
//! `RequestKind::Approval` request on the owning GOAT thread (falling back to the main bot
//! session thread) and watches `LogEvent::RequestResolved` logged strictly AFTER that hold's
//! `RequestOpened` sequence number so approving in GOAT releases only that exact hold (and
//! triggers its replay delivery callback), while denying discards it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::api::CardUpdate;
use goat2_contracts::{LogEvent, RequestId, RequestKind, RequestOpened, RequestOutcome, ThreadId};
use goat2_host_core::core::Host;
use goat2_host_secrets::{
    EgressHoldObserverGuard, OutboundEgressHold, decide_egress_hold, list_pending_egress_holds,
    register_egress_hold_observer,
};
use tokio::sync::broadcast::error::RecvError;

pub(super) const EGRESS_HOLD_REQUEST_PREFIX: &str = "ehld_";

type PendingMap = Mutex<HashMap<String, (ThreadId, u64)>>;

/// Extracts an existing thread id from `hold.target` (e.g. `conn/thr_abc:12` or `thr_abc`) or
/// falls back to the host's main bot session thread.
fn resolve_review_thread(host: &Host, target: &str) -> Option<ThreadId> {
    let candidate = target
        .rsplit('/')
        .next()
        .unwrap_or(target)
        .split(':')
        .next()
        .unwrap_or_default()
        .trim();
    if !candidate.is_empty() {
        let tid = ThreadId::new(candidate.to_owned());
        if host.store().card(&tid).is_some() {
            return Some(tid);
        }
    }
    host.roster_main().map(|b| b.session_thread_id)
}

fn clamp_summary(raw: &str) -> String {
    let limit = goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS;
    if raw.chars().count() <= limit {
        return raw.to_owned();
    }
    raw.chars()
        .take(limit.saturating_sub(1))
        .collect::<String>()
        + "…"
}

fn open_review_request(host: &Host, pending: &PendingMap, hold: &OutboundEgressHold) {
    let Some(tid) = resolve_review_thread(host, &hold.target) else {
        tracing::warn!(
            hold_id = %hold.hold_id,
            surface = %hold.surface,
            "outbound egress hold could not open a GOAT review card (no owning thread or main bot)"
        );
        return;
    };
    if host.store().fold(&tid).is_some_and(|fold| {
        fold.open_requests
            .iter()
            .any(|r| r.request_id.as_str() == hold.hold_id)
    }) {
        return;
    }
    let summary = clamp_summary(&format!(
        "Outbound {} to {} held (secret detected)",
        hold.surface, hold.target
    ));
    let mut opened = RequestOpened::new(
        RequestId::new(hold.hold_id.clone()),
        None,
        RequestKind::Approval,
        summary,
    );
    opened.context = Some(hold.confirmation_prompt.clone());
    if let Ok(appended) = host.append(&tid, vec![LogEvent::RequestOpened(opened)]) {
        let opened_seq = appended.lines.last().map_or(0, |line| line.seq);
        pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(hold.hold_id.clone(), (tid, opened_seq));
    }
}

fn reconcile_resolved_holds(host: &Host, pending: &PendingMap, updated_thread: Option<&ThreadId>) {
    let holds = list_pending_egress_holds();
    if holds.is_empty() {
        return;
    }
    let map = pending.lock().unwrap_or_else(|p| p.into_inner()).clone();
    for hold in holds {
        let Some((tid, opened_seq)) = map.get(&hold.hold_id) else {
            continue;
        };
        if updated_thread.is_some_and(|u| u != tid) {
            continue;
        }
        // Only inspect log events strictly AFTER this hold's RequestOpened sequence number so no
        // historical resolution can ever approve a subsequent hold.
        let Ok(lines) = host.store().read_after(tid, *opened_seq) else {
            continue;
        };
        let resolved = lines.iter().rev().find_map(|line| match &line.event {
            LogEvent::RequestResolved(r) if r.request_id.as_str() == hold.hold_id => {
                Some(&r.outcome)
            }
            _ => None,
        });
        let Some(outcome) = resolved else {
            continue;
        };
        let approve = matches!(
            outcome,
            RequestOutcome::Accept
                | RequestOutcome::AcceptForSession
                | RequestOutcome::AcceptAlways
        );
        let _ = decide_egress_hold(&hold.hold_id, approve);
        pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&hold.hold_id);
    }
}

/// Installs the egress-hold observer and returns `(observer_guard, watcher_task)`.
pub(super) fn spawn(host: Host) -> (EgressHoldObserverGuard, tokio::task::JoinHandle<()>) {
    let pending: Arc<PendingMap> = Arc::new(Mutex::new(HashMap::new()));
    let obs_host = host.clone();
    let obs_map = pending.clone();
    let guard = register_egress_hold_observer(Arc::new(move |hold| {
        open_review_request(&obs_host, &obs_map, hold);
    }));
    let task = tokio::spawn(async move {
        let mut cards = host.cards_tx().subscribe();
        loop {
            match cards.recv().await {
                Ok(CardUpdate::Changed(card)) => {
                    reconcile_resolved_holds(&host, &pending, Some(&card.id));
                }
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => {
                    reconcile_resolved_holds(&host, &pending, None);
                }
                Err(RecvError::Closed) => return,
            }
        }
    });
    (guard, task)
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::RequestResolved;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn egress_review_isolates_holds_by_id_target_and_seq_and_replays_on_accept() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let engine = Arc::new(crate::engine::fake::FakeEngine::new(Default::default()));
        let host = Host::open(
            goat2_host_core::core::HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "t".into(),
                "/tmp".into(),
            ),
            Arc::new(store),
            engine,
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let pending: PendingMap = Mutex::new(HashMap::new());
        let secret_payload = format!("token=ghp_{}", "R8q7P6o5N4".repeat(4));

        // Same payload held for two distinct destinations gets two distinct random hold IDs.
        let h_dm =
            goat2_host_secrets::scan_outbound_egress("slack_tool", "D1", secret_payload.as_bytes())
                .unwrap_err();
        let h_pub =
            goat2_host_secrets::scan_outbound_egress("slack_tool", "C9", secret_payload.as_bytes())
                .unwrap_err();
        assert_ne!(h_dm.hold_id, h_pub.hold_id);
        assert!(
            h_dm.confirmation_prompt.contains("D1") && h_pub.confirmation_prompt.contains("C9")
        );

        let delivered = Arc::new(AtomicUsize::new(0));
        let delivered_dm = delivered.clone();
        goat2_host_secrets::attach_egress_hold_replay(
            &h_dm.hold_id,
            Box::new(move || {
                delivered_dm.fetch_add(1, Ordering::SeqCst);
            }),
        );
        let delivered_pub = delivered.clone();
        goat2_host_secrets::attach_egress_hold_replay(
            &h_pub.hold_id,
            Box::new(move || {
                delivered_pub.fetch_add(10, Ordering::SeqCst);
            }),
        );
        open_review_request(&host, &pending, &h_dm);
        open_review_request(&host, &pending, &h_pub);

        let tid = host.roster_main().unwrap().session_thread_id;
        // Accept ONLY the DM hold; public channel hold must remain blocked and un-replayed.
        host.append(
            &tid,
            vec![LogEvent::RequestResolved(RequestResolved {
                request_id: RequestId::new(h_dm.hold_id.clone()),
                outcome: RequestOutcome::Accept,
                option_id: None,
                text: None,
                answers: None,
            })],
        )
        .unwrap();
        reconcile_resolved_holds(&host, &pending, Some(&tid));
        assert_eq!(delivered.load(Ordering::SeqCst), 1);
        assert!(
            goat2_host_secrets::scan_outbound_egress("slack_tool", "D1", secret_payload.as_bytes())
                .is_ok()
        );
        // Public channel is still held; declining it discards without running its replay.
        assert!(
            goat2_host_secrets::scan_outbound_egress("slack_tool", "C9", secret_payload.as_bytes())
                .is_err()
        );
        host.append(
            &tid,
            vec![LogEvent::RequestResolved(RequestResolved {
                request_id: RequestId::new(h_pub.hold_id.clone()),
                outcome: RequestOutcome::Decline,
                option_id: None,
                text: None,
                answers: None,
            })],
        )
        .unwrap();
        reconcile_resolved_holds(&host, &pending, Some(&tid));
        assert_eq!(delivered.load(Ordering::SeqCst), 1);
        host.shutdown().await;
    }
}
