//! Paired-person exclusive live-view takeover leases and input dispatch for browser tabs.
//!
//! Security & privacy invariants:
//! - Structurally unreachable from MCP / `screen_run` / agent tools; invoked only by paired human
//!   UI / phone / authorized peer `/mesh/panel_stream` handlers.
//! - Exclusive single-controller lease per `(thread_id, tab_id)` tied to `viewer_conn_id`.
//! - Disconnect, phone revocation, `PhoneGate::close_all()`, peer role loss, tab close, or
//!   indeterminate desktop ownership synchronously drops the lease and releases all held keys and
//!   mouse buttons (`ScreenTabRequest::HumanReleaseControl`).
//! - Blocks dangerous host/window/DevTools key chords before leaving the host.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use goat2_contracts::screen_relay::{
    ScreenRelayTabId, ScreenTabOutcome, ScreenTabRef, ScreenTabRefusalReason, ScreenTabRequest,
};
use goat2_contracts::{
    LiveViewControlState, LiveViewController, LiveViewInputAck, LiveViewInputEvent,
    LiveViewKeyAction, LiveViewMouseAction, LiveViewRemoteSession, LiveViewRemoteState,
    LiveViewRemoteViewer, PreviewFrameSurface, ThreadId,
};
use tokio::sync::watch;
use tokio::time::Instant;

use super::live_frames::BrowserLiveFramesHub;
use super::relay::TabSend;

const CONTROL_OP_DEADLINE: Duration = Duration::from_secs(3);

mod navigate;
pub(crate) use self::navigate::LiveNavigateTabRequest;
pub use self::navigate::validate_live_navigation_url;

/// Callback fired when an active takeover lease is revoked externally (e.g., tab closed or
/// indeterminate desktop ownership).
pub type ControlRevokedCallback = Arc<dyn Fn(LiveViewControlState) + Send + Sync>;

/// Combined connection-level and per-thread liveness fence checked under `leases.lock()` before
/// reserving and before committing a browser takeover lease.
#[derive(Clone)]
pub struct ControlAlive {
    conn: Arc<AtomicBool>,
    thread: Option<Arc<AtomicBool>>,
}

impl ControlAlive {
    pub fn with_thread(conn: Arc<AtomicBool>, thread: Arc<AtomicBool>) -> Self {
        Self {
            conn,
            thread: Some(thread),
        }
    }

    pub fn is_alive(&self) -> bool {
        self.conn.load(Ordering::SeqCst)
            && self
                .thread
                .as_ref()
                .is_none_or(|t| t.load(Ordering::SeqCst))
    }
}

impl From<Arc<AtomicBool>> for ControlAlive {
    fn from(conn: Arc<AtomicBool>) -> Self {
        Self { conn, thread: None }
    }
}

/// Error returned by live-view control and input operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveViewControlError {
    pub code: &'static str,
    pub message: String,
}

impl LiveViewControlError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Rejects dangerous host/window/DevTools shortcuts before sending anything to the browser tab.
/// Checks `key`, `code`, and `key_code` so macOS Alt-composed glyphs (e.g. Cmd+Opt+I -> "ˆ") and
/// crafted `Unidentified` payloads cannot bypass the guard.
/// Modifier bits match GOAT 1 `serverBrowserStream.ts:206-209`: Alt=1, Ctrl=2, Meta=4, Shift=8.
pub fn is_forbidden_live_key(key: &str, code: &str, key_code: Option<u32>, modifiers: u8) -> bool {
    let lower = key.to_ascii_lowercase();
    let norm_code = code.to_ascii_lowercase();
    if lower == "f12" || norm_code == "f12" || key_code == Some(123) {
        return true;
    }
    let alt = (modifiers & 1) != 0;
    let ctrl = (modifiers & 2) != 0;
    let meta = (modifiers & 4) != 0;
    let shift = (modifiers & 8) != 0;
    if alt && (lower == "f4" || norm_code == "f4" || key_code == Some(115)) {
        return true;
    }
    if meta
        && (matches!(lower.as_str(), "q" | "w" | "n" | "h" | "m" | ",")
            || matches!(
                norm_code.as_str(),
                "keyq" | "keyw" | "keyn" | "keyh" | "keym" | "comma"
            )
            || matches!(key_code, Some(81 | 87 | 78 | 72 | 77 | 188)))
    {
        return true;
    }
    if (meta || ctrl)
        && (shift || alt)
        && (matches!(lower.as_str(), "i" | "j" | "c")
            || matches!(norm_code.as_str(), "keyi" | "keyj" | "keyc")
            || matches!(key_code, Some(73 | 74 | 67)))
    {
        return true;
    }
    false
}

