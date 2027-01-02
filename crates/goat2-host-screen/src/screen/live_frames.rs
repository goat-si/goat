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
//! - Capture stops immediately when zero viewers remain; legacy callers without `frameCap` stay
//!   within 16..=960 px and 100..=5000 ms, while DPR-aware HD `frameCap` viewers negotiate up to
//!   1920 px strictly bounded by byte and FPS budgets.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use base64::Engine as _;
use goat2_contracts::screen_relay::{
    ScreenTabOutcome, ScreenTabRef, ScreenTabRefusalReason, ScreenTabRequest,
};
use goat2_contracts::subscribe::BrowserTabOwner;
use goat2_contracts::{
    PreviewFrameCap, PreviewFrameDpr, PreviewFrameEvent, PreviewFrameMime, PreviewFrameNoPicture,
    ThreadId, limits,
};
use tokio::sync::Notify;
use tokio::time::Instant;

use super::headless_browser::FallbackTabPort;
use super::live_control::LiveControlTable;
use super::relay::{TabOwner, TabPort, TabSend};
use crate::direct_cdp::ops_live::cast::CastFeed;

mod attached;
mod control_api;
mod follow_cast;
mod frame_cap;
pub use self::frame_cap::*;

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
    /// A close named a tab that no longer resolves: tell the clients that still show it.
    fn note_tab_gone(&self, _thread_id: &ThreadId, _tab_id: &str) {}
    async fn send_live_frame(
        &self,
        thread_id: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend;
    /// The moving picture of the tab, at most `width` pixels wide. None: its viewers poll.
    async fn live_cast(
        &self,
        _thread_id: &ThreadId,
        _tab: &ScreenTabRef,
        _width: u32,
    ) -> Option<CastFeed> {
        None
    }
    fn subscribe_desktop_owners(&self) -> Option<tokio::sync::broadcast::Receiver<TabOwner>> {
        None
    }
    fn register_state_signal(&self, _signal: Arc<LiveStateSignal>) {}
    fn cobrowsing(&self) -> Option<Arc<super::cobrowsing::CobrowsingHub>> {
        None
    }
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

    fn note_tab_gone(&self, thread_id: &ThreadId, tab_id: &str) {
        FallbackTabPort::note_tab_gone(self, thread_id, tab_id);
    }

    async fn send_live_frame(
        &self,
        thread_id: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        TabPort::send(self, thread_id, request, deadline).await
    }

    async fn live_cast(
        &self,
        thread_id: &ThreadId,
        tab: &ScreenTabRef,
        width: u32,
    ) -> Option<CastFeed> {
        FallbackTabPort::live_cast(self, thread_id, tab, width).await
    }

    fn subscribe_desktop_owners(&self) -> Option<tokio::sync::broadcast::Receiver<TabOwner>> {
        Some(FallbackTabPort::subscribe_desktop_owners(self))
    }

    fn register_state_signal(&self, signal: Arc<LiveStateSignal>) {
        FallbackTabPort::set_live_frames_signal(self, signal);
    }

    fn cobrowsing(&self) -> Option<Arc<super::cobrowsing::CobrowsingHub>> {
        Some(Arc::clone(FallbackTabPort::cobrowsing(self)))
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
    /// The cast's picture it had last, and the gate generation that one passed.
    cast_shown: Option<(u64, u64)>,
    /// It polls until then.
    cast_after: Option<Instant>,
    line: Line,
}

/// Whether the pictures of a viewer reach it in time (after OnTheirWay of ovis-sh/ovis, see docs/PROVENANCE.md).
/// It counts once for each picture that was sent, however many had to give way meanwhile, so a line that always
/// loses some adds up and a single stall does not.
#[derive(Default)]
struct Line {
    is_crowded: bool,
    /// A picture gave way to a newer one since the last that was sent.
    is_late: bool,
    against: u32,
}

impl Line {
    const LATE: u32 = 3;
    const IN_TIME: u32 = 12;

    /// Takes whether a new picture replaced one that was not sent yet. True when that changes the line.
    fn offered(&mut self, replaced: bool) -> bool {
        if replaced {
            self.is_late = true;
            return false;
        }
        let was_late = std::mem::take(&mut self.is_late);
        self.against = if was_late == self.is_crowded {
            0
        } else {
            self.against + 1
        };
        let enough = if self.is_crowded {
            Self::IN_TIME
        } else {
            Self::LATE
        };
        let changes = self.against >= enough;
        if changes {
            (self.is_crowded, self.against) = (was_late, 0);
        }
        changes
    }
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
    attached: OnceLock<attached::AttachedTabs>,
    signal: Arc<LiveStateSignal>,
    next_viewer_id: AtomicU64,
    next_frame_seq: AtomicU64,
    viewers: Mutex<HashMap<u64, ViewerEntry>>,
    /// Active phone/UI human takeover leases keyed by `(thread_id, tab_id_or_star)`.
    human_takeover: Mutex<HashSet<(String, String)>>,
    control: LiveControlTable,
    cobrowsing: Arc<super::cobrowsing::CobrowsingHub>,
    wake: Notify,
    /// Told to every follower of a cast, where `wake` reaches the worker alone.
    viewers_changed: tokio::sync::watch::Sender<()>,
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
        let cobrowsing = port.cobrowsing().unwrap_or_default();
        let hub = Arc::new(Self {
            port,
            attached: OnceLock::new(),
            signal,
            next_viewer_id: AtomicU64::new(1),
            next_frame_seq: AtomicU64::new(1),
            viewers: Mutex::new(HashMap::new()),
            human_takeover: Mutex::new(HashSet::new()),
            control: LiveControlTable::default(),
            cobrowsing: Arc::clone(&cobrowsing),
            wake: Notify::new(),
            viewers_changed: tokio::sync::watch::Sender::new(()),
            worker_running: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&hub);
        cobrowsing.set_on_auto_return(Arc::new(move |thread_id, tab_id| {
            if let Some(hub) = weak.upgrade() {
                hub.yield_tab_control(thread_id, tab_id);
            }
        }));
        hub
    }

    pub fn cobrowsing(&self) -> &Arc<super::cobrowsing::CobrowsingHub> {
        &self.cobrowsing
    }

    pub(crate) fn port(&self) -> &dyn BrowserLiveFramePort {
        &*self.port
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
            self.cobrowsing
                .forget_tab(&thread_id, tab_ref.tab_id.as_str());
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
                    cast_shown: None,
                    cast_after: None,
                    line: Line::default(),
                },
            );
        }
        self.ensure_worker_started();
        self.viewers_changed.send_replace(());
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
        self.viewers_changed.send_replace(());
        self.wake.notify_one();
    }

    fn handle_desktop_owner_event(self: &Arc<Self>, owner: TabOwner) {
        if owner.closed {
            self.tab_closed(&owner.tab_ref);
            return;
        }
        let is_indeterminate = owner.owner == BrowserTabOwner::Indeterminate;
        let is_local_human = owner.owner == BrowserTabOwner::Person;
        let is_agent = owner.owner == BrowserTabOwner::Agent;
        if is_indeterminate {
            self.control
                .revoke_by_tab_ref(Arc::clone(self), &owner.tab_ref, true);
        } else {
            self.control.revoke_stale_generation(self, &owner.tab_ref);
        }
        if is_local_human || is_agent {
            let thread_id = ThreadId::new(
                owner
                    .tab_ref
                    .thread_id
                    .as_str()
                    .rsplit_once(':')
                    .map_or(owner.tab_ref.thread_id.as_str(), |(_, tid)| tid),
            );
            if is_local_human
                && !self.is_human_takeover(&thread_id, owner.tab_ref.tab_id.as_str())
                && !self
                    .control
                    .has_lease(&thread_id, owner.tab_ref.tab_id.as_str())
            {
                self.cobrowsing.record_human_input(
                    &thread_id,
                    owner.tab_ref.tab_id.as_str(),
                    super::cobrowsing::HumanInputEvent::LocalDesktopOwned,
                );
            } else if is_agent
                && self
                    .cobrowsing
                    .yield_tab_if_not_locked(&thread_id, owner.tab_ref.tab_id.as_str())
            {
                self.notify_worker();
            }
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

    /// Tells whether the picture just offered to the writer replaced one that was still waiting to be sent.
    pub fn picture_offered(&self, replaced: bool) {
        let mut viewers = self.hub.viewers.lock().unwrap_or_else(|e| e.into_inner());
        let entry = viewers.get_mut(&self.viewer_id);
        let changes = entry.is_some_and(|entry| entry.line.offered(replaced));
        drop(viewers);
        if changes {
            self.hub.viewers_changed.send_replace(());
        }
    }
}

impl Drop for BrowserLiveFramesRx {
    fn drop(&mut self) {
        self.hub.remove_viewer(self.viewer_id);
    }
}

#[cfg(test)]
mod attached_tests;
#[cfg(test)]
mod frame_cap_tests;
#[cfg(test)]
mod tests;
