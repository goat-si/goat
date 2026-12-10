//! Host-wide live preview frames hub, synchronous gate-generation signal, and non-blocking
//! helper command loop.

use std::collections::{BTreeMap, HashMap};
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use goat2_contracts::{
    LiveViewControlState, LiveViewController, LiveViewInputAck, LiveViewInputEvent,
    PreviewFrameEvent, PreviewFrameNoPicture, PreviewFrameSurface, ThreadId, limits,
};
use goat2_host_screen::screen::live_control::{
    ControlAlive, ControlRevokedCallback, LiveViewControlError,
};
use tokio::sync::{Notify, mpsc};

use super::super::live_control::DesktopLiveControl;
use super::super::private_mode::DisplayMaskPolicy;
use super::{
    CaptureTarget, FrameCaptureSource, FrameGate, HelperFrameMessage, LiveControlProvider,
    PreviewFrameWatch, RECONCILE_MS, RETRY_MS, ViewerAsk, admit_frame, frame_gate, pace,
    pair_frame_cursor, plan_frames,
};

pub use goat2_host_screen::screen::live_frames::LiveStateSignal;

struct ViewerQueueState {
    /// True once `Private` has been published into this queue and has NOT yet been handed off to
    /// the subscriber. Prevents a slow-viewer `Private -> fresh JPEG -> Stop` sequence from losing
    /// the `Private` wipe when `Stop` invalidates the unwritten JPEG.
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

    fn has_undelivered_private(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .undelivered_private
    }

    fn push_unavailable(&self, reason: PreviewFrameNoPicture, generation: u64) {
        {
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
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
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            // Keep `undelivered_private` armed until the subscriber pops this frame (and
            // transfers the wipe obligation to the socket writer) or receives `Private` directly.
            st.latest = Some((event, generation));
        }
        self.notify.notify_one();
    }

    fn close(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .closed = true;
        self.notify.notify_waiters();
    }
}

struct ViewerEntry {
    watch: PreviewFrameWatch,
    queue: Arc<ViewerQueue>,
    last_unavailable: Option<PreviewFrameNoPicture>,
    /// True once `Private` has been published to this viewer, until a fresh admissible `Frame`
    /// arrives. Prevents a subsequent `Paused`/`Stopped` refusal from overwriting the `Private`
    /// wipe before a slow viewer observes it.
    private_sticky: bool,
}

impl ViewerEntry {
    fn send_unavailable(&mut self, reason: PreviewFrameNoPicture, generation: u64) {
        if reason == PreviewFrameNoPicture::Private {
            self.private_sticky = true;
            if self.last_unavailable != Some(reason) || !self.queue.has_undelivered_private() {
                self.last_unavailable = Some(reason);
                self.queue.push_unavailable(reason, generation);
            }
            return;
        }
        if self.private_sticky {
            return;
        }
        if self.queue.has_undelivered_private() {
            // A fresh JPEG was queued over an undelivered `Private` wipe and then the gate closed
            // (`Private -> fresh JPEG -> Stop/Paused`) before the viewer polled: restore `Private`.
            self.private_sticky = true;
            self.last_unavailable = Some(PreviewFrameNoPicture::Private);
            self.queue
                .push_unavailable(PreviewFrameNoPicture::Private, generation);
            return;
        }
        if self.last_unavailable != Some(reason) {
            self.last_unavailable = Some(reason);
            self.queue.push_unavailable(reason, generation);
        }
    }

    fn send_frame(&mut self, event: PreviewFrameEvent, generation: u64) {
        self.private_sticky = false;
        self.last_unavailable = None;
        self.queue.push_frame(event, generation);
    }
}

struct HubState {
    next_viewer_id: u64,
    viewers: HashMap<u64, ViewerEntry>,
    active_frames_id: u64,
    active_targets: Vec<CaptureTarget>,
    active_private_mode: bool,
    frame_seq: HashMap<String, u64>,
    next_frame_at: HashMap<String, u64>,
    last_helper_unavailable: HashMap<String, PreviewFrameNoPicture>,
    started_at: Instant,
    needs_retry: bool,
}

impl HubState {
    fn mono_ms(&self) -> u64 {
        self.started_at
            .elapsed()
            .as_millis()
            .min(u128::from(u64::MAX)) as u64
    }
}

