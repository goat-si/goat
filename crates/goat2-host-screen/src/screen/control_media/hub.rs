//! `ControlMediaStreamHub`: subscriber-driven zero-idle capture coordinator, session revocation
//! registry (`4401` forced close + atomic slot clearing), and explicit takeover lease gating.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::Instant;

use async_trait::async_trait;
use tokio::sync::Notify;

use super::backpressure::{ControlSignal, DualMediaQueue};
use super::cadence::{AdaptiveCadence, CadenceStage, DedupDecision};
use super::envelope::{
    ControlMediaCodec, ControlMediaFrameEnvelope, ControlMediaSurface, FLAG_KEYFRAME,
    FLAG_TAKEOVER_ACTIVE,
};

/// WebSocket close code sent when a control media session is revoked.
pub const CONTROL_MEDIA_CLOSE_REVOKED: u16 = 4401;

/// Maximum revoked session IDs retained in memory to fence pre-minted tickets.
const MAX_REVOKED_SESSION_IDS: usize = 2_048;

/// Stream identity key for subscriber fan-out and zero-idle capture management.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ControlMediaStreamKey {
    pub surface: ControlMediaSurface,
    pub thread_id: String,
    pub target_id: String,
}

impl ControlMediaStreamKey {
    pub fn new(
        surface: ControlMediaSurface,
        thread_id: impl Into<String>,
        target_id: impl Into<String>,
    ) -> Self {
        Self {
            surface,
            thread_id: thread_id.into(),
            target_id: target_id.into(),
        }
    }
}

/// Raw captured frame returned by a [`ControlMediaCaptureSource`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapturedMediaSample {
    Frame {
        codec: ControlMediaCodec,
        width: u16,
        height: u16,
        payload: Vec<u8>,
    },
    PrivateWipe,
    Unavailable {
        reason: String,
    },
}

/// Capture backend driven strictly by active subscribers (0 subscribers = 0 captures).
#[async_trait]
pub trait ControlMediaCaptureSource: Send + Sync + 'static {
    async fn capture(&self, key: &ControlMediaStreamKey) -> CapturedMediaSample;
    /// Called once when the subscriber count transitions `0 -> 1`.
    fn on_stream_started(&self, _key: &ControlMediaStreamKey) {}
    /// Called once when the subscriber count transitions `1 -> 0`.
    fn on_stream_stopped(&self, _key: &ControlMediaStreamKey) {}
}

/// Registered active session handle tracked for instant revocation (`4401`) and atomic slot clear.
struct RegisteredSession {
    session_id: String,
    thread_id: String,
    queue: Arc<DualMediaQueue>,
}

/// Explicit takeover lease state for pure-logic hub streams.
struct TakeoverLease {
    holder_session_id: String,
    generation: u64,
}

struct StreamEntry {
    subscribers: HashMap<u64, Arc<DualMediaQueue>>,
    cadence: AdaptiveCadence,
    seq: u32,
    started_at: Instant,
    wake: Arc<Notify>,
    stop: Arc<AtomicBool>,
    takeover: Option<TakeoverLease>,
    capture_task: Option<tokio::task::JoinHandle<()>>,
}

struct HubInner {
    next_sub_id: u64,
    streams: HashMap<ControlMediaStreamKey, StreamEntry>,
    sessions: HashMap<String, RegisteredSession>,
    revoked_sessions: HashSet<String>,
    revoked_order: std::collections::VecDeque<String>,
    takeover_generation: u64,
    active_capture_count: AtomicU32,
    total_captures: AtomicU64,
}

/// Host-scoped control media streaming hub.
///
/// Manages:
/// - Session registration & instant revocation (`revoke_session` / `revoke_thread` / `revoke_all`)
///   which atomically clears pending media slots and wakes sockets to close with `4401`.
/// - Subscriber-driven zero-idle capture loops with 4-stage adaptive cadence and SHA-256 dedup
///   for generic [`ControlMediaCaptureSource`] implementations.
/// - Explicit takeover lease gating (`acquire_takeover` / `release_takeover` / `assert_takeover`).
pub struct ControlMediaStreamHub {
    inner: Arc<Mutex<HubInner>>,
    source: Option<Arc<dyn ControlMediaCaptureSource>>,
}

