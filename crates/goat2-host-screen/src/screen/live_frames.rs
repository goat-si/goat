//! Host-wide live browser preview frames hub (`subscribe_preview_frames` with `surface: "browser"`)
//! and the shared synchronous gate-generation signal ([LiveStateSignal]) used by both browser and
//! computer-use live preview streams.
//!
//! Privacy and performance invariants:
//! - Frames go only to the owner's authenticated live views (local UI, paired phones, peer
//!   panels); no agent can ask for one (a screen cell cannot name `live_frame`). They show the page
//!   as the owner sees it (owner 2026-12-16), without the agent screenshot's redaction, and fail
//!   closed on non-JPEG bytes, oversized payload (> 256 KiB), or a mid-capture generation bump.
//!   An older backend's redaction refusal still maps to `Private`.
//! - Zero page titles or URLs are ever read or emitted in any preview frame event.
//! - Capture stops immediately when zero viewers remain; frame width (16..=960) and interval
//!   (100..=5000 ms) are strictly bounded so paired phones stay cool.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use base64::Engine as _;
use goat2_contracts::screen_relay::{
    ScreenTabOutcome, ScreenTabRef, ScreenTabRefusalReason, ScreenTabRequest,
};
use goat2_contracts::subscribe::BrowserTabOwner;
use goat2_contracts::{
    PreviewFrameEvent, PreviewFrameMime, PreviewFrameNoPicture, ThreadId, limits,
};
use tokio::sync::Notify;
use tokio::time::Instant;

use super::headless_browser::FallbackTabPort;
use super::live_control::{
    ControlAlive, ControlRevokedCallback, LiveControlTable, LiveViewControlError,
};
use super::relay::{TabOwner, TabPort, TabSend};

/// Default browser live frame width (px) when caller omits `maxWidth`.
pub const DEFAULT_BROWSER_MAX_WIDTH: u32 = 720;
/// Minimum allowed browser live frame width (px).
pub const MIN_BROWSER_MAX_WIDTH: u32 = 16;
/// Maximum allowed browser live frame height (px).
pub const MAX_BROWSER_FRAME_HEIGHT: u32 = 4096;
/// Default browser live frame interval (ms) — 4 fps keeps paired phones cool.
pub const DEFAULT_BROWSER_INTERVAL_MS: u32 = 250;
/// Minimum browser live frame interval (ms) — caps capture at 10 fps.
pub const MIN_BROWSER_INTERVAL_MS: u32 = 100;
/// Maximum browser live frame interval (ms).
pub const MAX_BROWSER_INTERVAL_MS: u32 = 5_000;
/// Per-frame capture deadline sent to the desktop or the headless browser.
const CAPTURE_DEADLINE: Duration = Duration::from_millis(2_500);
/// Default JPEG quality requested for browser live frames.
const DEFAULT_LIVE_FRAME_QUALITY: u8 = 70;
/// Idle poll interval while waiting for a thread's first browser tab to open.
const NO_TAB_RETRY_MS: u64 = 500;

/// Synchronous control-state generation fence shared between `CuaAppEngine`/`HostDesk`,
/// `LiveFramesHub`, `BrowserLiveFramesHub`, and WebSocket preview-frame slots.
///
/// Every control-state mutation (stop, pause, revoke, mode change, session lock, activity expiry,
/// tab close, redaction refusal, local takeover) calls [LiveStateSignal::bump], which
/// synchronously increments `generation` before notifying waiters. Both the hubs and the WebSocket
/// writer compare a frame's stamped generation against `generation()` before emitting pixels,
/// preventing any stale JPEG from passing after a gate closure even before async loops reconcile.
#[derive(Default)]
pub struct LiveStateSignal {
    generation: AtomicU64,
    notify: Notify,
}

impl LiveStateSignal {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Synchronously advances the gate generation and wakes all waiters.
    pub fn bump(&self) -> u64 {
        let next = self
            .generation
            .fetch_add(1, Ordering::AcqRel)
            .saturating_add(1);
        self.notify.notify_waiters();
        next
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.notify.notified()
    }
}

/// Clamped width and pacing request for a browser live-view viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserViewerAsk {
    pub max_width: u32,
    pub frame_interval_ms: u32,
}

impl BrowserViewerAsk {
    pub fn clamped(max_width: Option<u32>, frame_interval_ms: Option<u32>) -> Self {
        Self {
            max_width: max_width.unwrap_or(DEFAULT_BROWSER_MAX_WIDTH).clamp(
                MIN_BROWSER_MAX_WIDTH,
                limits::PREVIEW_FRAME_BROWSER_MAX_WIDTH,
            ),
            frame_interval_ms: frame_interval_ms
                .unwrap_or(DEFAULT_BROWSER_INTERVAL_MS)
                .clamp(MIN_BROWSER_INTERVAL_MS, MAX_BROWSER_INTERVAL_MS),
        }
    }
}

