//! Host-wide live browser preview frames hub (`subscribe_preview_frames` with `surface: "browser"`)
//! and the shared synchronous gate-generation signal ([LiveStateSignal]) used by both browser and
//! computer-use live preview streams.
//!
//! Privacy and performance invariants:
//! - Every frame flows through the desktop/headless capture-time secret redaction pipeline
//!   (`ScreenTabRequest::LiveFrame`) and fails closed on any redaction error, DevTools attachment,
//!   secret-fill fence, non-JPEG bytes, oversized payload (> 256 KiB), or mid-capture generation
//!   bump.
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

use super::browser_helper::FallbackTabPort;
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
/// Per-frame capture deadline sent to desktop / browser-helper.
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

/// Backend port used by [BrowserLiveFramesHub] to resolve tabs and request redacted JPEG frames.
#[async_trait]
pub trait BrowserLiveFramePort: Send + Sync {
    fn enabled(&self) -> bool;
    fn thread_key(&self, thread_id: &ThreadId) -> Option<String>;
    fn resolve_live_tab(&self, thread_id: &ThreadId, tab_id: Option<&str>) -> Option<ScreenTabRef>;
    fn forget_live_tab(&self, thread_id: &ThreadId, tab_id: &str);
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

/// Host-wide hub streaming redacted live browser frames to subscribed UI / phone / peer viewers.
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

    pub(crate) async fn drain_pending_control_releases(&self, key: &(String, String)) {
        self.control.drain_pending_releases_pub(self, key).await;
    }

    pub(crate) fn notify_worker(&self) {
        self.wake.notify_one();
    }

    /// Releases a paired-person takeover lease ("Give back"), restoring agent access.
    pub async fn release_control(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
    ) -> Result<goat2_contracts::LiveViewControlState, LiveViewControlError> {
        self.control
            .release_control(self, conn_id, thread_id, tab_id)
            .await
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
    /// keeps seeing redacted frames; releasing bumps the gate generation immediately.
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
        let is_closed = owner.closed;
        let is_indeterminate = !is_closed && owner.owner == BrowserTabOwner::Indeterminate;
        let is_local_human = !is_closed && owner.owner == BrowserTabOwner::Person;
        if is_closed {
            self.control
                .revoke_by_tab_ref(Arc::clone(self), &owner.tab_ref, false);
        } else if is_indeterminate {
            self.control
                .revoke_by_tab_ref(Arc::clone(self), &owner.tab_ref, true);
        } else {
            self.control.revoke_stale_generation(self, &owner.tab_ref);
        }
        if !is_closed && !is_indeterminate && !is_local_human {
            return;
        }
        let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        let matching_ids: Vec<(u64, ThreadId)> = viewers
            .iter()
            .filter_map(|(&id, entry)| {
                let tk = self.port.thread_key(&entry.watch.thread_id)?;
                if tk != owner.tab_ref.thread_id.as_str() {
                    return None;
                }
                if let Some(wanted) = entry.watch.tab_id.as_deref()
                    && wanted != owner.tab_ref.tab_id.as_str()
                {
                    return None;
                }
                Some((id, entry.watch.thread_id.clone()))
            })
            .collect();
        if matching_ids.is_empty() {
            return;
        }
        if is_closed {
            let gate_gen = self.signal.bump();
            for (id, thread_id) in matching_ids {
                self.port
                    .forget_live_tab(&thread_id, owner.tab_ref.tab_id.as_str());
                if let Some(entry) = viewers.get_mut(&id) {
                    entry.last_unavailable = Some(PreviewFrameNoPicture::WindowGone);
                    entry
                        .queue
                        .push_unavailable(PreviewFrameNoPicture::WindowGone, gate_gen);
                }
            }
            drop(viewers);
            self.wake.notify_one();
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

    async fn run_worker(
        self: Arc<Self>,
        owners_rx: Option<tokio::sync::broadcast::Receiver<TabOwner>>,
    ) {
        // Drain desktop TabOwner events concurrently in a dedicated task so mid-flight captures
        // or multi-tab workloads can NEVER block or starve owner/close fencing.
        let _owner_watcher = OwnerWatcherGuard(owners_rx.map(|mut rx| {
            let hub = Arc::clone(&self);
            tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(owner) => hub.handle_desktop_owner_event(owner),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            hub.handle_desktop_owner_lag();
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            })
        }));

        let mut in_flight: HashSet<(String, Option<String>)> = HashSet::new();
        let mut in_flight_tasks: tokio::task::JoinSet<(String, Option<String>)> =
            tokio::task::JoinSet::new();

        loop {
            let plan = self.build_capture_plan(&in_flight);
            if plan.empty {
                in_flight_tasks.abort_all();
                in_flight.clear();
                self.worker_running.store(false, Ordering::Release);
                // Re-check after clearing flag so a concurrent subscribe or take_control never orphans the hub.
                let still_empty = self
                    .viewers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_empty()
                    && !self.control.has_leases();
                if !still_empty
                    && self
                        .worker_running
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                {
                    continue;
                }
                break;
            }

            if !plan.due.is_empty() {
                for target in plan.due {
                    let key = (target.thread_id.as_str().to_owned(), target.tab_id.clone());
                    if in_flight.insert(key.clone()) {
                        let hub = Arc::clone(&self);
                        in_flight_tasks.spawn(async move {
                            hub.capture_target(target).await;
                            key
                        });
                    }
                }
            }

            let wake = self.wake.notified();
            tokio::pin!(wake);
            if let Some(sleep_until) = plan.next_wake {
                let sleep = tokio::time::sleep_until(sleep_until);
                tokio::pin!(sleep);
                tokio::select! {
                    biased;
                    Some(joined) = in_flight_tasks.join_next(), if !in_flight_tasks.is_empty() => {
                        if let Ok(key) = joined {
                            in_flight.remove(&key);
                        }
                    }
                    () = &mut wake => {}
                    () = &mut sleep => {}
                }
            } else {
                tokio::select! {
                    biased;
                    Some(joined) = in_flight_tasks.join_next(), if !in_flight_tasks.is_empty() => {
                        if let Ok(key) = joined {
                            in_flight.remove(&key);
                        }
                    }
                    () = &mut wake => {}
                }
            }
        }
    }