impl Default for ControlMediaStreamHub {
    fn default() -> Self {
        Self::new()
    }
}

impl ControlMediaStreamHub {
    /// Create a hub used for session/revocation coordination (e.g., bridging existing Desktop and
    /// Browser live-frames hubs on `/ws/control/media`).
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(HubInner {
                next_sub_id: 1,
                streams: HashMap::new(),
                sessions: HashMap::new(),
                revoked_sessions: HashSet::new(),
                revoked_order: std::collections::VecDeque::new(),
                takeover_generation: 0,
                active_capture_count: AtomicU32::new(0),
                total_captures: AtomicU64::new(0),
            })),
            source: None,
        }
    }

    /// Create a hub backed by a subscriber-driven [`ControlMediaCaptureSource`].
    pub fn with_source(source: Arc<dyn ControlMediaCaptureSource>) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(Mutex::new(HubInner {
                next_sub_id: 1,
                streams: HashMap::new(),
                sessions: HashMap::new(),
                revoked_sessions: HashSet::new(),
                revoked_order: std::collections::VecDeque::new(),
                takeover_generation: 0,
                active_capture_count: AtomicU32::new(0),
                total_captures: AtomicU64::new(0),
            })),
            source: Some(source),
        })
    }

    /// Number of capture loops currently running (always 0 when no subscribers exist).
    pub fn active_capture_streams(&self) -> u32 {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .active_capture_count
            .load(Ordering::Acquire)
    }

    /// Total capture invocations executed across all streams (for zero-idle verification).
    pub fn total_captures(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .total_captures
            .load(Ordering::Acquire)
    }

    /// Current adaptive cadence stage of `key`, if active.
    pub fn cadence_stage(&self, key: &ControlMediaStreamKey) -> Option<CadenceStage> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .streams
            .get(key)
            .map(|entry| entry.cadence.stage())
    }

    /// Check whether `session_id` was revoked before its ticket could be consumed.
    pub fn is_session_revoked(&self, session_id: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .revoked_sessions
            .contains(session_id)
    }

    /// Register an active socket's [`DualMediaQueue`] under `(session_id, thread_id)` so
    /// [`Self::revoke_session`] and [`Self::revoke_thread`] immediately clear its slot and trigger
    /// CloseFrame `4401`. Returns `Err("session_revoked")` if `session_id` was already revoked.
    pub fn register_session(
        self: &Arc<Self>,
        session_id: impl Into<String>,
        thread_id: impl Into<String>,
        queue: Arc<DualMediaQueue>,
    ) -> Result<ControlMediaSessionGuard, &'static str> {
        let session_id = session_id.into();
        let thread_id = thread_id.into();
        {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if inner.revoked_sessions.contains(&session_id) {
                queue.revoke("session_revoked");
                return Err("session_revoked");
            }
            if let Some(prev) = inner.sessions.insert(
                session_id.clone(),
                RegisteredSession {
                    session_id: session_id.clone(),
                    thread_id,
                    queue: Arc::clone(&queue),
                },
            ) {
                prev.queue.revoke("session_replaced");
            }
        }
        Ok(ControlMediaSessionGuard {
            hub: Arc::clone(self),
            session_id,
        })
    }

    /// Revoke one session immediately: remembers the revoked ID (fencing pre-minted tickets),
    /// releases any held takeover lease, atomically clears its media slot, and signals `4401`.
    pub fn revoke_session(&self, session_id: &str, reason: &str) -> bool {
        let queue = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            record_revoked_id(&mut inner, session_id);
            for stream in inner.streams.values_mut() {
                if stream
                    .takeover
                    .as_ref()
                    .is_some_and(|lease| lease.holder_session_id == session_id)
                {
                    stream.takeover = None;
                }
            }
            inner.sessions.remove(session_id).map(|rec| rec.queue)
        };
        if let Some(queue) = queue {
            queue.revoke(reason);
            true
        } else {
            false
        }
    }

    /// Revoke every active control media session bound to `thread_id`.
    pub fn revoke_thread(&self, thread_id: &str, reason: &str) -> usize {
        let queues: Vec<Arc<DualMediaQueue>> = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let ids: Vec<String> = inner
                .sessions
                .values()
                .filter(|rec| rec.thread_id == thread_id)
                .map(|rec| rec.session_id.clone())
                .collect();
            let mut out = Vec::with_capacity(ids.len());
            for id in ids {
                record_revoked_id(&mut inner, &id);
                if let Some(rec) = inner.sessions.remove(&id) {
                    out.push(rec.queue);
                }
            }
            for (key, stream) in inner.streams.iter_mut() {
                if key.thread_id == thread_id {
                    stream.takeover = None;
                }
            }
            out
        };
        let count = queues.len();
        for queue in queues {
            queue.revoke(reason);
        }
        count
    }

    /// Revoke every active session on this hub.
    pub fn revoke_all(&self, reason: &str) -> usize {
        let queues: Vec<Arc<DualMediaQueue>> = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let drained: Vec<RegisteredSession> =
                inner.sessions.drain().map(|(_, rec)| rec).collect();
            for rec in &drained {
                record_revoked_id(&mut inner, &rec.session_id);
            }
            for stream in inner.streams.values_mut() {
                stream.takeover = None;
            }
            drained.into_iter().map(|r| r.queue).collect()
        };
        let count = queues.len();
        for queue in queues {
            queue.revoke(reason);
        }
        count
    }

    /// Acquire an explicit takeover lease on `key` for `session_id` (pure-logic hub streams).
    /// Also wakes adaptive cadence back to Stage 0 (`Active`).
    pub fn acquire_takeover(
        &self,
        key: &ControlMediaStreamKey,
        session_id: &str,
    ) -> Result<u64, &'static str> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.revoked_sessions.contains(session_id) {
            return Err("session_revoked");
        }
        inner.takeover_generation = inner.takeover_generation.saturating_add(1);
        let generation = inner.takeover_generation;
        let entry = inner.streams.get_mut(key).ok_or("stream_not_active")?;
        if let Some(existing) = &entry.takeover
            && existing.holder_session_id != session_id
        {
            return Err("already_taken");
        }
        entry.takeover = Some(TakeoverLease {
            holder_session_id: session_id.to_owned(),
            generation,
        });
        entry.cadence.wake_active();
        entry.wake.notify_one();
        Ok(generation)
    }

    /// Verify `session_id` currently holds the takeover lease on `key` and wake cadence to Active.
    pub fn authorize_takeover_input(
        &self,
        key: &ControlMediaStreamKey,
        session_id: &str,
    ) -> Result<u64, &'static str> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.revoked_sessions.contains(session_id) {
            return Err("session_revoked");
        }
        let entry = inner.streams.get_mut(key).ok_or("not_in_control")?;
        let lease = entry.takeover.as_ref().ok_or("not_in_control")?;
        if lease.holder_session_id != session_id {
            return Err("not_in_control");
        }
        let generation = lease.generation;
        entry.cadence.wake_active();
        entry.wake.notify_one();
        Ok(generation)
    }

    /// Release a takeover lease held by `session_id` on `key`.
    pub fn release_takeover(&self, key: &ControlMediaStreamKey, session_id: &str) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = inner.streams.get_mut(key)
            && entry
                .takeover
                .as_ref()
                .is_some_and(|l| l.holder_session_id == session_id)
        {
            entry.takeover = None;
            return true;
        }
        false
    }

    /// Subscribe to a [`ControlMediaCaptureSource`]-backed stream.
    /// Transitions `0 -> 1` immediately start capture; dropping the last subscription stops capture
    /// immediately (zero-idle guarantee).
    pub fn subscribe(
        self: &Arc<Self>,
        key: ControlMediaStreamKey,
        session_id: impl Into<String>,
    ) -> Result<ControlMediaSubscription, &'static str> {
        let session_id = session_id.into();
        let queue = DualMediaQueue::new(key.surface);
        let session_guard = self.register_session(
            session_id.clone(),
            key.thread_id.clone(),
            Arc::clone(&queue),
        )?;

        let (sub_id, start_source) = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let sub_id = inner.next_sub_id;
            inner.next_sub_id = inner.next_sub_id.saturating_add(1);
            let mut started_now = false;
            let entry = inner.streams.entry(key.clone()).or_insert_with(|| {
                started_now = true;
                StreamEntry {
                    subscribers: HashMap::new(),
                    cadence: AdaptiveCadence::new(),
                    seq: 0,
                    started_at: Instant::now(),
                    wake: Arc::new(Notify::new()),
                    stop: Arc::new(AtomicBool::new(false)),
                    takeover: None,
                    capture_task: None,
                }
            });
            // New subscriber forces the next capture to emit instead of being suppressed by dedup.
            entry.cadence.reset();
            entry.subscribers.insert(sub_id, Arc::clone(&queue));
            entry.wake.notify_one();
            (sub_id, started_now)
        };

        if start_source && let Some(source) = self.source.clone() {
            source.on_stream_started(&key);
            let hub = Arc::clone(self);
            let loop_key = key.clone();
            let (wake, stop) = {
                let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
                inner.active_capture_count.fetch_add(1, Ordering::AcqRel);
                match inner.streams.get(&loop_key) {
                    Some(entry) => (Arc::clone(&entry.wake), Arc::clone(&entry.stop)),
                    None => {
                        inner.active_capture_count.fetch_sub(1, Ordering::AcqRel);
                        return Err("stream_closed");
                    }
                }
            };
            let handle = tokio::spawn(async move {
                run_capture_loop(hub, source, loop_key, wake, stop).await;
            });
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(entry) = inner.streams.get_mut(&key) {
                entry.capture_task = Some(handle);
            } else {
                handle.abort();
            }
        }

        Ok(ControlMediaSubscription {
            hub: Arc::clone(self),
            key,
            sub_id,
            queue,
            _session_guard: session_guard,
        })
    }

    fn unregister_session(&self, session_id: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.sessions.remove(session_id);
        for stream in inner.streams.values_mut() {
            if stream
                .takeover
                .as_ref()
                .is_some_and(|l| l.holder_session_id == session_id)
            {
                stream.takeover = None;
            }
        }
    }

    fn unsubscribe(&self, key: &ControlMediaStreamKey, sub_id: u64) {
        let stopped_stream = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let mut remove_stream = false;
            if let Some(entry) = inner.streams.get_mut(key) {
                entry.subscribers.remove(&sub_id);
                if entry.subscribers.is_empty() {
                    entry.stop.store(true, Ordering::Release);
                    entry.wake.notify_waiters();
                    remove_stream = true;
                }
            }
            if remove_stream {
                inner.streams.remove(key)
            } else {
                None
            }
        };
        if let Some(mut entry) = stopped_stream {
            if let Some(handle) = entry.capture_task.take() {
                handle.abort();
            }
            if let Some(source) = &self.source {
                source.on_stream_stopped(key);
            }
        }
    }
}

