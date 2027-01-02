//! Durable GOAT human-review lifecycle for outbound secret egress holds (`ehld_*`).
//!
//! When any outbound channel, connector, webhook, or hosted MCP surface holds a payload via
//! [`goat2_host_secrets::scan_outbound_egress`], this bridge opens a durable value-free
//! `RequestKind::Approval` request on the owning GOAT thread (falling back to the main bot
//! session thread) and watches `LogEvent::RequestResolved` so approving in GOAT issues a
//! single-use receipt bound to `(surface, target, payload_hmac)` and denying discards the hold.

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

fn open_review_request(
    host: &Host,
    pending_threads: &Mutex<HashMap<String, ThreadId>>,
    hold: &OutboundEgressHold,
) {
    let Some(tid) = resolve_review_thread(host, &hold.target) else {
        return;
    };
    if host.store().fold(&tid).is_some_and(|fold| {
        fold.open_requests
            .iter()
            .any(|r| r.request_id.as_str() == hold.hold_id)
    }) {
        return;
    }
    let mut opened = RequestOpened::new(
        RequestId::new(hold.hold_id.clone()),
        None,
        RequestKind::Approval,
        format!("Outbound {} secret held before send", hold.surface),
    );
    opened.context = Some(hold.confirmation_prompt.clone());
    if host
        .append(&tid, vec![LogEvent::RequestOpened(opened)])
        .is_ok()
    {
        pending_threads
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(hold.hold_id.clone(), tid);
    }
}

fn reconcile_resolved_holds(
    host: &Host,
    pending_threads: &Mutex<HashMap<String, ThreadId>>,
    updated_thread: Option<&ThreadId>,
) {
    let pending = list_pending_egress_holds();
    if pending.is_empty() {
        return;
    }
    let map = pending_threads
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    for hold in pending {
        let Some(tid) = map.get(&hold.hold_id) else {
            continue;
        };
        if updated_thread.is_some_and(|u| u != tid) {
            continue;
        }
        let Ok(lines) = host.store().read_after(tid, 0) else {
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
        pending_threads
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&hold.hold_id);
    }
}

/// Installs the egress-hold observer and returns `(observer_guard, watcher_task)`.
pub(super) fn spawn(host: Host) -> (EgressHoldObserverGuard, tokio::task::JoinHandle<()>) {
    let pending_threads: Arc<Mutex<HashMap<String, ThreadId>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let obs_host = host.clone();
    let obs_map = pending_threads.clone();
    let guard = register_egress_hold_observer(Arc::new(move |hold| {
        open_review_request(&obs_host, &obs_map, hold);
    }));
    let task = tokio::spawn(async move {
        let mut cards = host.cards_tx().subscribe();
        loop {
            match cards.recv().await {
                Ok(CardUpdate::Changed(card)) => {
                    reconcile_resolved_holds(&host, &pending_threads, Some(&card.id));
                }
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => {
                    reconcile_resolved_holds(&host, &pending_threads, None);
                }
                Err(RecvError::Closed) => return,
            }
        }
    });
    (guard, task)
}