    fn build_capture_plan(&self, in_flight: &HashSet<(String, Option<String>)>) -> CapturePlan {
        let now = Instant::now();
        let viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        if viewers.is_empty() {
            return CapturePlan {
                empty: !self.control.has_leases(),
                due: Vec::new(),
                next_wake: None,
            };
        }

        // Group viewers by `(thread_id, tab_id)` so multiple viewers share one capture tick.
        let mut grouped: HashMap<(String, Option<String>), GroupedTarget> = HashMap::new();
        let mut earliest_wake: Option<Instant> = None;

        for (&id, entry) in viewers.iter() {
            let key = (
                entry.watch.thread_id.as_str().to_owned(),
                entry.watch.tab_id.clone(),
            );
            if in_flight.contains(&key) {
                continue;
            }
            let due_at = entry.next_due_at.unwrap_or(now);
            if due_at > now {
                earliest_wake = Some(match earliest_wake {
                    Some(prev) => prev.min(due_at),
                    None => due_at,
                });
                continue;
            }
            let group = grouped.entry(key).or_insert_with(|| GroupedTarget {
                thread_id: entry.watch.thread_id.clone(),
                tab_id: entry.watch.tab_id.clone(),
                max_width: entry.watch.ask.max_width,
                viewer_ids: Vec::new(),
            });
            group.max_width = group.max_width.max(entry.watch.ask.max_width);
            group.viewer_ids.push(id);
        }

        CapturePlan {
            empty: false,
            due: grouped.into_values().collect(),
            next_wake: earliest_wake,
        }
    }

