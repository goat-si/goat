//! Interactive control, navigation, close, and remote-pause facade methods for
//! [BrowserLiveFramesHub], extracted from `live_frames.rs` to keep every module <= 600 lines.

use std::sync::Arc;

use goat2_contracts::ThreadId;

use super::BrowserLiveFramesHub;
use crate::screen::live_control::{
    ControlAlive, ControlRevokedCallback, LiveCloseTabRequest, LiveNavigateTabRequest,
    LiveTabClose, LiveViewControlError,
};

impl BrowserLiveFramesHub {
    /// Allocates a unique viewer connection ID for remote peer panel streams.
    pub fn alloc_control_conn_id(&self) -> u64 {
        self.control.alloc_conn_id()
    }

    /// Acquires an exclusive paired-person takeover lease on a browser tab for `conn_id`.
    /// Checks `alive` under the lease lock both before reserving and before completing so a
    /// connection that dies or is revoked concurrently can never leave an orphaned takeover lease.
    pub async fn take_control(
        self: &Arc<Self>,
        conn_id: u64,
        alive: impl Into<ControlAlive>,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
        on_revoked: Option<ControlRevokedCallback>,
    ) -> Result<goat2_contracts::LiveViewControlState, LiveViewControlError> {
        self.control
            .take_control(self, conn_id, alive.into(), thread_id, tab_id, on_revoked)
            .await
    }

    pub(crate) fn control_tab_lock(&self, key: &(String, String)) -> Arc<tokio::sync::Mutex<()>> {
        self.control.tab_op_lock_pub(key)
    }

    pub(crate) fn control_schedule_decay(
        self: &Arc<Self>,
        key: (String, String),
        thread_id: ThreadId,
        tab_id: String,
        expected_turn: u64,
        expected_deadline: u64,
    ) {
        self.control.schedule_decay_check(
            self,
            key,
            thread_id,
            tab_id,
            expected_turn,
            expected_deadline,
        );
    }

    /// [Self::take_control] for a viewer that is not the person at this machine (a paired phone or
    /// another machine): its lease shows in [Self::remote_state] and is refused with
    /// `live_view_paused` while the person here has paused remote control.
    pub async fn take_control_remote(
        self: &Arc<Self>,
        conn_id: u64,
        alive: impl Into<ControlAlive>,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
        on_revoked: Option<ControlRevokedCallback>,
        viewer: goat2_contracts::LiveViewRemoteViewer,
    ) -> Result<goat2_contracts::LiveViewControlState, LiveViewControlError> {
        self.control
            .take_control_as(
                self,
                conn_id,
                alive.into(),
                thread_id,
                tab_id,
                on_revoked,
                Some(viewer),
            )
            .await
    }

    /// Remote viewers' control sessions on this machine and whether they are paused.
    pub fn remote_state(&self) -> goat2_contracts::LiveViewRemoteState {
        self.control.remote_state()
    }

    /// Follows [Self::remote_state].
    pub fn subscribe_remote(
        &self,
    ) -> tokio::sync::watch::Receiver<goat2_contracts::LiveViewRemoteState> {
        self.control.subscribe_remote()
    }

    /// Whether remote viewers' input, takeovers and navigation are refused right now.
    pub fn remote_paused(&self) -> bool {
        self.control.remote_paused()
    }

    /// Pauses (`true`) or resumes remote viewers' control; the person here is never affected.
    /// A pause returns once remote operations already under way have finished.
    pub async fn set_remote_paused(&self, paused: bool) -> goat2_contracts::LiveViewRemoteState {
        self.control.set_remote_paused(paused).await
    }

    /// Ends every remote viewer's control here; they keep watching.
    pub fn cut_remote(self: &Arc<Self>) -> goat2_contracts::LiveViewRemoteState {
        self.control.cut_remote(Arc::clone(self))
    }

    pub(crate) async fn drain_pending_control_releases(&self, key: &(String, String)) {
        self.control.drain_pending_releases_pub(self, key).await;
    }

    /// Opens a new browser tab or navigates an existing browser tab for `thread_id` from an
    /// interactive live-view surface (paired human UI / hosted web / authorized peer only;
    /// never exposed to MCP or agents).
    pub async fn navigate_tab(
        self: &Arc<Self>,
        conn_id: u64,
        alive: impl Into<ControlAlive>,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
        url: goat2_contracts::screen_relay::ScreenRelayUrl,
        open_new_tab: bool,
    ) -> Result<goat2_contracts::LiveViewControlState, LiveViewControlError> {
        self.navigate_tab_as(conn_id, alive, thread_id, tab_id, url, open_new_tab, false)
            .await
    }