struct ControlLease {
    owner_conn_id: u64,
    lease_id: u64,
    thread_id: ThreadId,
    tab_ref: ScreenTabRef,
    ready: bool,
    viewport: (Option<u32>, Option<u32>),
    on_revoked: Option<ControlRevokedCallback>,
    /// Set when a phone or another machine took this lease (not the person at this machine).
    remote: Option<LiveViewRemoteViewer>,
}

type TabControlKey = (String, String);
type TabOpLockMap = HashMap<TabControlKey, Weak<tokio::sync::Mutex<()>>>;
type PendingReleasesMap = HashMap<TabControlKey, Vec<(ThreadId, ScreenTabRef)>>;

/// Exclusive per-tab paired-person takeover lease registry embedded in [BrowserLiveFramesHub].
pub(crate) struct LiveControlTable {
    next_conn_id: AtomicU64,
    next_lease_id: AtomicU64,
    leases: Mutex<HashMap<TabControlKey, ControlLease>>,
    /// Per-tab async serialization lock ordering take/input/release strictly FIFO on each tab.
    /// Stores `Weak` handles so closed/idle tabs are pruned automatically once in-flight ops drop.
    tab_op_locks: Arc<Mutex<TabOpLockMap>>,
    /// Pending `HumanReleaseControl` dispatches queued by synchronous revocation/disconnect paths,
    /// drained under `tab_op_lock` BEFORE any subsequent `HumanTakeControl` on the same tab.
    pending_releases: Mutex<PendingReleasesMap>,
    /// The person at this machine paused remote viewers' control (`live_view_remote_guard`).
    /// Written only while `leases` is held; cleared when no remote lease is left.
    remote_paused: AtomicBool,
    /// The pause is in force: every remote operation that passed its check before the pause has
    /// finished. Only then is `paused` published, so the person never sees "paused" while one
    /// is still landing. Written only while `leases` is held.
    remote_pause_confirmed: AtomicBool,
    /// Bumped by every pause, resume and clear, so a pause confirms only if nothing changed it
    /// while it waited. Written only while `leases` is held.
    remote_pause_epoch: AtomicU64,
    /// Remote viewers' sessions and the pause flag, republished under `leases` on every change.
    remote_state: watch::Sender<LiveViewRemoteState>,
    /// Remote takeovers, inputs and navigations hold this shared while they check the pause flag and
    /// dispatch; Pause sets the flag, then waits for it exclusively, so it returns only after every
    /// remote operation already past the check has finished (later ones see the flag and stop).
    remote_gate: tokio::sync::RwLock<()>,
}

impl Default for LiveControlTable {
    fn default() -> Self {
        Self {
            // Start at 1 << 48 to stay disjoint from local UI connection IDs if ever compared.
            next_conn_id: AtomicU64::new(1 << 48),
            next_lease_id: AtomicU64::new(1),
            leases: Mutex::new(HashMap::new()),
            tab_op_locks: Arc::new(Mutex::new(HashMap::new())),
            pending_releases: Mutex::new(HashMap::new()),
            remote_paused: AtomicBool::new(false),
            remote_pause_confirmed: AtomicBool::new(false),
            remote_pause_epoch: AtomicU64::new(0),
            remote_state: watch::channel(LiveViewRemoteState::default()).0,
            remote_gate: tokio::sync::RwLock::new(()),
        }
    }
}

fn prune_dead_tab_op_locks(locks: &Mutex<TabOpLockMap>) {
    let mut map = locks.lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, weak| weak.strong_count() > 0);
    if map.is_empty() && map.capacity() > 64 {
        map.shrink_to_fit();
    }
}

/// Drops dead `Weak` entries from `tab_op_locks` after the operation's `OwnedMutexGuard` is dropped
/// (declared before `_tab_guard` so Rust reverse drop order releases the `Arc` first).
struct PruneTabOpLocksOnDrop<'a>(&'a Mutex<TabOpLockMap>);