    async fn capture_target(&self, target: GroupedTarget) {
        let now = Instant::now();
        if !self.port.enabled() {
            self.deliver_unavailable(
                &target.viewer_ids,
                PreviewFrameNoPicture::Unsupported,
                false,
                now,
            );
            return;
        }
        let Some(tab_ref) = self
            .port
            .resolve_live_tab(&target.thread_id, target.tab_id.as_deref())
        else {
            self.deliver_unavailable(
                &target.viewer_ids,
                PreviewFrameNoPicture::WindowGone,
                false,
                now,
            );
            return;
        };

        let allow_human_owner = self.is_human_takeover(&target.thread_id, tab_ref.tab_id.as_str());
        let gen_before = self.signal.generation();
        let request = ScreenTabRequest::LiveFrame {
            tab_ref: tab_ref.clone(),
            max_width: Some(target.max_width),
            quality: Some(DEFAULT_LIVE_FRAME_QUALITY),
            allow_human_owner: Some(allow_human_owner),
        };
        let deadline = now + CAPTURE_DEADLINE;
        let sent = self
            .port
            .send_live_frame(&target.thread_id, request, deadline)
            .await;

        let captured_done = Instant::now();
        match sent {
            TabSend::Answered(ScreenTabOutcome::Ok {
                value: Some(val), ..
            }) => {
                // Fail closed if the gate generation advanced while the capture was in flight.
                if self.signal.generation() != gen_before {
                    self.mark_sent_at(&target.viewer_ids, captured_done);
                    return;
                }
                let seq = self.next_frame_seq.fetch_add(1, Ordering::Relaxed);
                let age_ms =
                    u64::try_from(captured_done.saturating_duration_since(now).as_millis())
                        .unwrap_or(0);
                match validate_live_frame_value(val.as_value(), seq, age_ms, target.max_width) {
                    Some(event) => {
                        self.deliver_frame(&target.viewer_ids, event, gen_before, captured_done);
                    }
                    None => {
                        self.deliver_unavailable(
                            &target.viewer_ids,
                            PreviewFrameNoPicture::CaptureFailed,
                            false,
                            captured_done,
                        );
                    }
                }
            }
            TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => match reason {
                ScreenTabRefusalReason::RedactionRefused
                | ScreenTabRefusalReason::DevtoolsOpen
                | ScreenTabRefusalReason::RedactionHistoryLost => {
                    self.deliver_unavailable(
                        &target.viewer_ids,
                        PreviewFrameNoPicture::Private,
                        true,
                        captured_done,
                    );
                }
                ScreenTabRefusalReason::UserInControl => {
                    self.deliver_unavailable(
                        &target.viewer_ids,
                        PreviewFrameNoPicture::Paused,
                        true,
                        captured_done,
                    );
                }
                ScreenTabRefusalReason::TabClosed
                | ScreenTabRefusalReason::StaleGeneration
                | ScreenTabRefusalReason::NotOwner => {
                    self.port
                        .forget_live_tab(&target.thread_id, tab_ref.tab_id.as_str());
                    self.deliver_unavailable(
                        &target.viewer_ids,
                        PreviewFrameNoPicture::WindowGone,
                        true,
                        captured_done,
                    );
                }
                ScreenTabRefusalReason::UnsupportedOp => {
                    self.deliver_unavailable(
                        &target.viewer_ids,
                        PreviewFrameNoPicture::Unsupported,
                        false,
                        captured_done,
                    );
                }
                _ => {
                    self.deliver_unavailable(
                        &target.viewer_ids,
                        PreviewFrameNoPicture::CaptureFailed,
                        false,
                        captured_done,
                    );
                }
            },
            TabSend::Unavailable => {
                self.deliver_unavailable(
                    &target.viewer_ids,
                    PreviewFrameNoPicture::WindowGone,
                    false,
                    captured_done,
                );
            }
            TabSend::Answered(_) | TabSend::NotSent | TabSend::NoAnswer => {
                self.deliver_unavailable(
                    &target.viewer_ids,
                    PreviewFrameNoPicture::CaptureFailed,
                    false,
                    captured_done,
                );
            }
        }
    }

    fn mark_sent_at(&self, viewer_ids: &[u64], at: Instant) {
        let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        for id in viewer_ids {
            if let Some(entry) = viewers.get_mut(id) {
                let interval = Duration::from_millis(u64::from(entry.watch.ask.frame_interval_ms));
                entry.next_due_at = Some(at + interval);
            }
        }
    }

    fn deliver_frame(
        &self,
        viewer_ids: &[u64],
        event: PreviewFrameEvent,
        generation: u64,
        at: Instant,
    ) {
        let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        for id in viewer_ids {
            if let Some(entry) = viewers.get_mut(id) {
                let interval = Duration::from_millis(u64::from(entry.watch.ask.frame_interval_ms));
                entry.next_due_at = Some(at + interval);
                entry.last_unavailable = None;
                entry.queue.push_frame(event.clone(), generation);
            }
        }
    }