    /// [Self::navigate_tab] for a phone or another machine when `remote`: refused with
    /// `live_view_paused` while the person here has paused remote control.
    #[allow(
        clippy::too_many_arguments,
        reason = "navigate_tab's arguments plus whether the viewer is remote"
    )]
    pub async fn navigate_tab_as(
        self: &Arc<Self>,
        conn_id: u64,
        alive: impl Into<ControlAlive>,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
        url: goat2_contracts::screen_relay::ScreenRelayUrl,
        open_new_tab: bool,
        remote: bool,
    ) -> Result<goat2_contracts::LiveViewControlState, LiveViewControlError> {
        self.control
            .navigate_tab(
                self,
                conn_id,
                alive.into(),
                LiveNavigateTabRequest {
                    thread_id,
                    tab_id,
                    url,
                    open_new_tab,
                    remote,
                },
            )
            .await
    }

    /// Closes one browser tab of `thread_id` because a person closed it in a live view (desktop
    /// remote browser panel, hosted web, a paired phone or another machine when `remote`). The
    /// tab's browser closes it, control leases on it end and its viewers see it gone; the desktop
    /// relay then publishes the closed owner record to every subscribed client. Remote callers are
    /// refused with `live_view_paused` while the person here has paused remote control.
    pub async fn close_tab_as(
        self: &Arc<Self>,
        req: LiveCloseTabRequest<'_>,
    ) -> Result<LiveTabClose, LiveViewControlError> {
        self.control.close_tab(self, req).await
    }

    /// Releases a paired-person takeover lease ("Give back"), restoring agent access.
    pub async fn release_control(
        self: &Arc<Self>,
        conn_id: u64,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
    ) -> Result<goat2_contracts::LiveViewControlState, LiveViewControlError> {
        Ok(self.control.release_thread_for_connection(
            Arc::clone(self),
            conn_id,
            thread_id,
            tab_id,
            false,
        ))
    }

    /// Synchronously clears matching takeover leases held by `conn_id` for `thread_id` (and
    /// optional `tab_id`) on stream/subscription teardown, preserving explicit payment/sign-in locks.
    pub fn release_thread_for_connection(
        self: &Arc<Self>,
        conn_id: u64,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
    ) -> goat2_contracts::LiveViewControlState {
        self.control.release_thread_for_connection(
            Arc::clone(self),
            conn_id,
            thread_id,
            tab_id,
            true,
        )
    }

    /// Synchronously clears every takeover lease held by `conn_id` (WS disconnect / revocation)
    /// and spawns bounded cleanup to release held keys/buttons on the tab.
    pub fn release_all_for_connection(self: &Arc<Self>, conn_id: u64) {
        self.control
            .release_all_for_connection(Arc::clone(self), conn_id);
    }

    /// Immediately yields every live-view takeover lease on `thread_id` (e.g., user sent a new
    /// chat message to the owning thread).
    pub fn yield_thread_control(self: &Arc<Self>, thread_id: &ThreadId) {
        let (_, local_tabs) = self
            .cobrowsing
            .yield_on_user_chat_send_with_local_tabs(thread_id);
        self.control
            .yield_thread_control(Arc::clone(self), thread_id, &local_tabs);
    }

    /// Immediately yields any live-view takeover lease on `(thread_id, tab_id)` (e.g., decay
    /// expiry or login/2FA auto-return).
    pub fn yield_tab_control(self: &Arc<Self>, thread_id: &ThreadId, tab_id: &str) {
        let (_, was_local) = self.cobrowsing.yield_tab_returning_local(thread_id, tab_id);
        self.control
            .yield_tab_control(Arc::clone(self), thread_id, tab_id, was_local);
    }

    /// Dispatches one paired-person interactive browser input event while `conn_id` holds control.
    pub async fn send_input(
        self: &Arc<Self>,
        conn_id: u64,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
        event: goat2_contracts::LiveViewInputEvent,
    ) -> Result<goat2_contracts::LiveViewInputAck, LiveViewControlError> {
        self.control
            .send_input(self, conn_id, thread_id, tab_id, event)
            .await
    }
}
