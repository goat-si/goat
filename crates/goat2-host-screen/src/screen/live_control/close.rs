//! A person closes one browser tab of a thread from a live view (`live_view_close_tab`): the
//! right panel's Browser tab close on the desktop remote browser panel or the hosted web, a paired
//! phone, or another machine over `/mesh/rpc`. Never reachable from MCP or agents.
//!
//! The panel and the agent's cells name a desktop tab by its bare id while the relay names it by its
//! runtime id; the port resolves either within the thread ([BrowserLiveFramePort::resolve_closable_tab]),
//! and the close locks the resolved tab's `tab_op_lock` after any queued control release, so it never
//! lands in the middle of a takeover, an input or a navigation of that tab. Live-view takeovers of the
//! tab end first (their holders hear it and the browser gets `HumanReleaseControl`), because a tab a
//! takeover holds refuses Close; a person at the desktop itself still keeps it (`user_in_control`).
//! The caller's access is checked again after every wait and before every send, and while the
//! browser has not answered a send, the send is dropped as soon as that access ends: a relay
//! request not yet written is never written, and a browser op still waiting never starts. A tab that is
//! already gone answers [LiveTabClose::AlreadyGone]; a tab this host knows but cannot reach, or a
//! refusal from its browser, is an error and the tab stays open.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::ThreadId;
use goat2_contracts::screen_relay::{ScreenTabOutcome, ScreenTabRefusalReason, ScreenTabRequest};
use tokio::time::Instant;

use super::{
    CONTROL_OP_DEADLINE, ControlLease, LiveControlTable, LiveViewControlError,
    PruneTabOpLocksOnDrop,
};
use crate::screen::live_frames::BrowserLiveFramesHub;
use crate::screen::relay::TabSend;

/// How long the tab's browser has to answer the close.
const CLOSE_OP_DEADLINE: Duration = Duration::from_secs(10);
/// How often a send in flight looks at the caller's access again.
const ACCESS_POLL: Duration = Duration::from_millis(20);

/// What a live-view close did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveTabClose {
    /// The tab's browser closed it now.
    Closed,
    /// No such open tab: it closed before (by the agent, another viewer or its browser).
    AlreadyGone,
}

/// One person's close of one tab.
pub struct LiveCloseTabRequest<'a> {
    pub thread_id: &'a ThreadId,
    /// The tab as the panel names it (bare) or as the relay does (runtime id).
    pub tab_id: &'a str,
    /// A phone or another machine closes: held to the remote pause gate.
    pub remote: bool,
    /// The caller's access right now (a phone's or peer's live control ticket); false refuses.
    pub still_allowed: &'a (dyn Fn() -> bool + Send + Sync),
}

fn close_refusal_error(reason: &ScreenTabRefusalReason) -> LiveViewControlError {
    match reason {
        ScreenTabRefusalReason::UserInControl => LiveViewControlError::new(
            "not_in_control",
            "The person at that machine controls this browser tab, so it stays open.",
        ),
        ScreenTabRefusalReason::NotOwner => LiveViewControlError::new(
            "not_allowed",
            "This browser tab belongs to another thread, so it stays open.",
        ),
        ScreenTabRefusalReason::NotAuthorized => LiveViewControlError::new(
            "not_allowed",
            "Browser access is turned off in Settings on that machine, so the tab stays open.",
        ),
        ScreenTabRefusalReason::Disconnected => LiveViewControlError::new(
            "not_available",
            "The browser that holds this tab is not connected, so the tab stays open.",
        ),
        _ => LiveViewControlError::new(
            "not_available",
            format!("The browser refused to close this tab ({reason:?}), so it stays open."),
        ),
    }
}

fn access_ended() -> LiveViewControlError {
    LiveViewControlError::new(
        "not_allowed",
        "Live control of this machine's browser ended, so the tab stays open.",
    )
}