/// Subscription target for [BrowserLiveFramesHub::subscribe].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserPreviewWatch {
    pub thread_id: ThreadId,
    pub tab_id: Option<String>,
    pub ask: BrowserViewerAsk,
}

/// Backend port used by [BrowserLiveFramesHub] to resolve tabs and request live JPEG frames.
#[async_trait]
pub trait BrowserLiveFramePort: Send + Sync {
    fn enabled(&self) -> bool;
    fn thread_key(&self, thread_id: &ThreadId) -> Option<String>;
    fn resolve_live_tab(&self, thread_id: &ThreadId, tab_id: Option<&str>) -> Option<ScreenTabRef>;
    fn forget_live_tab(&self, thread_id: &ThreadId, tab_id: &str);
    /// True when this port knows `tab_id` of `thread_id` but cannot reach the browser holding it
    /// now (its desktop detached, its headless browser stopped): a close cannot reach the tab, so
    /// it must not be reported as already gone.
    fn holds_unreachable_tab(&self, _thread_id: &ThreadId, _tab_id: &str) -> bool {
        false
    }
    /// The open tab of `thread_id` a person's close names: `tab_id` as the relay names it, or as
    /// the panel and the agent's cells do (a desktop tab's bare id inside its runtime id).
    fn resolve_closable_tab(&self, thread_id: &ThreadId, tab_id: &str) -> Option<ScreenTabRef> {
        self.resolve_live_tab(thread_id, Some(tab_id))
    }
    async fn send_live_frame(
        &self,
        thread_id: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend;
    fn subscribe_desktop_owners(&self) -> Option<tokio::sync::broadcast::Receiver<TabOwner>> {
        None
    }
    fn register_state_signal(&self, _signal: Arc<LiveStateSignal>) {}
}

#[async_trait]
impl BrowserLiveFramePort for FallbackTabPort {
    fn enabled(&self) -> bool {
        TabPort::enabled(self)
    }

    fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
        TabPort::thread_key(self, thread_id).map(|k| k.as_str().to_owned())
    }

    fn resolve_live_tab(&self, thread_id: &ThreadId, tab_id: Option<&str>) -> Option<ScreenTabRef> {
        FallbackTabPort::resolve_live_tab(self, thread_id, tab_id)
    }

    fn forget_live_tab(&self, thread_id: &ThreadId, tab_id: &str) {
        FallbackTabPort::forget_live_tab(self, thread_id, tab_id);
    }

    fn holds_unreachable_tab(&self, thread_id: &ThreadId, tab_id: &str) -> bool {
        FallbackTabPort::holds_unreachable_tab(self, thread_id, tab_id)
    }

    fn resolve_closable_tab(&self, thread_id: &ThreadId, tab_id: &str) -> Option<ScreenTabRef> {
        FallbackTabPort::resolve_closable_tab(self, thread_id, tab_id)
    }

    async fn send_live_frame(
        &self,
        thread_id: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        TabPort::send(self, thread_id, request, deadline).await
    }

    fn subscribe_desktop_owners(&self) -> Option<tokio::sync::broadcast::Receiver<TabOwner>> {
        Some(FallbackTabPort::subscribe_desktop_owners(self))
    }

    fn register_state_signal(&self, signal: Arc<LiveStateSignal>) {
        FallbackTabPort::set_live_frames_signal(self, signal);
    }
}

struct ViewerQueueState {
    undelivered_private: bool,
    latest: Option<(PreviewFrameEvent, u64)>,
    closed: bool,
}

struct ViewerQueue {
    state: Mutex<ViewerQueueState>,
    notify: Notify,
}