impl Drop for PruneTabOpLocksOnDrop<'_> {
    fn drop(&mut self) {
        prune_dead_tab_op_locks(self.0);
    }
}

fn parse_viewport_dims(val: Option<&serde_json::Value>) -> (Option<u32>, Option<u32>) {
    let Some(obj) = val.and_then(|v| v.as_object()) else {
        return (None, None);
    };
    let vw = obj
        .get("viewportWidth")
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&w| (1..=16_384).contains(&w));
    let vh = obj
        .get("viewportHeight")
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&h| (1..=16_384).contains(&h));
    (vw, vh)
}

/// Input that only lets go of something already held (a mouse button or key coming up). Allowed
/// while remote control is paused so a viewer's held button or key never stays stuck down.
fn is_release_only_input(event: &LiveViewInputEvent) -> bool {
    matches!(
        event,
        LiveViewInputEvent::Mouse {
            action: LiveViewMouseAction::Up,
            ..
        } | LiveViewInputEvent::Key {
            action: LiveViewKeyAction::Up,
            ..
        }
    )
}

fn paused_error() -> LiveViewControlError {
    LiveViewControlError::new(
        "live_view_paused",
        "The person at this machine paused remote control.",
    )
}

impl LiveControlTable {
    pub(crate) fn alloc_conn_id(&self) -> u64 {
        self.next_conn_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Remote viewers' sessions and the pause flag right now.
    pub(crate) fn remote_state(&self) -> LiveViewRemoteState {
        self.remote_state.borrow().clone()
    }

    /// Follows [Self::remote_state]; each change is published once.
    pub(crate) fn subscribe_remote(&self) -> watch::Receiver<LiveViewRemoteState> {
        self.remote_state.subscribe()
    }

    /// Whether remote viewers' input and takeovers are refused right now.
    pub(crate) fn remote_paused(&self) -> bool {
        self.remote_paused.load(Ordering::SeqCst)
    }

    /// Pauses or resumes remote viewers' control. Pausing with no remote lease changes nothing. A
    /// pause returns once every remote take, input or navigation that passed the check before it has
    /// finished, so nothing a remote viewer sent lands after the person saw "paused".
    pub(crate) async fn set_remote_paused(&self, paused: bool) -> LiveViewRemoteState {
        let epoch = {
            let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let epoch = self.remote_pause_epoch.fetch_add(1, Ordering::SeqCst) + 1;
            if paused {
                // Refuse new remote operations now; announce the pause once it is in force.
                self.remote_paused.store(true, Ordering::SeqCst);
            } else {
                self.clear_remote_pause_locked();
            }
            self.publish_remote_locked(&leases);
            epoch
        };
        if paused {
            drop(self.remote_gate.write().await);
            let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            if self.remote_paused.load(Ordering::SeqCst)
                && self.remote_pause_epoch.load(Ordering::SeqCst) == epoch
            {
                self.remote_pause_confirmed.store(true, Ordering::SeqCst);
                self.publish_remote_locked(&leases);
            }
        }
        self.remote_state()
    }

    /// Ends any pause (resume, cut, or no remote lease left). Call with `leases` held.
    fn clear_remote_pause_locked(&self) {
        self.remote_paused.store(false, Ordering::SeqCst);
        self.remote_pause_confirmed.store(false, Ordering::SeqCst);
        self.remote_pause_epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// Held by a remote viewer's take, input or navigation from its pause check to the end of its
    /// dispatch; None for the person at this machine.
    pub(crate) async fn remote_gate(
        &self,
        remote: bool,
    ) -> Option<tokio::sync::RwLockReadGuard<'_, ()>> {
        if remote {
            Some(self.remote_gate.read().await)
        } else {
            None
        }
    }

    /// Ends every remote viewer's control lease (phones and other machines), releasing held input
    /// and telling each viewer through its revocation callback. The person here keeps theirs.
    pub(crate) fn cut_remote(&self, hub: Arc<BrowserLiveFramesHub>) -> LiveViewRemoteState {
        let mut release_keys: Vec<(String, String)> = Vec::new();
        let (removed, state) = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let mut pending = self
                .pending_releases
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let keys: Vec<(String, String)> = leases
                .iter()
                .filter(|(_, lease)| lease.remote.is_some())
                .map(|(k, _)| k.clone())
                .collect();
            let mut out = Vec::with_capacity(keys.len());
            for key in keys {
                if let Some(lease) = leases.remove(&key) {
                    if lease.ready {
                        pending
                            .entry(key.clone())
                            .or_default()
                            .push((lease.thread_id.clone(), lease.tab_ref.clone()));
                        release_keys.push(key);
                    }
                    out.push(lease);
                }
            }
            self.clear_remote_pause_locked();
            let state = self.publish_remote_locked(&leases);
            (out, state)
        };
        self.notify_revoked_leases(&hub, removed);
        self.spawn_pending_release_drain(hub, release_keys);
        self.prune_tab_op_locks();
        state
    }