    fn deliver_unavailable(
        &self,
        viewer_ids: &[u64],
        reason: PreviewFrameNoPicture,
        bump_generation: bool,
        at: Instant,
    ) {
        let gate_gen = if bump_generation {
            self.signal.bump()
        } else {
            self.signal.generation()
        };
        let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        for id in viewer_ids {
            if let Some(entry) = viewers.get_mut(id) {
                let retry_delay = match reason {
                    PreviewFrameNoPicture::WindowGone | PreviewFrameNoPicture::Unsupported => {
                        Duration::from_millis(NO_TAB_RETRY_MS)
                    }
                    _ => Duration::from_millis(u64::from(entry.watch.ask.frame_interval_ms)),
                };
                entry.next_due_at = Some(at + retry_delay);
                // Always emit Private wipes; deduplicate repeated non-Private unavailable notices.
                let should_send = reason == PreviewFrameNoPicture::Private
                    || entry.last_unavailable != Some(reason);
                entry.last_unavailable = Some(reason);
                if should_send {
                    entry.queue.push_unavailable(reason, gate_gen);
                }
            }
        }
    }
}

struct CapturePlan {
    empty: bool,
    due: Vec<GroupedTarget>,
    next_wake: Option<Instant>,
}

struct GroupedTarget {
    thread_id: ThreadId,
    tab_id: Option<String>,
    max_width: u32,
    viewer_ids: Vec<u64>,
}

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

