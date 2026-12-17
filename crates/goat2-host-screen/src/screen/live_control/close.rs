//! A person closes one browser tab of a thread from a live view (`live_view_close_tab`): the
//! right panel's Browser tab close on the desktop remote browser panel or the hosted web, a paired
//! phone, or another machine over `/mesh/rpc`. Never reachable from MCP or agents.
//!
//! The close goes to the browser that holds the tab (the desktop relay or the host's headless
//! browser) under the tab's `tab_op_lock`, after any queued control release, so it never lands in
//! the middle of a takeover, an input or a navigation of that tab. A tab that is already gone
//! answers [LiveTabClose::AlreadyGone]; a tab this host knows but cannot reach, or a refusal from
//! its browser, is an error and the tab stays open.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::ThreadId;
use goat2_contracts::screen_relay::{ScreenTabOutcome, ScreenTabRefusalReason, ScreenTabRequest};
use tokio::time::Instant;

use super::{LiveControlTable, LiveViewControlError, PruneTabOpLocksOnDrop};
use crate::screen::live_frames::BrowserLiveFramesHub;
use crate::screen::relay::TabSend;

/// How long the tab's browser has to answer the close.
const CLOSE_OP_DEADLINE: Duration = Duration::from_secs(10);

/// What a live-view close did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveTabClose {
    /// The tab's browser closed it now.
    Closed,
    /// No such open tab: it closed before (by the agent, another viewer or its browser).
    AlreadyGone,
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

impl LiveControlTable {
    /// Closes `tab_id` of `thread_id` in the browser that holds it (see the module docs).
    pub(crate) async fn close_tab(
        &self,
        hub: &Arc<BrowserLiveFramesHub>,
        thread_id: &ThreadId,
        tab_id: &str,
        remote: bool,
    ) -> Result<LiveTabClose, LiveViewControlError> {
        // Held until the close is answered, so a Pause returns only after it.
        let _gate = self.remote_gate(remote).await;
        if remote && self.remote_paused() {
            return Err(super::paused_error());
        }
        if !hub.port().enabled() {
            return Err(LiveViewControlError::new(
                "not_available",
                "Browser automation is not available on this host.",
            ));
        }
        let key = (thread_id.as_str().to_owned(), tab_id.to_owned());
        let _prune = PruneTabOpLocksOnDrop(&self.tab_op_locks);
        let tab_lock = self.tab_op_lock(&key);
        let _tab_guard = tab_lock.lock_owned().await;
        self.drain_pending_releases_locked(hub, &key).await;
        // A stale generation means the tab got a new page or guest between the lookup and the
        // close: look it up once more and close the newer one.
        for _ in 0..2 {
            let Some(tab_ref) = hub.port().resolve_live_tab(thread_id, Some(tab_id)) else {
                if hub.port().holds_unreachable_tab(thread_id, tab_id) {
                    return Err(close_refusal_error(&ScreenTabRefusalReason::Disconnected));
                }
                return Ok(LiveTabClose::AlreadyGone);
            };
            let sent = hub
                .port()
                .send_live_frame(
                    thread_id,
                    ScreenTabRequest::Close {
                        tab_ref: tab_ref.clone(),
                    },
                    Instant::now() + CLOSE_OP_DEADLINE,
                )
                .await;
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
            hub.port().forget_live_tab(thread_id, tab_id);
            hub.tab_closed(&tab_ref);
            hub.wake_viewers_for_thread(thread_id);
            return Ok(outcome);
        }
        Err(LiveViewControlError::new(
            "not_available",
            "The tab changed while it was closing; close it again.",
        ))
    }
}