enum SourceCommand {
    Apply {
        frames_id: u64,
        targets: Vec<CaptureTarget>,
        private_mode: bool,
    },
    Stop {
        frames_id: u64,
    },
}

/// Host-wide coordinator for live desktop computer-use preview frame subscriptions.
pub struct LiveFramesHub {
    state: Arc<Mutex<HubState>>,
    provider: Arc<dyn LiveControlProvider>,
    source: Arc<dyn FrameCaptureSource>,
    control: Option<Arc<DesktopLiveControl>>,
    state_signal: Arc<LiveStateSignal>,
    wake: Arc<Notify>,
    source_wake: Arc<Notify>,
    pending_source_cmd: Arc<Mutex<Option<SourceCommand>>>,
    reconcile_lock: Arc<tokio::sync::Mutex<()>>,
    frame_tx: mpsc::UnboundedSender<HelperFrameMessage>,
    shutdown: Arc<AtomicBool>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    state_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    source_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

/// Active viewer handle. Dropping it automatically unsubscribes and stops capture when idle.
pub struct PreviewFrameSubscription {
    viewer_id: u64,
    hub_state: Arc<Mutex<HubState>>,
    hub_wake: Arc<Notify>,
    state_signal: Arc<LiveStateSignal>,
    queue: Arc<ViewerQueue>,
}

impl PreviewFrameSubscription {
    /// Shared control-state generation fence for downstream socket writers.
    pub fn state_signal(&self) -> Arc<LiveStateSignal> {
        self.state_signal.clone()
    }

    /// Waits for and returns `(event, gate_generation, carry_private_wipe)`.
    ///
    /// If a fresh `Frame` replaced an undelivered `Private` wipe and the gate closed before this
    /// call popped it, the stale `Frame` is dropped and `Unavailable { Private }` is yielded
    /// directly. If a live `Frame` is popped while a `Private` wipe was still undelivered,
    /// `carry_private_wipe` is `true` so the socket writer preserves the wipe until either the
    /// replacement `Frame` or `Private` is actually written to the socket.
    pub async fn next_stamped(&mut self) -> Option<(PreviewFrameEvent, u64, bool)> {
        loop {
            let notified = self.queue.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut st = self
                    .queue
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some((event, generation)) = st.latest.take() {
                    if matches!(event, PreviewFrameEvent::Frame { .. })
                        && self.state_signal.generation() != generation
                    {
                        if st.undelivered_private {
                            st.undelivered_private = false;
                            return Some((
                                PreviewFrameEvent::Unavailable {
                                    reason: PreviewFrameNoPicture::Private,
                                },
                                self.state_signal.generation(),
                                true,
                            ));
                        }
                        continue;
                    }
                    let carry_private = st.undelivered_private
                        || matches!(
                            event,
                            PreviewFrameEvent::Unavailable {
                                reason: PreviewFrameNoPicture::Private,
                            }
                        );
                    st.undelivered_private = false;
                    return Some((event, generation, carry_private));
                }
                if st.closed {
                    return None;
                }
            }
            notified.await;
        }
    }

    /// Waits for and returns the next frame or unavailability event.
    pub async fn next(&mut self) -> Option<PreviewFrameEvent> {
        self.next_stamped().await.map(|(event, _, _)| event)
    }
}

impl Drop for PreviewFrameSubscription {
    fn drop(&mut self) {
        {
            let mut st = self
                .hub_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(removed) = st.viewers.remove(&self.viewer_id) {
                let key = removed.watch.key();
                if !st.viewers.values().any(|v| v.watch.key() == key) {
                    st.frame_seq.remove(&key);
                    st.next_frame_at.remove(&key);
                    st.last_helper_unavailable.remove(&key);
                }
            }
        }
        self.hub_wake.notify_one();
    }
}

pub(super) fn wall_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

impl LiveFramesHub {
    pub fn new(
        provider: Arc<dyn LiveControlProvider>,
        source: Arc<dyn FrameCaptureSource>,
    ) -> Arc<Self> {
        Self::with_control(provider, source, None)
    }