fn record_revoked_id(inner: &mut HubInner, session_id: &str) {
    if inner.revoked_sessions.insert(session_id.to_owned()) {
        inner.revoked_order.push_back(session_id.to_owned());
        while inner.revoked_order.len() > MAX_REVOKED_SESSION_IDS {
            if let Some(oldest) = inner.revoked_order.pop_front() {
                inner.revoked_sessions.remove(&oldest);
            }
        }
    }
}

async fn run_capture_loop(
    hub: Arc<ControlMediaStreamHub>,
    source: Arc<dyn ControlMediaCaptureSource>,
    key: ControlMediaStreamKey,
    wake: Arc<Notify>,
    stop: Arc<AtomicBool>,
) {
    struct ActiveCaptureGuard(Arc<Mutex<HubInner>>);
    impl Drop for ActiveCaptureGuard {
        fn drop(&mut self) {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .active_capture_count
                .fetch_sub(1, Ordering::AcqRel);
        }
    }
    let _guard = ActiveCaptureGuard(Arc::clone(&hub.inner));

    while !stop.load(Ordering::Acquire) {
        let sample = source.capture(&key).await;
        if stop.load(Ordering::Acquire) {
            break;
        }
        let next_interval = {
            let mut inner = hub.inner.lock().unwrap_or_else(PoisonError::into_inner);
            inner.total_captures.fetch_add(1, Ordering::Relaxed);
            let Some(entry) = inner.streams.get_mut(&key) else {
                break;
            };
            if entry.subscribers.is_empty() {
                break;
            }
            let elapsed_ms = entry
                .started_at
                .elapsed()
                .as_millis()
                .min(u128::from(u32::MAX)) as u32;
            let takeover_active = entry.takeover.is_some();
            match sample {
                CapturedMediaSample::PrivateWipe => {
                    entry.seq = entry.seq.saturating_add(1);
                    entry.cadence.reset();
                    let seq = entry.seq;
                    let stage = entry.cadence.stage().as_u8();
                    for queue in entry.subscribers.values() {
                        queue.push_private_wipe(key.surface, seq, stage);
                    }
                }
                CapturedMediaSample::Unavailable { reason } => {
                    entry.seq = entry.seq.saturating_add(1);
                    entry.cadence.reset();
                    let seq = entry.seq;
                    let stage = entry.cadence.stage().as_u8();
                    for queue in entry.subscribers.values() {
                        queue.push_signal(ControlSignal::Unavailable {
                            surface: key.surface,
                            reason: reason.clone(),
                            seq,
                            cadence_stage: stage,
                        });
                    }
                }
                CapturedMediaSample::Frame {
                    codec,
                    width,
                    height,
                    payload,
                } => match entry.cadence.observe_payload(&payload) {
                    DedupDecision::Changed { stage } => {
                        entry.seq = entry.seq.saturating_add(1);
                        let flags = FLAG_KEYFRAME
                            | if takeover_active {
                                FLAG_TAKEOVER_ACTIVE
                            } else {
                                0
                            };
                        if let Ok(env) = ControlMediaFrameEnvelope::media(
                            key.surface,
                            codec,
                            flags,
                            entry.seq,
                            width,
                            height,
                            elapsed_ms,
                            stage.as_u8(),
                            payload,
                        ) && let Ok(encoded) = env.encode()
                        {
                            for queue in entry.subscribers.values() {
                                queue.push_binary_frame(encoded.clone(), 0, false);
                            }
                        }
                    }
                    DedupDecision::Duplicate { .. } => {}
                },
            }
            entry.cadence.interval()
        };

        let notified = wake.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if stop.load(Ordering::Acquire) {
            break;
        }
        tokio::select! {
            () = notified => {}
            () = tokio::time::sleep(next_interval) => {}
        }
    }
}