impl LiveControlTable {
    /// Closes the tab in the browser that holds it (see the module docs).
    pub(crate) async fn close_tab(
        &self,
        hub: &Arc<BrowserLiveFramesHub>,
        req: LiveCloseTabRequest<'_>,
    ) -> Result<LiveTabClose, LiveViewControlError> {
        let LiveCloseTabRequest {
            thread_id,
            tab_id,
            remote,
            still_allowed,
        } = req;
        // Held until the close is answered, so a Pause returns only after it.
        let _gate = self.remote_gate(remote).await;
        let refused = || {
            if !still_allowed() {
                Some(access_ended())
            } else if remote && self.remote_paused() {
                Some(super::paused_error())
            } else {
                None
            }
        };
        if let Some(err) = refused() {
            return Err(err);
        }
        if !hub.port().enabled() {
            return Err(LiveViewControlError::new(
                "not_available",
                "Browser automation is not available on this host.",
            ));
        }
        let gone = || {
            if hub.port().holds_unreachable_tab(thread_id, tab_id) {
                Err(close_refusal_error(&ScreenTabRefusalReason::Disconnected))
            } else {
                Ok(LiveTabClose::AlreadyGone)
            }
        };
        let Some(first) = hub.port().resolve_closable_tab(thread_id, tab_id) else {
            return gone();
        };
        let resolved_id = first.tab_id.as_str().to_owned();
        let key = (thread_id.as_str().to_owned(), resolved_id.clone());
        let _prune = PruneTabOpLocksOnDrop(&self.tab_op_locks);
        let tab_lock = self.tab_op_lock(&key);
        let _tab_guard = tab_lock.lock_owned().await;
        self.drain_pending_releases_locked(hub, &key).await;
        // A stale generation means the tab got a new page or guest between the lookup and the
        // close: look it up once more and close the newer one.
        for _ in 0..2 {
            if let Some(err) = refused() {
                return Err(err);
            }
            let Some(tab_ref) = hub.port().resolve_closable_tab(thread_id, &resolved_id) else {
                return gone();
            };
            self.end_takeovers_before_close(hub, &key).await;
            if let Some(err) = refused() {
                return Err(err);
            }
            let Some(sent) = send_while_allowed(
                hub,
                thread_id,
                ScreenTabRequest::Close {
                    tab_ref: tab_ref.clone(),
                },
                Instant::now() + CLOSE_OP_DEADLINE,
                still_allowed,
            )
            .await
            else {
                return Err(LiveViewControlError::new(
                    "not_allowed",
                    "Live control of this machine's browser ended while the tab was closing; it may still be open.",
                ));
            };
            let outcome = match sent {
                TabSend::Answered(ScreenTabOutcome::Ok { .. }) => LiveTabClose::Closed,
                TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::TabClosed,
                    ..
                }) => LiveTabClose::AlreadyGone,
                TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::StaleGeneration,
                    ..
                }) => continue,
                TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
                    return Err(close_refusal_error(&reason));
                }
                TabSend::Unavailable => {
                    return Err(LiveViewControlError::new(
                        "not_available",
                        "No browser is attached on that machine, so the tab could not be closed.",
                    ));
                }
                TabSend::Answered(_) | TabSend::NotSent | TabSend::NoAnswer => {
                    return Err(LiveViewControlError::new(
                        "not_available",
                        "The browser did not answer the close; the tab may still be open.",
                    ));
                }
            };
            hub.port().forget_live_tab(thread_id, &resolved_id);
            hub.tab_closed(&tab_ref);
            hub.wake_viewers_for_thread(thread_id);
            return Ok(outcome);
        }
        Err(LiveViewControlError::new(
            "not_available",
            "The tab changed while it was closing; close it again.",
        ))
    }

    /// Ends every live-view takeover of the tab under its `tab_op_lock`: each holder hears it
    /// (the tab is about to close for everyone), and the browser gets `HumanReleaseControl` so
    /// it no longer treats the tab as a person's and refuses the close. Releases another path
    /// queued meanwhile (a viewer that unsubscribed after the first drain) are sent here too, under
    /// the same lock, before the close.
    async fn end_takeovers_before_close(
        &self,
        hub: &Arc<BrowserLiveFramesHub>,
        key: &(String, String),
    ) {
        let removed: Vec<ControlLease> = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let removed = leases.remove(key).into_iter().collect::<Vec<_>>();
            self.publish_remote_locked(&leases);
            removed
        };
        let releases: Vec<_> = removed
            .iter()
            .filter(|lease| lease.ready)
            .map(|lease| (lease.thread_id.clone(), lease.tab_ref.clone()))
            .collect();
        self.notify_revoked_leases(hub, removed);
        for (thread_id, tab_ref) in releases {
            let _ = hub
                .port()
                .send_live_frame(
                    &thread_id,
                    ScreenTabRequest::HumanReleaseControl { tab_ref },
                    Instant::now() + CONTROL_OP_DEADLINE,
                )
                .await;
        }
        self.drain_pending_releases_locked(hub, key).await;
    }
}

/// Sends `request` and waits for the answer while `still_allowed` holds; None (the send dropped)
/// once it does not. Dropping a relay send before its frame is written takes it off the
/// attachment, so the desktop never gets it; a backend op still waiting for its turn never starts.
async fn send_while_allowed(
    hub: &Arc<BrowserLiveFramesHub>,
    thread_id: &ThreadId,
    request: ScreenTabRequest,
    deadline: Instant,
    still_allowed: &(dyn Fn() -> bool + Send + Sync),
) -> Option<TabSend> {
    let send = hub.port().send_live_frame(thread_id, request, deadline);
    tokio::pin!(send);
    loop {
        tokio::select! {
            sent = &mut send => return Some(sent),
            () = tokio::time::sleep(ACCESS_POLL) => {
                if !still_allowed() {
                    return None;
                }
            }
        }
    }
}
