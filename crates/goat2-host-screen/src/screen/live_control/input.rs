//! Per-tab FIFO serialized live-view input dispatch (`HumanInput`).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_contracts::screen_relay::{ScreenTabOutcome, ScreenTabRefusalReason, ScreenTabRequest};
use goat2_contracts::{LiveViewInputAck, LiveViewInputEvent, ThreadId};
use tokio::time::Instant;

use super::guard::{is_forbidden_live_key, is_release_only_input};
use super::revoke::revoked_control_state;
use super::{
    CONTROL_OP_DEADLINE, LiveControlTable, LiveViewControlError, PruneTabOpLocksOnDrop,
    paused_error,
};
use crate::screen::cobrowsing::classify_live_view_input;
use crate::screen::live_frames::BrowserLiveFramesHub;
use crate::screen::relay::TabSend;

impl LiveControlTable {
    pub(crate) async fn send_input(
        &self,
        hub: &Arc<BrowserLiveFramesHub>,
        conn_id: u64,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
        event: LiveViewInputEvent,
    ) -> Result<LiveViewInputAck, LiveViewControlError> {
        if let LiveViewInputEvent::Key {
            ref key,
            ref code,
            key_code,
            modifiers,
            ..
        } = event
            && is_forbidden_live_key(key, code, key_code, modifiers)
        {
            return Err(LiveViewControlError::new(
                "invalid_request",
                "That shortcut is blocked in remote live view.",
            ));
        }

        let key = {
            let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(tid) = tab_id {
                let k = (thread_id.as_str().to_owned(), tid.to_owned());
                match leases.get(&k) {
                    Some(lease) if lease.owner_conn_id == conn_id && lease.ready => k,
                    _ => {
                        return Err(LiveViewControlError::new(
                            "not_in_control",
                            "Take control before sending live-view input.",
                        ));
                    }
                }
            } else {
                // Deterministic selection by highest lease_id when tab_id is omitted.
                leases
                    .iter()
                    .filter(|((th, _), l)| {
                        th == thread_id.as_str() && l.owner_conn_id == conn_id && l.ready
                    })
                    .max_by_key(|(_, l)| l.lease_id)
                    .map(|(k, _)| k.clone())
                    .ok_or_else(|| {
                        LiveViewControlError::new(
                            "not_in_control",
                            "Take control before sending live-view input.",
                        )
                    })?
            }
        };
        let remote = self
            .leases
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .is_some_and(|lease| lease.remote.is_some());
        let _gate = self.remote_gate(remote).await;

        // Serialize per-tab input strictly FIFO with take/release.
        let _prune = PruneTabOpLocksOnDrop(&self.tab_op_locks);
        let lock = self.tab_op_lock(&key);
        let _tab_guard = lock.lock_owned().await;

        let (tab_ref, lease_id) = {
            let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            match leases.get(&key) {
                Some(lease)
                    if lease.owner_conn_id == conn_id
                        && lease.ready
                        && lease.remote.is_some()
                        && self.remote_paused()
                        && !is_release_only_input(&event) =>
                {
                    return Err(paused_error());
                }
                Some(lease) if lease.owner_conn_id == conn_id && lease.ready => {
                    (lease.tab_ref.clone(), lease.lease_id)
                }
                _ => {
                    return Err(LiveViewControlError::new(
                        "not_in_control",
                        "Take control before sending live-view input.",
                    ));
                }
            }
        };

        let activity = classify_live_view_input(&event);
        let outcome =
            hub.cobrowsing()
                .record_human_input(thread_id, tab_ref.tab_id.as_str(), activity);
        if !outcome.ignored
            && let Some(until) = outcome.decay_until_ms
        {
            let now = hub.cobrowsing().now_ms();
            let delay = until.saturating_sub(now).max(50);
            self.schedule_decay_check(
                hub,
                key.clone(),
                thread_id.clone(),
                tab_ref.tab_id.as_str().to_owned(),
                delay,
                outcome.turn,
                until,
            );
        }

        let sent = hub
            .port()
            .send_live_frame(
                thread_id,
                ScreenTabRequest::HumanInput {
                    tab_ref: tab_ref.clone(),
                    event,
                },
                Instant::now() + CONTROL_OP_DEADLINE,
            )
            .await;

        match sent {
            TabSend::Answered(ScreenTabOutcome::Ok { value, .. }) => {
                let editable = value
                    .as_ref()
                    .and_then(|v| v.as_value().get("editable"))
                    .and_then(|v| v.as_bool());
                Ok(LiveViewInputAck { editable })
            }
            TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
                if matches!(
                    reason,
                    ScreenTabRefusalReason::TabClosed
                        | ScreenTabRefusalReason::StaleGeneration
                        | ScreenTabRefusalReason::NotOwner
                        | ScreenTabRefusalReason::NotInControl
                ) && let Some(removed) = self.remove_if_matching(&key, lease_id)
                {
                    hub.set_human_takeover(thread_id, Some(tab_ref.tab_id.as_str()), false);
                    hub.notify_worker();
                    if matches!(
                        reason,
                        ScreenTabRefusalReason::TabClosed
                            | ScreenTabRefusalReason::StaleGeneration
                            | ScreenTabRefusalReason::NotOwner
                    ) {
                        hub.port()
                            .forget_live_tab(thread_id, tab_ref.tab_id.as_str());
                    }
                    if let Some(cb) = removed.on_revoked {
                        let gen_next = self.next_lease_id.fetch_add(1, Ordering::AcqRel);
                        cb(revoked_control_state(
                            thread_id.clone(),
                            tab_ref.tab_id.as_str(),
                            gen_next,
                        ));
                    }
                }
                let code = match reason {
                    ScreenTabRefusalReason::NotInControl => "not_in_control",
                    ScreenTabRefusalReason::ParamsNotAllowed => "invalid_request",
                    _ => "not_available",
                };
                Err(LiveViewControlError::new(
                    code,
                    format!("Live-view input refused ({reason:?})."),
                ))
            }
            _ => Err(LiveViewControlError::new(
                "not_available",
                "Browser tab did not respond to live-view input.",
            )),
        }
    }
}