/// RAII registration guard removing a session from [`ControlMediaStreamHub`] on drop.
pub struct ControlMediaSessionGuard {
    hub: Arc<ControlMediaStreamHub>,
    session_id: String,
}

impl Drop for ControlMediaSessionGuard {
    fn drop(&mut self) {
        self.hub.unregister_session(&self.session_id);
    }
}

/// RAII subscription handle for a [`ControlMediaCaptureSource`]-backed stream.
pub struct ControlMediaSubscription {
    hub: Arc<ControlMediaStreamHub>,
    key: ControlMediaStreamKey,
    sub_id: u64,
    queue: Arc<DualMediaQueue>,
    _session_guard: ControlMediaSessionGuard,
}

impl ControlMediaSubscription {
    pub fn queue(&self) -> &Arc<DualMediaQueue> {
        &self.queue
    }
}

impl Drop for ControlMediaSubscription {
    fn drop(&mut self) {
        self.queue.close();
        self.hub.unsubscribe(&self.key, self.sub_id);
    }
}

/// Shared per-`data_dir` weak-reference registry (mirrors `shared_temp_web_sessions_for_data_dir`).
static DATA_DIR_MEDIA_HUBS: OnceLock<Mutex<HashMap<PathBuf, Weak<ControlMediaStreamHub>>>> =
    OnceLock::new();

pub fn shared_control_media_hub_for_data_dir(data_dir: &Path) -> Arc<ControlMediaStreamHub> {
    let key = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let map_lock = DATA_DIR_MEDIA_HUBS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = map_lock.lock().unwrap_or_else(PoisonError::into_inner);
    map.retain(|_, weak| weak.strong_count() > 0);
    if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let created = Arc::new(ControlMediaStreamHub::new());
    map.insert(key, Arc::downgrade(&created));
    created
}
