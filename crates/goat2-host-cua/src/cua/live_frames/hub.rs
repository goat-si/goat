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
use super::{
    CaptureTarget, FrameCaptureSource, FrameGate, HelperFrameMessage, LiveControlProvider,
    PreviewFrameWatch, RECONCILE_MS, RETRY_MS, ViewerAsk, admit_frame, frame_gate, pace,
    pair_frame_cursor, plan_frames,
};

pub use goat2_host_screen::screen::live_frames::LiveStateSignal;

mod control;
mod delivery;
mod tasks;
#[allow(unused_imports, reason = "the parent re-exports what control defines")]
use control::*;
#[allow(unused_imports, reason = "the parent re-exports what delivery defines")]
use delivery::*;
#[allow(unused_imports, reason = "the parent re-exports what tasks defines")]
use tasks::*;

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

    /// The gate has no picture for this viewer. A closed window with no other one to show stays closed: its target is
    /// dropped, which alone would read as "unknown".
    fn send_gate_closed(&mut self, reason: PreviewFrameNoPicture, generation: u64) {
        if reason == PreviewFrameNoPicture::WindowUnknown
            && self.last_unavailable == Some(PreviewFrameNoPicture::WindowGone)
        {
            return;
        }
        self.send_unavailable(reason, generation);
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
    frame_seq: HashMap<String, u64>,
    next_frame_at: HashMap<String, u64>,
    last_helper_unavailable: HashMap<String, PreviewFrameNoPicture>,
    started_at: Instant,
    needs_retry: bool,
    /// The last picture fanned out per target key (see [`delivery::DeliveredFrame`]).
    last_delivered: HashMap<String, delivery::DeliveredFrame>,
}

/// Maximum time allowed for a capture source to stop after its last viewer leaves.
pub(crate) const CAPTURE_STOP_DEADLINE: Duration = Duration::from_secs(6);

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
    /// Tells the run loop that the helper task set `needs_retry`, so it arms its retry timer.
    retry_wake: Arc<Notify>,
    pending_source_cmd: Arc<Mutex<Option<SourceCommand>>>,
    source_idle: tokio::sync::watch::Sender<bool>,
    #[cfg(test)]
    capture_idle_waiting: Notify,
    /// Run-loop wakeups from its timers (Perf-R7 idle tests count them).
    #[cfg(test)]
    pub(super) timer_wakes: std::sync::atomic::AtomicU64,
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
        self.state_signal.bump();
    }
}

pub(super) fn wall_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

impl Drop for LiveFramesHub {
    fn drop(&mut self) {
        self.stop_tasks();
    }
}

/// How long host shutdown waits for the live frames capture source to stop.
pub const HUB_SOURCE_STOP_BUDGET: Duration = Duration::from_secs(3);
