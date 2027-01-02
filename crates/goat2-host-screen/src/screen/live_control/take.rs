//! Exclusive paired-person browser takeover acquisition (`HumanTakeControl`).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_contracts::screen_relay::{
    ScreenRelayTabId, ScreenTabOutcome, ScreenTabRefusalReason, ScreenTabRequest,
};
use goat2_contracts::{
    LiveViewControlState, LiveViewController, LiveViewRemoteViewer, PreviewFrameSurface, ThreadId,
};
use tokio::time::Instant;

use super::{
    CONTROL_OP_DEADLINE, ControlAlive, ControlLease, ControlRevokedCallback, LiveControlTable,
    LiveViewControlError, PruneTabOpLocksOnDrop, parse_viewport_dims, paused_error,
};
use crate::screen::live_frames::BrowserLiveFramesHub;
use crate::screen::relay::TabSend;

impl LiveControlTable {
    pub(crate) async fn take_control(
        &self,
        hub: &Arc<BrowserLiveFramesHub>,
        conn_id: u64,
        alive: ControlAlive,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
        on_revoked: Option<ControlRevokedCallback>,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        self.take_control_as(hub, conn_id, alive, thread_id, tab_id, on_revoked, None)
            .await
    }

    /// [Self::take_control] for a viewer that is not the person at this machine when `remote` is
    /// set: its lease is listed in [Self::remote_state] and refused while remote control is paused.
    #[allow(
        clippy::too_many_arguments,
        reason = "take_control's arguments plus the remote viewer kind"
    )]
    pub(crate) async fn take_control_as(
        &self,
        hub: &Arc<BrowserLiveFramesHub>,
        conn_id: u64,
        alive: ControlAlive,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
        on_revoked: Option<ControlRevokedCallback>,
        remote: Option<LiveViewRemoteViewer>,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        let _gate = self.remote_gate(remote.is_some()).await;
        if remote.is_some() && self.remote_paused() {
            return Err(paused_error());
        }
        if !hub.port().enabled() {
            return Err(LiveViewControlError::new(
                "not_available",
                "Browser automation is not available on this host.",
            ));
        }
        let Some(tab_ref) = hub.port().resolve_live_tab(thread_id, tab_id) else {
            return Err(LiveViewControlError::new(
                "not_available",
                "No open browser tab is available for this thread.",
            ));
        };
        let key = (
            thread_id.as_str().to_owned(),
            tab_ref.tab_id.as_str().to_owned(),
        );
        let _prune = PruneTabOpLocksOnDrop(&self.tab_op_locks);
        let tab_lock = self.tab_op_lock(&key);
        let _tab_guard = tab_lock.lock_owned().await;
        // Complete any pending async release on this tab BEFORE acquiring a new takeover lease so
        // an older viewer's release can never tear down a newer viewer's takeover.
        self.drain_pending_releases_locked(hub, &key).await;

        let lease_id = self.next_lease_id.fetch_add(1, Ordering::AcqRel);
        let tab_id_wire = ScreenRelayTabId::new(tab_ref.tab_id.as_str());

        {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            if !alive.is_alive() {
                return Err(LiveViewControlError::new(
                    "not_in_control",
                    "Live-view control session ended before takeover began.",
                ));
            }
            if remote.is_some() && self.remote_paused() {
                return Err(paused_error());
            }
            if let Some(existing) = leases.get(&key) {
                if existing.owner_conn_id != conn_id {
                    return Ok(LiveViewControlState {
                        thread_id: thread_id.clone(),
                        surface: PreviewFrameSurface::Browser,
                        tab_id: tab_id_wire,
                        controller: LiveViewController::AnotherViewer,
                        can_operate: true,
                        generation: existing.lease_id,
                        viewport_width: None,
                        viewport_height: None,
                    });
                }
                if existing.ready && existing.tab_ref.generation == tab_ref.generation {
                    return Ok(LiveViewControlState {
                        thread_id: thread_id.clone(),
                        surface: PreviewFrameSurface::Browser,
                        tab_id: tab_id_wire,
                        controller: LiveViewController::You,
                        can_operate: true,
                        generation: existing.lease_id,
                        viewport_width: existing.viewport.0,
                        viewport_height: existing.viewport.1,
                    });
                }
            }
            leases.insert(
                key.clone(),
                ControlLease {
                    owner_conn_id: conn_id,
                    lease_id,
                    thread_id: thread_id.clone(),
                    tab_ref: tab_ref.clone(),
                    ready: false,
                    viewport: (None, None),
                    on_revoked,
                    remote,
                },
            );
            self.publish_remote_locked(&leases);
        }
        // Ensure the desktop TabOwner watcher is subscribed synchronously before dispatching
        // takeover so tab close, guest-replace, or indeterminate events revoke the lease even
        // if no preview frame stream is currently open.
        hub.ensure_worker_started();

        let sent = hub
            .port()
            .send_live_frame(
                thread_id,
                ScreenTabRequest::HumanTakeControl {
                    tab_ref: tab_ref.clone(),
                },
                Instant::now() + CONTROL_OP_DEADLINE,
            )
            .await;

        match sent {
            TabSend::Answered(ScreenTabOutcome::Ok { value, .. }) => {
                let (viewport_width, viewport_height) =
                    parse_viewport_dims(value.as_ref().map(|v| v.as_value()));
                let (still_reserved, paused_mid_flight) = {
                    let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
                    let paused = remote.is_some() && self.remote_paused();
                    if !alive.is_alive() || paused {
                        if leases
                            .get(&key)
                            .is_some_and(|e| e.lease_id == lease_id && e.owner_conn_id == conn_id)
                        {
                            leases.remove(&key);
                            self.publish_remote_locked(&leases);
                        }
                        (false, paused)
                    } else {
                        let reserved = match leases.get_mut(&key) {
                            Some(entry)
                                if entry.lease_id == lease_id && entry.owner_conn_id == conn_id =>
                            {
                                entry.ready = true;
                                entry.viewport = (viewport_width, viewport_height);
                                // Set human_takeover while still holding `leases` (strictly acyclic:
                                // leases -> human_takeover) so a concurrent synchronous release
                                // cannot clear human_takeover before this write lands (P2-2).
                                hub.set_human_takeover(
                                    thread_id,
                                    Some(tab_ref.tab_id.as_str()),
                                    true,
                                );
                                true
                            }
                            _ => false,
                        };
                        if reserved {
                            self.publish_remote_locked(&leases);
                        }
                        (reserved, false)
                    }
                };
                if !still_reserved {
                    // Connection disconnected or revoked while takeover was in flight: fail closed
                    // and immediately release the tab while STILL holding `_tab_guard`.
                    hub.notify_worker();
                    let _ = hub
                        .port()
                        .send_live_frame(
                            thread_id,
                            ScreenTabRequest::HumanReleaseControl { tab_ref },
                            Instant::now() + CONTROL_OP_DEADLINE,
                        )
                        .await;
                    if paused_mid_flight {
                        return Err(paused_error());
                    }
                    return Err(LiveViewControlError::new(
                        "not_in_control",
                        "Live-view control session ended before takeover completed.",
                    ));
                }
                let take_outcome = hub.cobrowsing().record_human_input(
                    thread_id,
                    tab_ref.tab_id.as_str(),
                    crate::screen::cobrowsing::HumanInputEvent::ExplicitTakeover {
                        signin_handover: false,
                        checkout_locked: false,
                    },
                );
                if let Some(until) = take_outcome.decay_until_ms {
                    let now = hub.cobrowsing().now_ms();
                    let delay = until.saturating_sub(now).max(50);
                    self.schedule_decay_check(
                        hub,
                        key.clone(),
                        thread_id.clone(),
                        tab_ref.tab_id.as_str().to_owned(),
                        delay,
                        take_outcome.turn,
                        until,
                    );
                }
                Ok(LiveViewControlState {
                    thread_id: thread_id.clone(),
                    surface: PreviewFrameSurface::Browser,
                    tab_id: tab_id_wire,
                    controller: LiveViewController::You,
                    can_operate: true,
                    generation: lease_id,
                    viewport_width,
                    viewport_height,
                })
            }
            TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
                self.remove_if_matching(&key, lease_id);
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
                let code = match reason {
                    ScreenTabRefusalReason::UnsupportedOp => "not_available",
                    ScreenTabRefusalReason::ParamsNotAllowed => "invalid_request",
                    _ => "not_available",
                };
                Err(LiveViewControlError::new(
                    code,
                    format!("Browser tab refused takeover ({reason:?})."),
                ))
            }
            _ => {
                // Timeout / Unknown: HumanTakeControl may have already reached the browser, so
                // dispatch a best-effort HumanReleaseControl while still holding `_tab_guard`.
                self.remove_if_matching(&key, lease_id);
                hub.notify_worker();
                let _ = hub
                    .port()
                    .send_live_frame(
                        thread_id,
                        ScreenTabRequest::HumanReleaseControl { tab_ref },
                        Instant::now() + CONTROL_OP_DEADLINE,
                    )
                    .await;
                Err(LiveViewControlError::new(
                    "not_available",
                    "Browser tab did not respond to takeover request.",
                ))
            }
        }
    }
}