    /// Republishes remote sessions from `leases` (held by the caller) and returns the new state.
    fn publish_remote_locked(
        &self,
        leases: &HashMap<TabControlKey, ControlLease>,
    ) -> LiveViewRemoteState {
        let mut sessions: Vec<LiveViewRemoteSession> = leases
            .values()
            .filter(|lease| lease.ready)
            .filter_map(|lease| {
                Some(LiveViewRemoteSession {
                    thread_id: lease.thread_id.clone(),
                    surface: PreviewFrameSurface::Browser,
                    tab_id: ScreenRelayTabId::new(lease.tab_ref.tab_id.as_str()),
                    viewer: lease.remote?,
                })
            })
            .collect();
        sessions.sort_by(|a, b| {
            (a.thread_id.as_str(), a.tab_id.as_ref().map(|t| t.as_str()))
                .cmp(&(b.thread_id.as_str(), b.tab_id.as_ref().map(|t| t.as_str())))
        });
        // A pending remote takeover keeps the pause: it is refused when it completes.
        if !leases.values().any(|lease| lease.remote.is_some())
            && self.remote_paused.load(Ordering::SeqCst)
        {
            self.clear_remote_pause_locked();
        }
        let next = LiveViewRemoteState {
            sessions,
            paused: self.remote_paused.load(Ordering::SeqCst)
                && self.remote_pause_confirmed.load(Ordering::SeqCst),
        };
        self.remote_state.send_if_modified(|current| {
            if *current == next {
                false
            } else {
                *current = next.clone();
                true
            }
        });
        next
    }

    pub(crate) fn has_leases(&self) -> bool {
        !self
            .leases
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    fn tab_op_lock(&self, key: &(String, String)) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.tab_op_locks.lock().unwrap_or_else(|e| e.into_inner());
        locks.retain(|_, weak| weak.strong_count() > 0);
        if let Some(existing) = locks.get(key).and_then(Weak::upgrade) {
            return existing;
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(key.clone(), Arc::downgrade(&lock));
        lock
    }

    fn prune_tab_op_locks(&self) {
        prune_dead_tab_op_locks(&self.tab_op_locks);
    }

    async fn drain_pending_releases_locked(
        &self,
        hub: &BrowserLiveFramesHub,
        key: &(String, String),
    ) {
        let queued = self
            .pending_releases
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key)
            .unwrap_or_default();
        for (thread_id, tab_ref) in queued {
            let _ = hub
                .port()
                .send_live_frame(
                    &thread_id,
                    ScreenTabRequest::HumanReleaseControl { tab_ref },
                    Instant::now() + CONTROL_OP_DEADLINE,
                )
                .await;
        }
    }