/// Validates a `live_frame` JSON payload strictly fail-closed.
/// Never reads or retains `url`, `title`, or any page text.
fn validate_live_frame_value(
    val: &serde_json::Value,
    seq: u64,
    age_ms: u64,
    target_max_width: u32,
) -> Option<PreviewFrameEvent> {
    let obj = val.as_object()?;
    if obj.get("mimeType")?.as_str()? != "image/jpeg" {
        return None;
    }
    let width = u32::try_from(obj.get("width")?.as_u64()?).ok()?;
    let height = u32::try_from(obj.get("height")?.as_u64()?).ok()?;
    let max_width = target_max_width.min(limits::PREVIEW_FRAME_BROWSER_MAX_WIDTH);
    if !(1..=max_width).contains(&width) || !(1..=MAX_BROWSER_FRAME_HEIGHT).contains(&height) {
        return None;
    }
    let data = obj.get("base64")?.as_str()?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    if decoded.len() < 2
        || decoded.len() > limits::PREVIEW_FRAME_MAX_BYTES
        || decoded[0] != 0xFF
        || decoded[1] != 0xD8
    {
        return None;
    }
    let captured_at = match obj.get("capturedAt") {
        Some(raw) => {
            let v = raw.as_u64()?;
            if v > limits::MAX_SAFE_WIRE_INTEGER {
                return None;
            }
            v
        }
        None => now_millis(),
    };
    let viewport_width = obj
        .get("viewportWidth")
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&w| (1..=16_384).contains(&w));
    let viewport_height = obj
        .get("viewportHeight")
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&h| (1..=16_384).contains(&h));
    Some(PreviewFrameEvent::Frame {
        seq,
        mime: PreviewFrameMime::ImageJpeg,
        width,
        height,
        viewport_width,
        viewport_height,
        data: data.to_owned(),
        captured_at: Some(captured_at),
        age_ms: Some(age_ms),
        cursor: None,
        cursor_state: None,
        window_id: None,
    })
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::screen_relay::{ScreenRelayTabId, ScreenRelayValue};
    use serde_json::json;
    use std::sync::atomic::AtomicUsize;

    type OutcomeHandler = Box<dyn Fn(&ScreenTabRequest) -> TabSend + Send + Sync>;

    struct FakeBrowserPort {
        enabled: AtomicBool,
        tab: Mutex<Option<ScreenTabRef>>,
        outcome: Mutex<OutcomeHandler>,
        calls: AtomicUsize,
        owners_tx: tokio::sync::broadcast::Sender<TabOwner>,
    }

    impl FakeBrowserPort {
        fn new(
            tab: Option<ScreenTabRef>,
            handler: impl Fn(&ScreenTabRequest) -> TabSend + Send + Sync + 'static,
        ) -> Arc<Self> {
            Arc::new(Self {
                enabled: AtomicBool::new(true),
                tab: Mutex::new(tab),
                outcome: Mutex::new(Box::new(handler)),
                calls: AtomicUsize::new(0),
                owners_tx: tokio::sync::broadcast::channel(32).0,
            })
        }
    }

    #[async_trait]
    impl BrowserLiveFramePort for FakeBrowserPort {
        fn enabled(&self) -> bool {
            self.enabled.load(Ordering::Acquire)
        }

        fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
            Some(format!("goat2-local:{}", thread_id.as_str()))
        }

        fn resolve_live_tab(
            &self,
            _thread_id: &ThreadId,
            tab_id: Option<&str>,
        ) -> Option<ScreenTabRef> {
            let guard = self.tab.lock().unwrap();
            let current = guard.as_ref()?;
            if let Some(wanted) = tab_id
                && current.tab_id.as_str() != wanted
            {
                return None;
            }
            Some(current.clone())
        }

        fn forget_live_tab(&self, _thread_id: &ThreadId, tab_id: &str) {
            let mut guard = self.tab.lock().unwrap();
            if guard.as_ref().is_some_and(|t| t.tab_id.as_str() == tab_id) {
                *guard = None;
            }
        }

        async fn send_live_frame(
            &self,
            _thread_id: &ThreadId,
            request: ScreenTabRequest,
            _deadline: Instant,
        ) -> TabSend {
            self.calls.fetch_add(1, Ordering::AcqRel);
            let handler = self.outcome.lock().unwrap();
            handler(&request)
        }

        fn subscribe_desktop_owners(&self) -> Option<tokio::sync::broadcast::Receiver<TabOwner>> {
            Some(self.owners_tx.subscribe())
        }
    }

    fn sample_tab() -> ScreenTabRef {
        ScreenTabRef {
            thread_id: ThreadId::new("goat2-local:t-1"),
            tab_id: ScreenRelayTabId::new("tab-1").unwrap(),
            generation: 1,
        }
    }

    fn valid_jpeg_b64() -> String {
        base64::engine::general_purpose::STANDARD.encode([0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xD9])
    }

    #[tokio::test]
    async fn delivers_redacted_jpeg_frame_and_stops_when_viewer_drops() {
        let jpeg_b64 = valid_jpeg_b64();
        let expected_b64 = jpeg_b64.clone();
        let port = FakeBrowserPort::new(Some(sample_tab()), move |req| {
            assert!(matches!(
                req,
                ScreenTabRequest::LiveFrame {
                    max_width: Some(720),
                    allow_human_owner: Some(false),
                    ..
                }
            ));
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: ScreenRelayValue::new(json!({
                    "mimeType": "image/jpeg",
                    "base64": jpeg_b64,
                    "width": 720,
                    "height": 450,
                    "capturedAt": 12345
                })),
                receipt: None,
                truncated: false,
            })
        });
        let hub = BrowserLiveFramesHub::new(port.clone());
        let mut rx = hub.subscribe(BrowserPreviewWatch {
            thread_id: ThreadId::new("t-1"),
            tab_id: None,
            ask: BrowserViewerAsk::clamped(Some(720), Some(100)),
        });

        let (event, _gen, carry_private) =
            tokio::time::timeout(Duration::from_secs(2), rx.next_stamped())
                .await
                .expect("frame timeout")
                .expect("stream ended");
        assert!(!carry_private);
        match event {
            PreviewFrameEvent::Frame {
                seq,
                mime,
                width,
                height,
                data,
                captured_at,
                age_ms,
                ..
            } => {
                assert_eq!(seq, 1);
                assert_eq!(mime, PreviewFrameMime::ImageJpeg);
                assert_eq!(width, 720);
                assert_eq!(height, 450);
                assert_eq!(data, expected_b64);
                assert_eq!(captured_at, Some(12345));
                assert!(age_ms.is_some());
            }
            other => panic!("expected frame, got {other:?}"),
        }

        drop(rx);
        tokio::time::sleep(Duration::from_millis(40)).await;
        let calls_after_drop = port.calls.load(Ordering::Acquire);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            port.calls.load(Ordering::Acquire),
            calls_after_drop,
            "zero viewers must stop all frame captures"
        );
    }

    #[tokio::test]
    async fn redaction_refused_bumps_generation_and_emits_sticky_private() {
        let port = FakeBrowserPort::new(Some(sample_tab()), |_| {
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::RedactionRefused,
                receipt: None,
            })
        });
        let hub = BrowserLiveFramesHub::new(port);
        let gen0 = hub.state_signal().generation();
        let mut rx = hub.subscribe(BrowserPreviewWatch {
            thread_id: ThreadId::new("t-1"),
            tab_id: Some("tab-1".into()),
            ask: BrowserViewerAsk::clamped(None, Some(100)),
        });

        let (event, gen1, carry_private) =
            tokio::time::timeout(Duration::from_secs(2), rx.next_stamped())
                .await
                .expect("timeout")
                .expect("ended");
        assert_eq!(
            event,
            PreviewFrameEvent::Unavailable {
                reason: PreviewFrameNoPicture::Private
            }
        );
        assert!(carry_private);
        assert!(gen1 > gen0);
    }

    #[tokio::test]
    async fn user_in_control_pauses_until_human_takeover_lease_enabled() {
        let jpeg_b64 = valid_jpeg_b64();
        let port = FakeBrowserPort::new(Some(sample_tab()), move |req| match req {
            ScreenTabRequest::LiveFrame {
                allow_human_owner: Some(true),
                ..
            } => TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: ScreenRelayValue::new(json!({
                    "mimeType": "image/jpeg",
                    "base64": jpeg_b64,
                    "width": 640,
                    "height": 400,
                    "capturedAt": 99
                })),
                receipt: None,
                truncated: false,
            }),
            _ => TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::UserInControl,
                receipt: None,
            }),
        });
        let hub = BrowserLiveFramesHub::new(port);
        let mut rx = hub.subscribe(BrowserPreviewWatch {
            thread_id: ThreadId::new("t-1"),
            tab_id: Some("tab-1".into()),
            ask: BrowserViewerAsk::clamped(Some(640), Some(100)),
        });

        let (ev1, _, _) = tokio::time::timeout(Duration::from_secs(2), rx.next_stamped())
            .await
            .expect("timeout")
            .expect("ended");
        assert_eq!(
            ev1,
            PreviewFrameEvent::Unavailable {
                reason: PreviewFrameNoPicture::Paused
            }
        );

        hub.set_human_takeover(&ThreadId::new("t-1"), Some("tab-1"), true);
        let (ev2, _, _) = tokio::time::timeout(Duration::from_secs(2), rx.next_stamped())
            .await
            .expect("timeout")
            .expect("ended");
        assert!(matches!(ev2, PreviewFrameEvent::Frame { width: 640, .. }));
    }

    #[tokio::test]
    async fn rejects_oversized_non_jpeg_and_out_of_bounds_dimensions_fail_closed() {
        let mut huge = vec![0xAAu8; limits::PREVIEW_FRAME_MAX_BYTES + 1];
        huge[0] = 0xFF;
        huge[1] = 0xD8;
        let huge_b64 = base64::engine::general_purpose::STANDARD.encode(&huge);
        assert!(
            validate_live_frame_value(
                &json!({
                    "mimeType": "image/jpeg",
                    "base64": huge_b64,
                    "width": 720,
                    "height": 450,
                    "capturedAt": 1
                }),
                1,
                0,
                960,
            )
            .is_none()
        );

        let png_b64 = base64::engine::general_purpose::STANDARD.encode([0x89, 0x50, 0x4E, 0x47]);
        assert!(
            validate_live_frame_value(
                &json!({
                    "mimeType": "image/jpeg",
                    "base64": png_b64,
                    "width": 720,
                    "height": 450,
                    "capturedAt": 1
                }),
                1,
                0,
                960,
            )
            .is_none()
        );

        assert!(
            validate_live_frame_value(
                &json!({
                    "mimeType": "image/jpeg",
                    "base64": valid_jpeg_b64(),
                    "width": limits::PREVIEW_FRAME_BROWSER_MAX_WIDTH + 1,
                    "height": 450,
                    "capturedAt": 1
                }),
                1,
                0,
                960,
            )
            .is_none()
        );

        // Width exceeding the subscribed target max_width fails closed.
        assert!(
            validate_live_frame_value(
                &json!({
                    "mimeType": "image/jpeg",
                    "base64": valid_jpeg_b64(),
                    "width": 720,
                    "height": 450,
                    "capturedAt": 1
                }),
                1,
                0,
                480,
            )
            .is_none()
        );

        // capturedAt above MAX_SAFE_WIRE_INTEGER fails closed so safe_u64_nonnull never drops it.
        assert!(
            validate_live_frame_value(
                &json!({
                    "mimeType": "image/jpeg",
                    "base64": valid_jpeg_b64(),
                    "width": 480,
                    "height": 300,
                    "capturedAt": limits::MAX_SAFE_WIRE_INTEGER + 1
                }),
                1,
                0,
                480,
            )
            .is_none()
        );
    }

    #[tokio::test]
    async fn desktop_tab_close_owner_event_bumps_generation_and_emits_window_gone() {
        let port = FakeBrowserPort::new(Some(sample_tab()), |_| {
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::CaptureTimeout,
                receipt: None,
            })
        });
        let hub = BrowserLiveFramesHub::new(port.clone());
        let mut rx = hub.subscribe(BrowserPreviewWatch {
            thread_id: ThreadId::new("t-1"),
            tab_id: Some("tab-1".into()),
            ask: BrowserViewerAsk::clamped(None, Some(5_000)),
        });
        // Consume initial CaptureFailed.
        let _ = tokio::time::timeout(Duration::from_secs(2), rx.next_stamped())
            .await
            .expect("timeout");
        let gen_before = hub.state_signal().generation();

        let _ = port.owners_tx.send(TabOwner::for_test(
            sample_tab(),
            BrowserTabOwner::Indeterminate,
            2,
            true,
        ));

        let (ev, gen_after, _) = tokio::time::timeout(Duration::from_secs(2), rx.next_stamped())
            .await
            .expect("timeout")
            .expect("ended");
        assert_eq!(
            ev,
            PreviewFrameEvent::Unavailable {
                reason: PreviewFrameNoPicture::WindowGone
            }
        );
        assert!(gen_after > gen_before);
    }

    struct BlockingBrowserPort {
        tab: Mutex<Option<ScreenTabRef>>,
        capture_started: Notify,
        release_capture: Notify,
        owners_tx: tokio::sync::broadcast::Sender<TabOwner>,
    }

    #[async_trait]
    impl BrowserLiveFramePort for BlockingBrowserPort {
        fn enabled(&self) -> bool {
            true
        }

        fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
            Some(format!("goat2-local:{}", thread_id.as_str()))
        }

        fn resolve_live_tab(
            &self,
            _thread_id: &ThreadId,
            _tab_id: Option<&str>,
        ) -> Option<ScreenTabRef> {
            self.tab.lock().unwrap().clone()
        }

        fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {
            *self.tab.lock().unwrap() = None;
        }

        async fn send_live_frame(
            &self,
            _thread_id: &ThreadId,
            _request: ScreenTabRequest,
            _deadline: Instant,
        ) -> TabSend {
            self.capture_started.notify_waiters();
            self.release_capture.notified().await;
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: ScreenRelayValue::new(json!({
                    "mimeType": "image/jpeg",
                    "base64": valid_jpeg_b64(),
                    "width": 640,
                    "height": 400,
                    "capturedAt": 1_700_000_000_000u64
                })),
                receipt: None,
                truncated: false,
            })
        }

        fn subscribe_desktop_owners(&self) -> Option<tokio::sync::broadcast::Receiver<TabOwner>> {
            Some(self.owners_tx.subscribe())
        }
    }

    #[tokio::test]
    async fn mid_flight_desktop_owner_events_fence_immediately_and_discard_late_jpeg() {
        for (case_name, owner_kind, closed, expected_reason) in [
            (
                "local_person_takeover",
                BrowserTabOwner::Person,
                false,
                PreviewFrameNoPicture::Paused,
            ),
            (
                "tab_closed",
                BrowserTabOwner::Indeterminate,
                true,
                PreviewFrameNoPicture::WindowGone,
            ),
            (
                "indeterminate_fail_closed",
                BrowserTabOwner::Indeterminate,
                false,
                PreviewFrameNoPicture::Paused,
            ),
        ] {
            let (owners_tx, _) = tokio::sync::broadcast::channel(16);
            let port = Arc::new(BlockingBrowserPort {
                tab: Mutex::new(Some(sample_tab())),
                capture_started: Notify::new(),
                release_capture: Notify::new(),
                owners_tx,
            });
            let hub = BrowserLiveFramesHub::new(port.clone());
            let started = port.capture_started.notified();
            tokio::pin!(started);
            let mut rx = hub.subscribe(BrowserPreviewWatch {
                thread_id: ThreadId::new("t-1"),
                tab_id: Some("tab-1".into()),
                ask: BrowserViewerAsk::clamped(Some(640), Some(5_000)),
            });

            // Wait until send_live_frame is actively blocked mid-flight.
            tokio::time::timeout(Duration::from_secs(2), started)
                .await
                .expect("capture did not enter mid-flight");
            let gen_before = hub.state_signal().generation();

            // Send desktop owner transition WHILE capture is blocked mid-flight.
            let _ = port
                .owners_tx
                .send(TabOwner::for_test(sample_tab(), owner_kind, 1, closed));

            // Unavailable event MUST arrive immediately while send_live_frame is STILL blocked,
            // and state_signal().generation() MUST have advanced immediately.
            let (ev, gen_after, _) =
                tokio::time::timeout(Duration::from_secs(1), rx.next_stamped())
                    .await
                    .expect("expected immediate fence delivery while capture blocked")
                    .expect("stream ended");
            assert_eq!(
                ev,
                PreviewFrameEvent::Unavailable {
                    reason: expected_reason
                },
                "{case_name}"
            );
            assert!(
                gen_after > gen_before,
                "{case_name}: generation must advance immediately"
            );

            // Now release the blocked capture with a valid JPEG: the late JPEG MUST be discarded!
            port.release_capture.notify_waiters();
            let late = tokio::time::timeout(Duration::from_millis(200), rx.next_stamped()).await;
            assert!(
                late.is_err(),
                "{case_name}: late JPEG from pre-fence capture must be discarded, got {late:?}"
            );
        }
    }

    struct TwoTabHeadOfLinePort {
        slow_started: Notify,
        release_slow: Notify,
    }

    #[async_trait]
    impl BrowserLiveFramePort for TwoTabHeadOfLinePort {
        fn enabled(&self) -> bool {
            true
        }

        fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
            Some(format!("goat2-local:{}", thread_id.as_str()))
        }

        fn resolve_live_tab(
            &self,
            thread_id: &ThreadId,
            tab_id: Option<&str>,
        ) -> Option<ScreenTabRef> {
            Some(ScreenTabRef {
                thread_id: ThreadId::new(format!("goat2-local:{}", thread_id.as_str())),
                tab_id: ScreenRelayTabId::new(tab_id.unwrap_or("tab-1"))?,
                generation: 1,
            })
        }

        fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {}

        async fn send_live_frame(
            &self,
            thread_id: &ThreadId,
            _request: ScreenTabRequest,
            _deadline: Instant,
        ) -> TabSend {
            if thread_id.as_str() == "t-slow" {
                self.slow_started.notify_waiters();
                self.release_slow.notified().await;
            }
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: ScreenRelayValue::new(json!({
                    "mimeType": "image/jpeg",
                    "base64": valid_jpeg_b64(),
                    "width": 640,
                    "height": 400,
                    "capturedAt": 1_700_000_000_000u64
                })),
                receipt: None,
                truncated: false,
            })
        }
    }

    #[tokio::test]
    async fn slow_tab_does_not_head_of_line_block_healthy_tab() {
        let port = Arc::new(TwoTabHeadOfLinePort {
            slow_started: Notify::new(),
            release_slow: Notify::new(),
        });
        let hub = BrowserLiveFramesHub::new(port.clone());
        let slow_started = port.slow_started.notified();
        tokio::pin!(slow_started);

        let _rx_slow = hub.subscribe(BrowserPreviewWatch {
            thread_id: ThreadId::new("t-slow"),
            tab_id: Some("tab-slow".into()),
            ask: BrowserViewerAsk::clamped(Some(640), Some(100)),
        });
        tokio::time::timeout(Duration::from_secs(2), slow_started)
            .await
            .expect("slow tab capture started");

        // Subscribe a second healthy tab while t-slow is still stalled mid-capture.
        let mut rx_fast = hub.subscribe(BrowserPreviewWatch {
            thread_id: ThreadId::new("t-fast"),
            tab_id: Some("tab-fast".into()),
            ask: BrowserViewerAsk::clamped(Some(640), Some(100)),
        });
        let (ev, _, _) = tokio::time::timeout(Duration::from_secs(1), rx_fast.next_stamped())
            .await
            .expect("healthy tab must not be blocked by slow tab")
            .expect("ended");
        assert!(matches!(ev, PreviewFrameEvent::Frame { width: 640, .. }));
        port.release_slow.notify_waiters();
    }
}