impl ViewerQueue {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ViewerQueueState {
                undelivered_private: false,
                latest: None,
                closed: false,
            }),
            notify: Notify::new(),
        })
    }

    fn push_unavailable(&self, reason: PreviewFrameNoPicture, generation: u64) {
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if reason == PreviewFrameNoPicture::Private {
                st.undelivered_private = true;
                st.latest = Some((PreviewFrameEvent::Unavailable { reason }, generation));
            } else if st.undelivered_private {
                st.latest = Some((
                    PreviewFrameEvent::Unavailable {
                        reason: PreviewFrameNoPicture::Private,
                    },
                    generation,
                ));
            } else {
                st.latest = Some((PreviewFrameEvent::Unavailable { reason }, generation));
            }
        }
        self.notify.notify_one();
    }

    fn push_frame(&self, event: PreviewFrameEvent, generation: u64) {
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.latest = Some((event, generation));
        }
        self.notify.notify_one();
    }

    async fn next_stamped(&self) -> Option<(PreviewFrameEvent, u64, bool)> {
        loop {
            let notified = self.notify.notified();
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some((event, generation)) = st.latest.take() {
                    let carry_private = if matches!(
                        event,
                        PreviewFrameEvent::Unavailable {
                            reason: PreviewFrameNoPicture::Private
                        }
                    ) {
                        st.undelivered_private = false;
                        true
                    } else {
                        std::mem::take(&mut st.undelivered_private)
                    };
                    return Some((event, generation, carry_private));
                }
                if st.closed {
                    return None;
                }
            }
            notified.await;
        }
    }
}

struct ViewerEntry {
    watch: BrowserPreviewWatch,
    queue: Arc<ViewerQueue>,
    next_due_at: Option<Instant>,
    last_unavailable: Option<PreviewFrameNoPicture>,
}

struct OwnerWatcherGuard(Option<tokio::task::JoinHandle<()>>);

impl Drop for OwnerWatcherGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

/// Host-wide hub streaming live browser frames to the owner's subscribed UI / phone / peer viewers.
pub struct BrowserLiveFramesHub {
    port: Arc<dyn BrowserLiveFramePort>,
    signal: Arc<LiveStateSignal>,
    next_viewer_id: AtomicU64,
    next_frame_seq: AtomicU64,
    viewers: Mutex<HashMap<u64, ViewerEntry>>,
    /// Active phone/UI human takeover leases keyed by `(thread_id, tab_id_or_star)`.
    human_takeover: Mutex<HashSet<(String, String)>>,
    control: LiveControlTable,
    wake: Notify,
    worker_running: AtomicBool,
}

impl std::fmt::Debug for BrowserLiveFramesHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserLiveFramesHub")
            .field("generation", &self.signal.generation())
            .finish()
    }
}

impl BrowserLiveFramesHub {
    pub fn new(port: Arc<dyn BrowserLiveFramePort>) -> Arc<Self> {
        let signal = LiveStateSignal::new();
        port.register_state_signal(Arc::clone(&signal));
        Arc::new(Self {
            port,
            signal,
            next_viewer_id: AtomicU64::new(1),
            next_frame_seq: AtomicU64::new(1),
            viewers: Mutex::new(HashMap::new()),
            human_takeover: Mutex::new(HashSet::new()),
            control: LiveControlTable::default(),
            wake: Notify::new(),
            worker_running: AtomicBool::new(false),
        })
    }

    pub(crate) fn port(&self) -> &dyn BrowserLiveFramePort {
        &*self.port
    }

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

    pub(crate) fn notify_worker(&self) {
        self.wake.notify_one();
    }