    fn spawn_pending_release_drain(
        &self,
        hub: Arc<BrowserLiveFramesHub>,
        keys: Vec<(String, String)>,
    ) {
        if keys.is_empty() {
            return;
        }
        let tab_op_locks = Arc::clone(&self.tab_op_locks);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                for key in keys {
                    {
                        let _prune = PruneTabOpLocksOnDrop(&tab_op_locks);
                        let lock = hub.control_tab_lock(&key);
                        let _guard = lock.lock_owned().await;
                        hub.drain_pending_control_releases(&key).await;
                    }
                }
            });
        }
    }

    pub(crate) fn tab_op_lock_pub(&self, key: &(String, String)) -> Arc<tokio::sync::Mutex<()>> {
        self.tab_op_lock(key)
    }

    pub(crate) async fn drain_pending_releases_pub(
        &self,
        hub: &BrowserLiveFramesHub,
        key: &(String, String),
    ) {
        self.drain_pending_releases_locked(hub, key).await;
    }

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

    pub(crate) async fn release_control(
        &self,
        hub: &BrowserLiveFramesHub,
        conn_id: u64,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        let mut keys: Vec<(String, String)> = {
            let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            leases
                .iter()
                .filter(|((tid, tb), lease)| {
                    lease.owner_conn_id == conn_id
                        && tid == thread_id.as_str()
                        && tab_id.is_none_or(|wanted| wanted == tb)
                })
                .map(|(k, _)| k.clone())
                .collect()
        };
        keys.sort();

        let gen_next = self.next_lease_id.fetch_add(1, Ordering::AcqRel);
        if keys.is_empty() {
            let other_viewer = {
                let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
                leases.iter().any(|((tid, tb), lease)| {
                    lease.owner_conn_id != conn_id
                        && tid == thread_id.as_str()
                        && tab_id.is_none_or(|wanted| wanted == tb)
                })
            };
            return Ok(LiveViewControlState {
                thread_id: thread_id.clone(),
                surface: PreviewFrameSurface::Browser,
                tab_id: tab_id.and_then(ScreenRelayTabId::new),
                controller: if other_viewer {
                    LiveViewController::AnotherViewer
                } else {
                    LiveViewController::None
                },
                can_operate: true,
                generation: gen_next,
                viewport_width: None,
                viewport_height: None,
            });
        }

        let mut last_tab_id = tab_id.and_then(ScreenRelayTabId::new);
        let mut last_vp = (None, None);
        let mut released_any = false;
        for key in keys {
            let _prune = PruneTabOpLocksOnDrop(&self.tab_op_locks);
            let lock = self.tab_op_lock(&key);
            let _tab_guard = lock.lock_owned().await;
            let lease = {
                let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
                if leases.get(&key).is_some_and(|l| l.owner_conn_id == conn_id) {
                    let removed = leases.remove(&key);
                    self.publish_remote_locked(&leases);
                    removed
                } else {
                    None
                }
            };
            let Some(lease) = lease else {
                continue;
            };
            released_any = true;
            hub.set_human_takeover(&lease.thread_id, Some(lease.tab_ref.tab_id.as_str()), false);
            last_tab_id = ScreenRelayTabId::new(lease.tab_ref.tab_id.as_str());
            let sent = hub
                .port()
                .send_live_frame(
                    &lease.thread_id,
                    ScreenTabRequest::HumanReleaseControl {
                        tab_ref: lease.tab_ref,
                    },
                    Instant::now() + CONTROL_OP_DEADLINE,
                )
                .await;
            if let TabSend::Answered(ScreenTabOutcome::Ok { value, .. }) = sent {
                last_vp = parse_viewport_dims(value.as_ref().map(|v| v.as_value()));
            }
        }
        hub.notify_worker();

        Ok(LiveViewControlState {
            thread_id: thread_id.clone(),
            surface: PreviewFrameSurface::Browser,
            tab_id: last_tab_id,
            controller: if released_any {
                LiveViewController::Agent
            } else {
                LiveViewController::None
            },
            can_operate: true,
            generation: gen_next,
            viewport_width: last_vp.0,
            viewport_height: last_vp.1,
        })
    }

    /// Synchronously clears matching leases held by `conn_id` for `thread_id` (and optional
    /// `tab_id`) and spawns serialized `HumanReleaseControl` cleanup under `tab_op_lock`.
    /// Never blocks or fails under queue backpressure, so `Unsubscribe`, `sub_id` replacement,
    /// and explicit "Give back" releases cannot be dropped by a burst of queued inputs (Rules 4 & 5).
    pub(crate) fn release_thread_for_connection(
        &self,
        hub: Arc<BrowserLiveFramesHub>,
        conn_id: u64,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
    ) -> LiveViewControlState {
        let mut release_keys: Vec<(String, String)> = Vec::new();
        let (removed, other_viewer): (Vec<(String, ThreadId)>, bool) = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let mut pending = self
                .pending_releases
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut keys: Vec<(String, String)> = leases
                .iter()
                .filter(|((tid, tb), lease)| {
                    lease.owner_conn_id == conn_id
                        && tid == thread_id.as_str()
                        && tab_id.is_none_or(|wanted| wanted == tb)
                })
                .map(|(k, _)| k.clone())
                .collect();
            keys.sort();
            let mut out = Vec::with_capacity(keys.len());
            for key in keys {
                if let Some(lease) = leases.remove(&key) {
                    hub.set_human_takeover(
                        &lease.thread_id,
                        Some(lease.tab_ref.tab_id.as_str()),
                        false,
                    );
                    if lease.ready {
                        pending
                            .entry(key.clone())
                            .or_default()
                            .push((lease.thread_id.clone(), lease.tab_ref.clone()));
                        release_keys.push(key);
                    }
                    out.push((lease.tab_ref.tab_id.as_str().to_owned(), lease.thread_id));
                }
            }
            self.publish_remote_locked(&leases);
            let other = out.is_empty()
                && leases.iter().any(|((tid, tb), lease)| {
                    lease.owner_conn_id != conn_id
                        && tid == thread_id.as_str()
                        && tab_id.is_none_or(|wanted| wanted == tb)
                });
            (out, other)
        };
        let gen_next = self.next_lease_id.fetch_add(1, Ordering::AcqRel);
        let last_tab_id = removed
            .last()
            .and_then(|(tb, _)| ScreenRelayTabId::new(tb.as_str()))
            .or_else(|| tab_id.and_then(ScreenRelayTabId::new));
        let released_any = !removed.is_empty();
        if released_any {
            hub.notify_worker();
            self.spawn_pending_release_drain(hub, release_keys);
        }
        self.prune_tab_op_locks();
        LiveViewControlState {
            thread_id: thread_id.clone(),
            surface: PreviewFrameSurface::Browser,
            tab_id: last_tab_id,
            controller: if released_any {
                LiveViewController::Agent
            } else if other_viewer {
                LiveViewController::AnotherViewer
            } else {
                LiveViewController::None
            },
            can_operate: true,
            generation: gen_next,
            viewport_width: None,
            viewport_height: None,
        }
    }

    /// Synchronously clears every lease held by `conn_id` and queues serialized `HumanReleaseControl`
    /// cleanup so held keys/buttons never outlive a disconnected/revoked viewer and can never race
    /// ahead of or behind a subsequent viewer's takeover.
    pub(crate) fn release_all_for_connection(&self, hub: Arc<BrowserLiveFramesHub>, conn_id: u64) {
        let mut release_keys: Vec<(String, String)> = Vec::new();
        let removed: Vec<(String, ScreenTabRef, ThreadId)> = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let mut pending = self
                .pending_releases
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let keys: Vec<(String, String)> = leases
                .iter()
                .filter(|(_, lease)| lease.owner_conn_id == conn_id)
                .map(|(k, _)| k.clone())
                .collect();
            let mut out = Vec::with_capacity(keys.len());
            for key in keys {
                if let Some(lease) = leases.remove(&key) {
                    hub.set_human_takeover(
                        &lease.thread_id,
                        Some(lease.tab_ref.tab_id.as_str()),
                        false,
                    );
                    if lease.ready {
                        pending
                            .entry(key.clone())
                            .or_default()
                            .push((lease.thread_id.clone(), lease.tab_ref.clone()));
                        release_keys.push(key);
                    }
                    out.push((
                        lease.tab_ref.tab_id.as_str().to_owned(),
                        lease.tab_ref,
                        lease.thread_id,
                    ));
                }
            }
            self.publish_remote_locked(&leases);
            out
        };
        if removed.is_empty() {
            self.prune_tab_op_locks();
            return;
        }
        hub.notify_worker();
        self.spawn_pending_release_drain(hub, release_keys);
        self.prune_tab_op_locks();
    }

    /// Revokes any active lease matching `tab_ref` (thread key + tab id) after tab close or
    /// indeterminate owner transition and notifies the owning viewer synchronously.
    /// When `send_browser_release` is true (non-closed indeterminate transition), also dispatches
    /// serialized `HumanReleaseControl` cleanup so held keys/buttons cannot stay stuck.
    pub(crate) fn revoke_by_tab_ref(
        &self,
        hub: Arc<BrowserLiveFramesHub>,
        tab_ref: &ScreenTabRef,
        send_browser_release: bool,
    ) {
        let mut release_keys: Vec<(String, String)> = Vec::new();
        let removed: Vec<ControlLease> = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let mut pending = self
                .pending_releases
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let keys: Vec<(String, String)> = leases
                .iter()
                .filter(|(_, lease)| {
                    lease.tab_ref.thread_id == tab_ref.thread_id
                        && lease.tab_ref.tab_id == tab_ref.tab_id
                })
                .map(|(k, _)| k.clone())
                .collect();
            let mut out = Vec::with_capacity(keys.len());
            for key in keys {
                if let Some(lease) = leases.remove(&key) {
                    if send_browser_release && lease.ready {
                        pending
                            .entry(key.clone())
                            .or_default()
                            .push((lease.thread_id.clone(), lease.tab_ref.clone()));
                        release_keys.push(key);
                    }
                    out.push(lease);
                }
            }
            self.publish_remote_locked(&leases);
            out
        };
        self.notify_revoked_leases(&hub, removed);
        self.spawn_pending_release_drain(hub, release_keys);
        self.prune_tab_op_locks();
    }

    /// Revokes any active lease on `tab_ref` whose generation is older than the new tab generation
    /// (for example after Electron `guest_replaced` or local desktop human takeover).
    pub(crate) fn revoke_stale_generation(
        &self,
        hub: &BrowserLiveFramesHub,
        tab_ref: &ScreenTabRef,
    ) {
        let removed: Vec<ControlLease> = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<(String, String)> = leases
                .iter()
                .filter(|(_, lease)| {
                    lease.tab_ref.thread_id == tab_ref.thread_id
                        && lease.tab_ref.tab_id == tab_ref.tab_id
                        && lease.tab_ref.generation != tab_ref.generation
                })
                .map(|(k, _)| k.clone())
                .collect();
            let removed: Vec<ControlLease> =
                keys.into_iter().filter_map(|k| leases.remove(&k)).collect();
            self.publish_remote_locked(&leases);
            removed
        };
        self.notify_revoked_leases(hub, removed);
        self.prune_tab_op_locks();
    }

    /// Fail-closed revocation of every active lease after desktop owner broadcast lag, spawning
    /// serialized `HumanReleaseControl` cleanup so held keys/buttons and browser takeover clear.
    pub(crate) fn revoke_all(&self, hub: Arc<BrowserLiveFramesHub>) {
        let mut release_keys: Vec<(String, String)> = Vec::new();
        let removed: Vec<ControlLease> = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let mut pending = self
                .pending_releases
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut out = Vec::with_capacity(leases.len());
            for (key, lease) in leases.drain() {
                if lease.ready {
                    pending
                        .entry(key.clone())
                        .or_default()
                        .push((lease.thread_id.clone(), lease.tab_ref.clone()));
                    release_keys.push(key);
                }
                out.push(lease);
            }
            self.publish_remote_locked(&leases);
            out
        };
        self.notify_revoked_leases(&hub, removed);
        self.spawn_pending_release_drain(hub, release_keys);
        self.prune_tab_op_locks();
    }

    fn notify_revoked_leases(&self, hub: &BrowserLiveFramesHub, removed: Vec<ControlLease>) {
        if removed.is_empty() {
            return;
        }
        for lease in removed {
            hub.set_human_takeover(&lease.thread_id, Some(lease.tab_ref.tab_id.as_str()), false);
            let gen_next = self.next_lease_id.fetch_add(1, Ordering::AcqRel);
            if let Some(cb) = lease.on_revoked {
                cb(LiveViewControlState {
                    thread_id: lease.thread_id,
                    surface: PreviewFrameSurface::Browser,
                    tab_id: ScreenRelayTabId::new(lease.tab_ref.tab_id.as_str()),
                    controller: LiveViewController::None,
                    can_operate: false,
                    generation: gen_next,
                    viewport_width: None,
                    viewport_height: None,
                });
            }
        }
        hub.notify_worker();
    }

    pub(crate) async fn send_input(
        &self,
        hub: &BrowserLiveFramesHub,
        conn_id: u64,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
        event: LiveViewInputEvent,
    ) -> Result<LiveViewInputAck, LiveViewControlError> {
        if let LiveViewInputEvent::Key {
            ref key,
            ref code,
            key_code,
            modifiers,
            ..
        } = event
            && is_forbidden_live_key(key, code, key_code, modifiers)
        {
            return Err(LiveViewControlError::new(
                "invalid_request",
                "That shortcut is blocked in remote live view.",
            ));
        }

        let key = {
            let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(tid) = tab_id {
                let k = (thread_id.as_str().to_owned(), tid.to_owned());
                match leases.get(&k) {
                    Some(lease) if lease.owner_conn_id == conn_id && lease.ready => k,
                    _ => {
                        return Err(LiveViewControlError::new(
                            "not_in_control",
                            "Take control before sending live-view input.",
                        ));
                    }
                }
            } else {
                // Deterministic selection by highest lease_id when tab_id is omitted.
                leases
                    .iter()
                    .filter(|((th, _), l)| {
                        th == thread_id.as_str() && l.owner_conn_id == conn_id && l.ready
                    })
                    .max_by_key(|(_, l)| l.lease_id)
                    .map(|(k, _)| k.clone())
                    .ok_or_else(|| {
                        LiveViewControlError::new(
                            "not_in_control",
                            "Take control before sending live-view input.",
                        )
                    })?
            }
        };
        let remote = self
            .leases
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .is_some_and(|lease| lease.remote.is_some());
        let _gate = self.remote_gate(remote).await;

        // Serialize per-tab input strictly FIFO with take/release.
        let _prune = PruneTabOpLocksOnDrop(&self.tab_op_locks);
        let lock = self.tab_op_lock(&key);
        let _tab_guard = lock.lock_owned().await;

        let (tab_ref, lease_id) = {
            let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            match leases.get(&key) {
                Some(lease)
                    if lease.owner_conn_id == conn_id
                        && lease.ready
                        && lease.remote.is_some()
                        && self.remote_paused()
                        && !is_release_only_input(&event) =>
                {
                    return Err(paused_error());
                }
                Some(lease) if lease.owner_conn_id == conn_id && lease.ready => {
                    (lease.tab_ref.clone(), lease.lease_id)
                }
                _ => {
                    return Err(LiveViewControlError::new(
                        "not_in_control",
                        "Take control before sending live-view input.",
                    ));
                }
            }
        };

        let sent = hub
            .port()
            .send_live_frame(
                thread_id,
                ScreenTabRequest::HumanInput {
                    tab_ref: tab_ref.clone(),
                    event,
                },
                Instant::now() + CONTROL_OP_DEADLINE,
            )
            .await;

        match sent {
            TabSend::Answered(ScreenTabOutcome::Ok { value, .. }) => {
                let editable = value
                    .as_ref()
                    .and_then(|v| v.as_value().get("editable"))
                    .and_then(|v| v.as_bool());
                Ok(LiveViewInputAck { editable })
            }
            TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
                if matches!(
                    reason,
                    ScreenTabRefusalReason::TabClosed
                        | ScreenTabRefusalReason::StaleGeneration
                        | ScreenTabRefusalReason::NotOwner
                        | ScreenTabRefusalReason::NotInControl
                ) && let Some(removed) = self.remove_if_matching(&key, lease_id)
                {
                    hub.set_human_takeover(thread_id, Some(tab_ref.tab_id.as_str()), false);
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
                    if let Some(cb) = removed.on_revoked {
                        let gen_next = self.next_lease_id.fetch_add(1, Ordering::AcqRel);
                        cb(LiveViewControlState {
                            thread_id: thread_id.clone(),
                            surface: PreviewFrameSurface::Browser,
                            tab_id: ScreenRelayTabId::new(tab_ref.tab_id.as_str()),
                            controller: LiveViewController::None,
                            can_operate: false,
                            generation: gen_next,
                            viewport_width: None,
                            viewport_height: None,
                        });
                    }
                }
                let code = match reason {
                    ScreenTabRefusalReason::NotInControl => "not_in_control",
                    ScreenTabRefusalReason::ParamsNotAllowed => "invalid_request",
                    _ => "not_available",
                };
                Err(LiveViewControlError::new(
                    code,
                    format!("Live-view input refused ({reason:?})."),
                ))
            }
            _ => Err(LiveViewControlError::new(
                "not_available",
                "Browser tab did not respond to live-view input.",
            )),
        }
    }

    fn remove_if_matching(&self, key: &(String, String), lease_id: u64) -> Option<ControlLease> {
        let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        if leases.get(key).is_some_and(|l| l.lease_id == lease_id) {
            let removed = leases.remove(key);
            self.publish_remote_locked(&leases);
            removed
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests;