    pub fn with_control(
        provider: Arc<dyn LiveControlProvider>,
        source: Arc<dyn FrameCaptureSource>,
        control: Option<Arc<DesktopLiveControl>>,
    ) -> Arc<Self> {
        let (frame_tx, frame_rx) = mpsc::unbounded_channel();
        let state_signal = provider.state_signal();
        let hub = Arc::new(Self {
            state: Arc::new(Mutex::new(HubState {
                next_viewer_id: 1,
                viewers: HashMap::new(),
                active_frames_id: 0,
                active_targets: Vec::new(),
                active_private_mode: false,
                frame_seq: HashMap::new(),
                next_frame_at: HashMap::new(),
                last_helper_unavailable: HashMap::new(),
                started_at: Instant::now(),
                needs_retry: false,
            })),
            provider,
            source,
            control,
            state_signal: state_signal.clone(),
            wake: Arc::new(Notify::new()),
            source_wake: Arc::new(Notify::new()),
            pending_source_cmd: Arc::new(Mutex::new(None)),
            reconcile_lock: Arc::new(tokio::sync::Mutex::new(())),
            frame_tx,
            shutdown: Arc::new(AtomicBool::new(false)),
            task: Mutex::new(None),
            state_task: Mutex::new(None),
            source_task: Mutex::new(None),
        });

        // Dedicated listener keeps a `Notified` waiter registered continuously so control-state
        // bumps are never missed while reconcile or deliver is running.
        let state_wake = hub.wake.clone();
        let state_shutdown = hub.shutdown.clone();
        let state_handle = tokio::spawn(async move {
            loop {
                let notified = state_signal.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if state_shutdown.load(Ordering::Acquire) {
                    break;
                }
                notified.await;
                if state_shutdown.load(Ordering::Acquire) {
                    break;
                }
                state_wake.notify_one();
            }
        });
        *hub.state_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(state_handle);

        // Dedicated helper-I/O task applies the latest capture plan asynchronously so stop,
        // pause, private, and revocation refusals are published immediately without waiting on
        // helper stdin writes or RPC acknowledgements.
        let source_runner = Arc::downgrade(&hub);
        let source_wake = hub.source_wake.clone();
        let source_shutdown = hub.shutdown.clone();
        let source_handle = tokio::spawn(async move {
            Self::source_loop(source_runner, source_wake, source_shutdown).await;
        });
        *hub.source_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(source_handle);

        let runner = Arc::downgrade(&hub);
        let wake = hub.wake.clone();
        let shutdown = hub.shutdown.clone();
        let handle = tokio::spawn(async move {
            Self::run_loop(runner, wake, frame_rx, shutdown).await;
        });
        *hub.task.lock().unwrap_or_else(PoisonError::into_inner) = Some(handle);
        hub
    }

    /// Subscribes a viewer to live desktop frames for `watch`.
    pub fn subscribe(&self, watch: PreviewFrameWatch) -> PreviewFrameSubscription {
        let queue = ViewerQueue::new();
        let viewer_id = {
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let id = st.next_viewer_id;
            st.next_viewer_id = st.next_viewer_id.saturating_add(1);
            st.viewers.insert(
                id,
                ViewerEntry {
                    watch,
                    queue: queue.clone(),
                    last_unavailable: None,
                    private_sticky: false,
                },
            );
            id
        };
        self.wake.notify_one();
        PreviewFrameSubscription {
            viewer_id,
            hub_state: self.state.clone(),
            hub_wake: self.wake.clone(),
            state_signal: self.state_signal.clone(),
            queue,
        }
    }