    /// Resets `next_due_at` for viewers watching `thread_id` and wakes the capture loop
    /// immediately (bypassing `NO_TAB_RETRY_MS` after a new tab opens or navigates).
    pub fn wake_viewers_for_thread(&self, thread_id: &ThreadId) {
        {
            let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
            for entry in viewers.values_mut() {
                if entry.watch.thread_id == *thread_id {
                    entry.next_due_at = None;
                }
            }
        }
        self.wake.notify_one();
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
                super::live_control::LiveNavigateTabRequest {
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
        req: super::live_control::LiveCloseTabRequest<'_>,
    ) -> Result<super::live_control::LiveTabClose, LiveViewControlError> {
        self.control.close_tab(self, req).await
    }

    /// A tab closed: ends control leases on it and tells its viewers it is gone (the
    /// [TabOwner] closed record of the desktop relay, or a close this hub made itself).
    pub(crate) fn tab_closed(self: &Arc<Self>, tab_ref: &ScreenTabRef) {
        self.control
            .revoke_by_tab_ref(Arc::clone(self), tab_ref, false);
        let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        let matching_ids = self.viewers_of_tab(&viewers, tab_ref);
        if matching_ids.is_empty() {
            return;
        }
        let gate_gen = self.signal.bump();
        for (id, thread_id) in matching_ids {
            self.port
                .forget_live_tab(&thread_id, tab_ref.tab_id.as_str());
            if let Some(entry) = viewers.get_mut(&id) {
                entry.last_unavailable = Some(PreviewFrameNoPicture::WindowGone);
                entry
                    .queue
                    .push_unavailable(PreviewFrameNoPicture::WindowGone, gate_gen);
            }
        }
        drop(viewers);
        self.wake.notify_one();
    }

    /// The viewers watching `tab_ref` (its thread, and that tab or the thread's newest tab), with
    /// the thread each one watches.
    fn viewers_of_tab(
        &self,
        viewers: &HashMap<u64, ViewerEntry>,
        tab_ref: &ScreenTabRef,
    ) -> Vec<(u64, ThreadId)> {
        viewers
            .iter()
            .filter_map(|(&id, entry)| {
                let tk = self.port.thread_key(&entry.watch.thread_id)?;
                if tk != tab_ref.thread_id.as_str() {
                    return None;
                }
                // A watch names a desktop tab by its runtime id or by the bare id inside it.
                if let Some(wanted) = entry.watch.tab_id.as_deref()
                    && wanted != tab_ref.tab_id.as_str()
                    && super::supervisor::clean_tab_id(Some(tab_ref.tab_id.as_str())).as_deref()
                        != Some(wanted)
                {
                    return None;
                }
                Some((id, entry.watch.thread_id.clone()))
            })
            .collect()
    }

    /// Releases a paired-person takeover lease ("Give back"), restoring agent access.
    pub async fn release_control(
        self: &Arc<Self>,
        conn_id: u64,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
    ) -> Result<goat2_contracts::LiveViewControlState, LiveViewControlError> {
        Ok(self
            .control
            .release_thread_for_connection(Arc::clone(self), conn_id, thread_id, tab_id))
    }

    /// Synchronously clears matching takeover leases held by `conn_id` for `thread_id` (and
    /// optional `tab_id`) and spawns serialized `HumanReleaseControl` cleanup under `tab_op_lock`.
    pub fn release_thread_for_connection(
        self: &Arc<Self>,
        conn_id: u64,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
    ) -> goat2_contracts::LiveViewControlState {
        self.control
            .release_thread_for_connection(Arc::clone(self), conn_id, thread_id, tab_id)
    }

    /// Synchronously clears every takeover lease held by `conn_id` (WS disconnect / revocation)
    /// and spawns bounded cleanup to release held keys/buttons on the tab.
    pub fn release_all_for_connection(self: &Arc<Self>, conn_id: u64) {
        self.control
            .release_all_for_connection(Arc::clone(self), conn_id);
    }

    /// Dispatches one paired-person interactive browser input event while `conn_id` holds control.
    pub async fn send_input(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
        event: goat2_contracts::LiveViewInputEvent,
    ) -> Result<goat2_contracts::LiveViewInputAck, LiveViewControlError> {
        self.control
            .send_input(self, conn_id, thread_id, tab_id, event)
            .await
    }

    pub fn from_tabs(tabs: Arc<FallbackTabPort>) -> Arc<Self> {
        Self::new(tabs as Arc<dyn BrowserLiveFramePort>)
    }

    pub fn state_signal(&self) -> Arc<LiveStateSignal> {
        self.signal.clone()
    }

    /// Synchronously fences any in-flight JPEG and wakes the capture loop.
    pub fn notify_state_change(&self) {
        self.signal.bump();
        self.wake.notify_one();
    }

    /// Marks or clears an explicit paired-person browser takeover lease for `thread_id`/`tab_id`.
    /// While active, `live_frame` requests pass `allow_human_owner: true` so the controlling person
    /// keeps seeing frames; releasing bumps the gate generation immediately.
    pub fn set_human_takeover(&self, thread_id: &ThreadId, tab_id: Option<&str>, active: bool) {
        let key = (
            thread_id.as_str().to_owned(),
            tab_id.unwrap_or("*").to_owned(),
        );
        let mut set = self
            .human_takeover
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let changed = if active {
            set.insert(key)
        } else if tab_id.is_none() {
            let before = set.len();
            set.retain(|(tid, _)| tid != thread_id.as_str());
            set.len() != before
        } else {
            set.remove(&key)
        };
        drop(set);
        if changed {
            self.signal.bump();
            self.wake.notify_one();
        }
    }

    pub fn is_human_takeover(&self, thread_id: &ThreadId, tab_id: &str) -> bool {
        let set = self
            .human_takeover
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        set.contains(&(thread_id.as_str().to_owned(), tab_id.to_owned()))
            || set.contains(&(thread_id.as_str().to_owned(), "*".to_owned()))
    }

    pub fn subscribe(self: &Arc<Self>, watch: BrowserPreviewWatch) -> BrowserLiveFramesRx {
        let id = self.next_viewer_id.fetch_add(1, Ordering::Relaxed);
        let queue = ViewerQueue::new();
        {
            let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
            viewers.insert(
                id,
                ViewerEntry {
                    watch,
                    queue: queue.clone(),
                    next_due_at: None,
                    last_unavailable: None,
                },
            );
        }
        self.ensure_worker_started();
        self.wake.notify_one();
        BrowserLiveFramesRx {
            hub: Arc::clone(self),
            viewer_id: id,
            queue,
        }
    }

    pub(crate) fn ensure_worker_started(self: &Arc<Self>) {
        if self
            .worker_running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        // Subscribe to desktop TabOwner events synchronously BEFORE spawning so close,
        // guest-replace, or indeterminate events emitted right after subscribe/take_control
        // can never be missed.
        let owners_rx = self.port.subscribe_desktop_owners();
        let hub = Arc::clone(self);
        tokio::spawn(async move {
            hub.run_worker(owners_rx).await;
        });
    }

    fn remove_viewer(&self, viewer_id: u64) {
        let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        viewers.remove(&viewer_id);
        drop(viewers);
        self.wake.notify_one();
    }

    fn handle_desktop_owner_event(self: &Arc<Self>, owner: TabOwner) {
        if owner.closed {
            self.tab_closed(&owner.tab_ref);
            return;
        }
        let is_indeterminate = owner.owner == BrowserTabOwner::Indeterminate;
        let is_local_human = owner.owner == BrowserTabOwner::Person;
        if is_indeterminate {
            self.control
                .revoke_by_tab_ref(Arc::clone(self), &owner.tab_ref, true);
        } else {
            self.control.revoke_stale_generation(self, &owner.tab_ref);
        }
        if !is_indeterminate && !is_local_human {
            return;
        }
        let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        let matching_ids = self.viewers_of_tab(&viewers, &owner.tab_ref);
        if matching_ids.is_empty() {
            return;
        }
        if is_indeterminate {
            // Fail closed on relay disconnect/overflow/poisoned ownership: bump generation, forget
            // stale tab tracking, and pause matching viewers immediately.
            let gate_gen = self.signal.bump();
            for (id, thread_id) in matching_ids {
                self.port
                    .forget_live_tab(&thread_id, owner.tab_ref.tab_id.as_str());
                if let Some(entry) = viewers.get_mut(&id) {
                    entry.last_unavailable = Some(PreviewFrameNoPicture::Paused);
                    entry
                        .queue
                        .push_unavailable(PreviewFrameNoPicture::Paused, gate_gen);
                }
            }
            drop(viewers);
            self.wake.notify_one();
            return;
        }
        // Local desktop human takeover pauses viewers unless phone human takeover is explicitly active.
        let non_takeover: Vec<u64> = matching_ids
            .into_iter()
            .filter(|(_, thread_id)| {
                !self.is_human_takeover(thread_id, owner.tab_ref.tab_id.as_str())
            })
            .map(|(id, _)| id)
            .collect();
        if !non_takeover.is_empty() {
            let gate_gen = self.signal.bump();
            for id in non_takeover {
                if let Some(entry) = viewers.get_mut(&id) {
                    entry.last_unavailable = Some(PreviewFrameNoPicture::Paused);
                    entry
                        .queue
                        .push_unavailable(PreviewFrameNoPicture::Paused, gate_gen);
                }
            }
            drop(viewers);
            self.wake.notify_one();
        }
    }

    fn handle_desktop_owner_lag(self: &Arc<Self>) {
        // Missed owner events fail closed across every watched browser tab: revoke active
        // control leases (and release held browser input), bump generation to cancel mid-flight
        // JPEGs, and push Paused.
        self.control.revoke_all(Arc::clone(self));
        let gate_gen = self.signal.bump();
        let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        for entry in viewers.values_mut() {
            entry.last_unavailable = Some(PreviewFrameNoPicture::Paused);
            entry
                .queue
                .push_unavailable(PreviewFrameNoPicture::Paused, gate_gen);
        }
        drop(viewers);
        self.wake.notify_one();
    }
}

mod worker;
#[cfg(test)]
use self::worker::validate_live_frame_value;

/// Subscription handle returned by [BrowserLiveFramesHub::subscribe].
pub struct BrowserLiveFramesRx {
    hub: Arc<BrowserLiveFramesHub>,
    viewer_id: u64,
    queue: Arc<ViewerQueue>,
}

impl BrowserLiveFramesRx {
    pub fn state_signal(&self) -> Arc<LiveStateSignal> {
        self.hub.state_signal()
    }

    pub async fn next_stamped(&mut self) -> Option<(PreviewFrameEvent, u64, bool)> {
        self.queue.next_stamped().await
    }
}

impl Drop for BrowserLiveFramesRx {
    fn drop(&mut self) {
        self.hub.remove_viewer(self.viewer_id);
    }
}

#[cfg(test)]
mod tests;