    /// Number of currently subscribed viewers (for diagnostics and tests).
    pub fn viewer_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .viewers
            .len()
    }

    async fn run_loop(
        hub_weak: std::sync::Weak<Self>,
        wake: Arc<Notify>,
        mut frame_rx: mpsc::UnboundedReceiver<HelperFrameMessage>,
        shutdown: Arc<AtomicBool>,
    ) {
        let mut tick = tokio::time::interval(Duration::from_millis(RECONCILE_MS));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut retry_tick = tokio::time::interval(Duration::from_millis(RETRY_MS));
        retry_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            if shutdown.load(Ordering::Acquire) {
                break;
            }
            tokio::select! {
                biased;
                _ = wake.notified() => {
                    let Some(hub) = hub_weak.upgrade() else { break; };
                    hub.reconcile().await;
                }
                msg = frame_rx.recv() => {
                    let Some(msg) = msg else { break; };
                    let Some(hub) = hub_weak.upgrade() else { break; };
                    hub.deliver(msg).await;
                }
                _ = retry_tick.tick() => {
                    let Some(hub) = hub_weak.upgrade() else { break; };
                    let needs_retry = hub.state.lock().unwrap_or_else(PoisonError::into_inner).needs_retry;
                    if needs_retry {
                        hub.reconcile().await;
                    }
                }
                _ = tick.tick() => {
                    let Some(hub) = hub_weak.upgrade() else { break; };
                    if hub.viewer_count() > 0 {
                        hub.reconcile().await;
                    }
                }
            }
        }
    }

    async fn source_loop(
        hub_weak: std::sync::Weak<Self>,
        source_wake: Arc<Notify>,
        shutdown: Arc<AtomicBool>,
    ) {
        loop {
            let cmd = {
                let Some(hub) = hub_weak.upgrade() else {
                    break;
                };
                let next = hub
                    .pending_source_cmd
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                (hub, next)
            };
            let (hub, maybe_cmd) = cmd;
            let Some(cmd) = maybe_cmd else {
                drop(hub);
                if shutdown.load(Ordering::Acquire) {
                    break;
                }
                source_wake.notified().await;
                continue;
            };
            match cmd {
                SourceCommand::Stop { frames_id } => {
                    let _ = hub
                        .source
                        .set_targets(frames_id, Vec::new(), false, hub.frame_tx.clone())
                        .await;
                    // Only stop the helper if no newer Apply command arrived while stopping.
                    let has_newer = hub
                        .pending_source_cmd
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .is_some();
                    if !has_newer {
                        hub.source.stop().await;
                    }
                }
                SourceCommand::Apply {
                    frames_id,
                    targets,
                    private_mode,
                } => {
                    if let Err(err) = hub
                        .source
                        .set_targets(frames_id, targets, private_mode, hub.frame_tx.clone())
                        .await
                    {
                        let current_gen = hub.state_signal.generation();
                        let mut st = hub.state.lock().unwrap_or_else(PoisonError::into_inner);
                        // Ignore errors from a superseded request: a newer reconcile already took over.
                        if st.active_frames_id != frames_id {
                            continue;
                        }
                        tracing::warn!(
                            target: "goat2_host::cua::live_frames",
                            "failed to apply live capture targets: {err}"
                        );
                        // Invalidate the failed request's frames_id so late frames never pass
                        // (mirrors v1 `DesktopFrames.ts` UNSENT semantics).
                        st.active_frames_id = st.active_frames_id.saturating_add(1);
                        st.next_frame_at.clear();
                        st.needs_retry = true;
                        let active_keys: Vec<String> =
                            st.active_targets.iter().map(|t| t.key.clone()).collect();
                        for entry in st.viewers.values_mut() {
                            let key = entry.watch.key();
                            if active_keys.contains(&key) {
                                entry.send_unavailable(
                                    PreviewFrameNoPicture::CaptureFailed,
                                    current_gen,
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    async fn gate_for(&self, watch: &PreviewFrameWatch) -> (FrameGate, bool) {
        let mut snap = self.provider.snapshot(watch).await;
        if !self.source.supports_frames() {
            snap.frames_supported = false;
        }
        let private_mode = snap.private_mode_enabled;
        let mask = DisplayMaskPolicy::default_security(private_mode);
        (frame_gate(&snap, &mask), private_mode)
    }

    async fn reconcile(&self) {
        let _guard = self.reconcile_lock.lock().await;
        let gen_at_start = self.state_signal.generation();

        let watches_by_key: BTreeMap<String, (PreviewFrameWatch, Vec<ViewerAsk>)> = {
            let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let mut map: BTreeMap<String, (PreviewFrameWatch, Vec<ViewerAsk>)> = BTreeMap::new();
            for entry in st.viewers.values() {
                let key = entry.watch.key();
                map.entry(key)
                    .or_insert_with(|| (entry.watch.clone(), Vec::new()))
                    .1
                    .push(entry.watch.ask);
            }
            map
        };

        let mut gates = BTreeMap::new();
        let mut asks = BTreeMap::new();
        let mut desired_private_mode = false;
        let mut closed_threads: Vec<ThreadId> = Vec::new();
        for (key, (watch, viewer_asks)) in &watches_by_key {
            let (gate, private_mode) = self.gate_for(watch).await;
            desired_private_mode |= private_mode;
            if matches!(gate, FrameGate::Closed(_)) && !closed_threads.contains(&watch.thread_id) {
                closed_threads.push(watch.thread_id.clone());
            }
            gates.insert(key.clone(), gate);
            asks.insert(key.clone(), viewer_asks.clone());
        }

        let desired_targets = plan_frames(&gates, &asks);
        let current_gen = self.state_signal.generation();

        let pending_cmd = {
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let was_retry = st.needs_retry;
            let changed = was_retry
                || st.active_targets != desired_targets
                || (!desired_targets.is_empty() && st.active_private_mode != desired_private_mode);
            let update_id = if changed {
                if was_retry {
                    st.next_frame_at.clear();
                } else {
                    let prev_intervals: HashMap<String, u32> = st
                        .active_targets
                        .iter()
                        .map(|t| (t.key.clone(), t.interval_ms))
                        .collect();
                    st.next_frame_at.retain(|key, _| {
                        desired_targets.iter().any(|t| {
                            t.key == *key
                                && prev_intervals
                                    .get(key)
                                    .is_some_and(|&prev| t.interval_ms >= prev)
                        })
                    });
                }
                st.active_frames_id = st.active_frames_id.saturating_add(1);
                st.active_targets = desired_targets.clone();
                st.active_private_mode = desired_private_mode;
                st.last_helper_unavailable
                    .retain(|key, _| desired_targets.iter().any(|t| t.key == *key));
                st.needs_retry = false;
                Some(st.active_frames_id)
            } else {
                None
            };

            // Publish closed-gate refusals and late-joiner cached refusals IMMEDIATELY, before
            // dispatching any helper I/O, so stop/pause/private/revoke never wait on the helper.
            let needs_retry = st.needs_retry;
            let cached_unavailable = st.last_helper_unavailable.clone();
            for entry in st.viewers.values_mut() {
                let key = entry.watch.key();
                if let Some(FrameGate::Closed(reason)) = gates.get(&key) {
                    entry.send_unavailable(*reason, current_gen);
                } else if update_id.is_some()
                    && matches!(gates.get(&key), Some(FrameGate::Open { .. }))
                    && !needs_retry
                {
                    if !entry.private_sticky {
                        entry.last_unavailable = None;
                    }
                } else if update_id.is_none()
                    && matches!(gates.get(&key), Some(FrameGate::Open { .. }))
                    && !needs_retry
                    && entry.last_unavailable.is_none()
                    && let Some(&cached) = cached_unavailable.get(&key)
                {
                    entry.send_unavailable(cached, current_gen);
                }
            }

            update_id.map(|frames_id| {
                if desired_targets.is_empty() {
                    SourceCommand::Stop { frames_id }
                } else {
                    SourceCommand::Apply {
                        frames_id,
                        targets: desired_targets,
                        private_mode: desired_private_mode,
                    }
                }
            })
        };

        // Privacy Rule 4: any closed gate in `reconcile` must synchronously revoke active desktop
        // takeover leases even before any helper frame arrives (outside `self.state.lock()`).
        if let Some(ctrl) = &self.control {
            for tid in &closed_threads {
                ctrl.state().revoke_thread(tid);
            }
        }
        if let Some(cmd) = pending_cmd {
            self.source.cancel_pending();
            *self
                .pending_source_cmd
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(cmd);
            self.source_wake.notify_one();
        }
        if self.state_signal.generation() != gen_at_start {
            self.wake.notify_one();
        }
    }

    async fn deliver(&self, msg: HelperFrameMessage) {
        let _guard = self.reconcile_lock.lock().await;
        let (msg_frames_id, key) = match &msg {
            HelperFrameMessage::SourceExited { frames_id } => {
                let current_gen = self.state_signal.generation();
                let exited_threads = {
                    let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    if st.active_frames_id != *frames_id || st.active_targets.is_empty() {
                        return;
                    }
                    st.active_frames_id = st.active_frames_id.saturating_add(1);
                    st.next_frame_at.clear();
                    st.needs_retry = true;
                    let active_keys: Vec<String> =
                        st.active_targets.iter().map(|t| t.key.clone()).collect();
                    let mut threads: Vec<ThreadId> = Vec::new();
                    for entry in st.viewers.values_mut() {
                        let key = entry.watch.key();
                        if active_keys.contains(&key) {
                            entry.send_unavailable(
                                PreviewFrameNoPicture::CaptureFailed,
                                current_gen,
                            );
                            if !threads.contains(&entry.watch.thread_id) {
                                threads.push(entry.watch.thread_id.clone());
                            }
                        }
                    }
                    threads
                };
                if let Some(ctrl) = &self.control {
                    for tid in &exited_threads {
                        ctrl.state().revoke_thread(tid);
                    }
                }
                return;
            }
            HelperFrameMessage::Frame { frames_id, key, .. }
            | HelperFrameMessage::Unavailable { frames_id, key, .. } => (*frames_id, key.clone()),
        };
        let (sample_watch, active_frames_id, active_targets) = {
            let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if st.active_frames_id != msg_frames_id {
                return;
            }
            let Some(sample) = st.viewers.values().find(|v| v.watch.key() == key) else {
                return;
            };
            (
                sample.watch.clone(),
                st.active_frames_id,
                st.active_targets.clone(),
            )
        };

        // Re-evaluate live gate at arrival time under the synchronous state-generation fence.
        let gen_before = self.state_signal.generation();
        let (gate, _) = self.gate_for(&sample_watch).await;
        if self.state_signal.generation() != gen_before {
            self.wake.notify_one();
            return;
        }
        let now_ms = wall_ms();
        let Some(mut event) =
            admit_frame(&msg, active_frames_id, &active_targets, Some(&gate), now_ms)
        else {
            match gate {
                FrameGate::Closed(reason) => {
                    let current_gen = self.state_signal.generation();
                    let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    for entry in st.viewers.values_mut() {
                        if entry.watch.key() == key {
                            entry.send_unavailable(reason, current_gen);
                        }
                    }
                    drop(st);
                    if let Some(ctrl) = &self.control {
                        ctrl.state().revoke_thread(&sample_watch.thread_id);
                    }
                    self.wake.notify_one();
                }
                FrameGate::Open { .. } => {
                    self.wake.notify_one();
                }
            }
            return;
        };

        let (viewport_size, cursor_candidate) = if matches!(event, PreviewFrameEvent::Frame { .. })
        {
            (
                self.provider.target_viewport_size(&sample_watch),
                self.provider.target_cursor(&sample_watch),
            )
        } else {
            (None, None)
        };
        if let Some(candidate) = cursor_candidate {
            pair_frame_cursor(
                &mut event,
                candidate.window_id,
                candidate.cursor_at_ms,
                candidate.legacy_cursor,
                candidate.snapshot,
            );
        }

        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        // Final synchronous fence right before fan-out: if control state or active_frames_id
        // changed since gate_for, drop any pixels immediately and wake reconcile.
        if st.active_frames_id != active_frames_id || self.state_signal.generation() != gen_before {
            drop(st);
            self.wake.notify_one();
            return;
        }
        if let PreviewFrameEvent::Frame {
            ref mut seq,
            ref mut viewport_width,
            ref mut viewport_height,
            ..
        } = event
        {
            let interval_ms = st
                .active_targets
                .iter()
                .find(|t| t.key == key)
                .map_or(u64::from(limits::PREVIEW_FRAME_MIN_INTERVAL_MS), |t| {
                    u64::from(t.interval_ms)
                });
            let mono_now = st.mono_ms();
            let next_at = st.next_frame_at.get(&key).copied();
            let Some(updated_next) = pace(mono_now, next_at, interval_ms) else {
                return;
            };
            st.next_frame_at.insert(key.clone(), updated_next);
            let next_seq = st
                .frame_seq
                .get(&key)
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
            st.frame_seq.insert(key.clone(), next_seq);
            *seq = next_seq;
            if let Some((vw, vh)) = viewport_size {
                *viewport_width = Some(vw);
                *viewport_height = Some(vh);
            }
        }

        let mut revoke_for_unavail = false;
        let event_gen = match &event {
            PreviewFrameEvent::Frame { .. } => {
                st.last_helper_unavailable.remove(&key);
                gen_before
            }
            PreviewFrameEvent::Unavailable { reason } => {
                st.last_helper_unavailable.insert(key.clone(), *reason);
                revoke_for_unavail = true;
                if *reason == PreviewFrameNoPicture::Private {
                    // Helper-detected privacy (live private browsing title or focused secure field)
                    // synchronously advances the shared fence so any queued or stalled in-flight
                    // JPEG socket write cancels immediately before finishing.
                    self.state_signal.bump()
                } else {
                    gen_before
                }
            }
        };
        for entry in st.viewers.values_mut() {
            if entry.watch.key() != key {
                continue;
            }
            match &event {
                PreviewFrameEvent::Frame { .. } => {
                    entry.send_frame(event.clone(), event_gen);
                }
                PreviewFrameEvent::Unavailable { reason } => {
                    entry.send_unavailable(*reason, event_gen);
                }
            }
        }
        drop(st);
        if revoke_for_unavail && let Some(ctrl) = &self.control {
            ctrl.state().revoke_thread(&sample_watch.thread_id);
        }
    }

    pub async fn take_control(
        &self,
        conn_id: u64,
        alive: ControlAlive,
        thread_id: &ThreadId,
        on_revoked: ControlRevokedCallback,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        let Some(ctrl) = &self.control else {
            return Err(LiveViewControlError::new(
                "not_available",
                "Desktop computer-use interactive takeover is not available on this host.",
            ));
        };
        ctrl.take_control(conn_id, alive, thread_id, on_revoked)
            .await
    }

    /// [Self::take_control] for the person at this host: see
    /// [crate::cua::live_control::DesktopLiveControl::take_control_local].
    pub async fn take_control_local(
        &self,
        conn_id: u64,
        alive: ControlAlive,
        thread_id: &ThreadId,
        on_revoked: ControlRevokedCallback,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        let Some(ctrl) = &self.control else {
            return Err(LiveViewControlError::new(
                "not_available",
                "Desktop computer-use interactive takeover is not available on this host.",
            ));
        };
        ctrl.take_control_local(conn_id, alive, thread_id, on_revoked)
            .await
    }

    pub async fn release_control(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        let Some(ctrl) = &self.control else {
            return Ok(LiveViewControlState {
                thread_id: thread_id.clone(),
                surface: PreviewFrameSurface::Desktop,
                tab_id: None,
                controller: LiveViewController::None,
                can_operate: false,
                generation: 0,
                viewport_width: None,
                viewport_height: None,
            });
        };
        ctrl.release_control(conn_id, thread_id).await
    }

    pub fn release_thread_for_connection(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
    ) -> LiveViewControlState {
        match &self.control {
            Some(ctrl) => ctrl.release_thread_for_connection(conn_id, thread_id),
            None => LiveViewControlState {
                thread_id: thread_id.clone(),
                surface: PreviewFrameSurface::Desktop,
                tab_id: None,
                controller: LiveViewController::None,
                can_operate: false,
                generation: 0,
                viewport_width: None,
                viewport_height: None,
            },
        }
    }

    pub fn release_all_for_connection(&self, conn_id: u64) {
        if let Some(ctrl) = &self.control {
            ctrl.release_all_for_connection(conn_id);
        }
    }

    pub async fn send_input(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
        event: LiveViewInputEvent,
    ) -> Result<LiveViewInputAck, LiveViewControlError> {
        let Some(ctrl) = &self.control else {
            return Err(LiveViewControlError::new(
                "not_available",
                "Desktop computer-use interactive input is not available on this host.",
            ));
        };
        ctrl.send_input(conn_id, thread_id, event).await
    }
}

impl Drop for LiveFramesHub {
    fn drop(&mut self) {
        self.stop_tasks();
    }
}

impl LiveFramesHub {
    /// Ends the hub's tasks and closes every viewer (shared by [Self::shutdown] and drop).
    fn stop_tasks(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.source.cancel_pending();
        self.wake.notify_one();
        self.source_wake.notify_one();
        if let Some(handle) = self
            .state_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
        if let Some(handle) = self
            .source_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
        if let Some(handle) = self
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
        if let Ok(mut st) = self.state.lock() {
            for entry in st.viewers.values() {
                entry.queue.close();
            }
            st.viewers.clear();
        }
    }

    /// Host shutdown: ends the hub's tasks and viewers, then stops the capture source (the
    /// helper or driver process that streams frames) within [HUB_SOURCE_STOP_BUDGET]. The host
    /// keeps the hub alive until it exits, so drop alone would never stop that process.
    pub async fn shutdown(&self) {
        self.stop_tasks();
        if tokio::time::timeout(HUB_SOURCE_STOP_BUDGET, self.source.stop())
            .await
            .is_err()
        {
            tracing::warn!("live frames source did not stop within its shutdown budget");
        }
    }
}

/// How long host shutdown waits for the live frames capture source to stop.
pub const HUB_SOURCE_STOP_BUDGET: Duration = Duration::from_secs(3);
