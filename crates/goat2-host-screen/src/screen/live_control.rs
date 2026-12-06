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
    PreviewFrameSurface, ThreadId,
};
use tokio::time::Instant;

use super::live_frames::BrowserLiveFramesHub;
use super::relay::TabSend;

const CONTROL_OP_DEADLINE: Duration = Duration::from_secs(3);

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

impl LiveControlTable {
    pub(crate) fn alloc_conn_id(&self) -> u64 {
        self.next_conn_id.fetch_add(1, Ordering::Relaxed)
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
                },
            );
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
                let still_reserved = {
                    let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
                    if !alive.is_alive() {
                        if leases
                            .get(&key)
                            .is_some_and(|e| e.lease_id == lease_id && e.owner_conn_id == conn_id)
                        {
                            leases.remove(&key);
                        }
                        false
                    } else {
                        match leases.get_mut(&key) {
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
                        }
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
                    leases.remove(&key)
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
            keys.into_iter().filter_map(|k| leases.remove(&k)).collect()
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

        // Serialize per-tab input strictly FIFO with take/release.
        let _prune = PruneTabOpLocksOnDrop(&self.tab_op_locks);
        let lock = self.tab_op_lock(&key);
        let _tab_guard = lock.lock_owned().await;

        let (tab_ref, lease_id) = {
            let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            match leases.get(&key) {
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
            leases.remove(key)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::live_frames::BrowserLiveFramePort;
    use crate::screen::relay::TabOwner;
    use async_trait::async_trait;
    use goat2_contracts::screen_relay::ScreenRelayValue;
    use goat2_contracts::subscribe::BrowserTabOwner;
    use goat2_contracts::{LiveViewInputText, LiveViewKeyAction};
    use serde_json::json;
    use tokio::sync::Notify;

    struct ControlFakePort {
        sent_ops: Mutex<Vec<String>>,
        owners_tx: tokio::sync::broadcast::Sender<TabOwner>,
        block_take: Option<(Arc<Notify>, Arc<Notify>)>,
    }

    impl ControlFakePort {
        fn new(block_take: Option<(Arc<Notify>, Arc<Notify>)>) -> Arc<Self> {
            let (owners_tx, _) = tokio::sync::broadcast::channel(16);
            Arc::new(Self {
                sent_ops: Mutex::new(Vec::new()),
                owners_tx,
                block_take,
            })
        }
    }

    #[async_trait]
    impl BrowserLiveFramePort for ControlFakePort {
        fn enabled(&self) -> bool {
            true
        }

        fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
            Some(format!("env:{}", thread_id.as_str()))
        }

        fn resolve_live_tab(
            &self,
            thread_id: &ThreadId,
            tab_id: Option<&str>,
        ) -> Option<ScreenTabRef> {
            Some(ScreenTabRef {
                thread_id: ThreadId::new(format!("env:{}", thread_id.as_str())),
                tab_id: ScreenRelayTabId::new(tab_id.unwrap_or("tab-1"))?,
                generation: 1,
            })
        }

        fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {}

        async fn send_live_frame(
            &self,
            _thread_id: &ThreadId,
            request: ScreenTabRequest,
            _deadline: Instant,
        ) -> TabSend {
            match request {
                ScreenTabRequest::HumanTakeControl { .. } => {
                    self.sent_ops.lock().unwrap().push("take".into());
                    if let Some((started, release)) = &self.block_take {
                        started.notify_waiters();
                        release.notified().await;
                    }
                    TabSend::Answered(ScreenTabOutcome::Ok {
                        tab_ref: None,
                        value: ScreenRelayValue::new(json!({
                            "viewportWidth": 1280,
                            "viewportHeight": 800
                        })),
                        receipt: None,
                        truncated: false,
                    })
                }
                ScreenTabRequest::HumanReleaseControl { .. } => {
                    self.sent_ops.lock().unwrap().push("release".into());
                    TabSend::Answered(ScreenTabOutcome::Ok {
                        tab_ref: None,
                        value: ScreenRelayValue::new(json!({})),
                        receipt: None,
                        truncated: false,
                    })
                }
                ScreenTabRequest::HumanInput { event, .. } => {
                    self.sent_ops
                        .lock()
                        .unwrap()
                        .push(format!("input:{event:?}"));
                    let val = match event {
                        LiveViewInputEvent::Probe { .. } => json!({ "editable": true }),
                        _ => json!({}),
                    };
                    TabSend::Answered(ScreenTabOutcome::Ok {
                        tab_ref: None,
                        value: ScreenRelayValue::new(val),
                        receipt: None,
                        truncated: false,
                    })
                }
                _ => TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::CaptureTimeout,
                    receipt: None,
                }),
            }
        }

        fn subscribe_desktop_owners(&self) -> Option<tokio::sync::broadcast::Receiver<TabOwner>> {
            Some(self.owners_tx.subscribe())
        }
    }

    #[tokio::test]
    async fn exclusive_lease_blocks_other_viewers_and_enforces_shortcuts_and_disconnect_cleanup() {
        let port = ControlFakePort::new(None);
        let hub = BrowserLiveFramesHub::new(port.clone());
        let tid = ThreadId::new("t-1");
        let c1 = hub.alloc_control_conn_id();
        let c2 = hub.alloc_control_conn_id();

        // Input before take_control fails closed with not_in_control.
        let err = hub
            .send_input(
                c1,
                &tid,
                Some("tab-1"),
                LiveViewInputEvent::Text {
                    text: LiveViewInputText::new("hi").unwrap(),
                },
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "not_in_control");

        // Conn 1 takes control -> controller=You + viewport dims + is_human_takeover=true.
        let alive1 = Arc::new(AtomicBool::new(true));
        let alive2 = Arc::new(AtomicBool::new(true));
        let state1 = hub
            .take_control(c1, Arc::clone(&alive1), &tid, Some("tab-1"), None)
            .await
            .expect("take c1");
        assert_eq!(state1.controller, LiveViewController::You);
        assert_eq!(state1.viewport_width, Some(1280));
        assert_eq!(state1.viewport_height, Some(800));
        assert!(hub.is_human_takeover(&tid, "tab-1"));

        // Idempotent re-take by same connection preserves cached viewport dimensions (P2-3).
        let state1_again = hub
            .take_control(c1, Arc::clone(&alive1), &tid, Some("tab-1"), None)
            .await
            .expect("re-take c1");
        assert_eq!(state1_again.controller, LiveViewController::You);
        assert_eq!(state1_again.viewport_width, Some(1280));
        assert_eq!(state1_again.viewport_height, Some(800));

        // Conn 2 attempting take_control sees AnotherViewer and cannot inject input.
        let state2 = hub
            .take_control(c2, Arc::clone(&alive2), &tid, Some("tab-1"), None)
            .await
            .expect("take c2");
        assert_eq!(state2.controller, LiveViewController::AnotherViewer);
        // Non-owner release reports AnotherViewer (P3-2) and does not release conn 1.
        let non_owner_rel = hub
            .release_control(c2, &tid, Some("tab-1"))
            .await
            .expect("release c2");
        assert_eq!(non_owner_rel.controller, LiveViewController::AnotherViewer);
        assert!(hub.is_human_takeover(&tid, "tab-1"));

        let err2 = hub
            .send_input(
                c2,
                &tid,
                Some("tab-1"),
                LiveViewInputEvent::Probe { x: 1, y: 2 },
            )
            .await
            .unwrap_err();
        assert_eq!(err2.code, "not_in_control");

        // Dangerous shortcuts blocked at host across key, code, and keyCode (P1-3).
        let before_ops = port.sent_ops.lock().unwrap().len();
        for (key, code, key_code, modifiers) in [
            ("q", "KeyQ", Some(81), 4),
            ("ˆ", "KeyI", Some(73), 5),
            ("∆", "KeyJ", Some(74), 5),
            ("Unidentified", "F12", Some(123), 0),
            ("Unidentified", "", Some(115), 1),
        ] {
            let bad_key = hub
                .send_input(
                    c1,
                    &tid,
                    Some("tab-1"),
                    LiveViewInputEvent::Key {
                        action: LiveViewKeyAction::Down,
                        key: key.into(),
                        code: code.into(),
                        key_code,
                        text: None,
                        modifiers,
                    },
                )
                .await
                .unwrap_err();
            assert_eq!(bad_key.code, "invalid_request");
        }
        assert_eq!(port.sent_ops.lock().unwrap().len(), before_ops);

        // Probe succeeds for owning conn 1 and returns editable=true.
        let ack = hub
            .send_input(
                c1,
                &tid,
                Some("tab-1"),
                LiveViewInputEvent::Probe { x: 50, y: 60 },
            )
            .await
            .expect("probe");
        assert_eq!(ack.editable, Some(true));

        // Disconnect cleanup clears human_takeover synchronously; immediate Viewer 2 takeover
        // runs Viewer 1's HumanReleaseControl strictly BEFORE Viewer 2's HumanTakeControl (P1-1).
        port.sent_ops.lock().unwrap().clear();
        hub.release_all_for_connection(c1);
        assert!(!hub.is_human_takeover(&tid, "tab-1"));
        let state2_take = hub
            .take_control(c2, Arc::clone(&alive2), &tid, Some("tab-1"), None)
            .await
            .expect("take c2 after c1 disconnect");
        assert_eq!(state2_take.controller, LiveViewController::You);
        assert!(hub.is_human_takeover(&tid, "tab-1"));
        let ops = port.sent_ops.lock().unwrap().clone();
        assert_eq!(
            ops,
            vec!["release".to_owned(), "take".to_owned()],
            "Viewer 1 release must execute strictly before Viewer 2 take (no inversion)"
        );

        // P0-4: Dead connection `alive=false` before reservation fails closed with zero browser calls.
        let c3 = hub.alloc_control_conn_id();
        let dead_alive = Arc::new(AtomicBool::new(false));
        let before_dead = port.sent_ops.lock().unwrap().len();
        let dead_err = hub
            .take_control(
                c3,
                dead_alive,
                &ThreadId::new("t-dead"),
                Some("tab-1"),
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(dead_err.code, "not_in_control");
        assert!(!hub.is_human_takeover(&ThreadId::new("t-dead"), "tab-1"));
        assert_eq!(port.sent_ops.lock().unwrap().len(), before_dead);
    }

    #[tokio::test]
    async fn disconnect_mid_takeover_fails_closed_and_releases_tab() {
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let port = ControlFakePort::new(Some((started.clone(), release.clone())));
        let hub = BrowserLiveFramesHub::new(port.clone());
        let tid = ThreadId::new("t-race");
        let c1 = hub.alloc_control_conn_id();
        let alive1 = Arc::new(AtomicBool::new(true));

        let started_wait = started.notified();
        tokio::pin!(started_wait);
        let hub_clone = Arc::clone(&hub);
        let tid_clone = tid.clone();
        let alive_clone = Arc::clone(&alive1);
        let take_task = tokio::spawn(async move {
            hub_clone
                .take_control(c1, alive_clone, &tid_clone, Some("tab-1"), None)
                .await
        });

        tokio::time::timeout(Duration::from_secs(2), started_wait)
            .await
            .expect("take did not enter flight");
        // Viewer disconnects WHILE HumanTakeControl is still in flight.
        alive1.store(false, Ordering::SeqCst);
        hub.release_all_for_connection(c1);
        release.notify_waiters();

        let outcome = take_task.await.expect("join");
        assert_eq!(outcome.unwrap_err().code, "not_in_control");
        assert!(!hub.is_human_takeover(&tid, "tab-1"));
        assert!(
            port.sent_ops
                .lock()
                .unwrap()
                .iter()
                .any(|op| op == "release")
        );
    }

    #[tokio::test]
    async fn desktop_tab_close_and_lag_revoke_active_leases_and_release_browser() {
        let port = ControlFakePort::new(None);
        let hub = BrowserLiveFramesHub::new(port.clone());
        let tid = ThreadId::new("t-close");
        let c1 = hub.alloc_control_conn_id();
        let alive1 = Arc::new(AtomicBool::new(true));

        let notified = Arc::new(Mutex::new(Vec::new()));
        let revoked_signal = Arc::new(Notify::new());
        let notified_cb = Arc::clone(&notified);
        let revoked_cb = Arc::clone(&revoked_signal);
        // Even WITHOUT an open preview subscription, take_control starts the owner watcher
        // synchronously so immediate tab close/guest-replace/lag events revoke the lease.
        let _ = hub
            .take_control(
                c1,
                Arc::clone(&alive1),
                &tid,
                Some("tab-1"),
                Some(Arc::new(move |state| {
                    notified_cb.lock().unwrap().push(state);
                    revoked_cb.notify_waiters();
                })),
            )
            .await
            .expect("take");
        assert!(hub.is_human_takeover(&tid, "tab-1"));

        let tab_ref = ScreenTabRef {
            thread_id: ThreadId::new("env:t-close"),
            tab_id: ScreenRelayTabId::new("tab-1").unwrap(),
            generation: 1,
        };
        let wait_revoked = revoked_signal.notified();
        tokio::pin!(wait_revoked);
        assert!(
            port.owners_tx
                .send(TabOwner::for_test(
                    tab_ref,
                    BrowserTabOwner::Indeterminate,
                    1,
                    true,
                ))
                .is_ok(),
            "owner watcher must be subscribed synchronously before take_control returns"
        );
        tokio::time::timeout(Duration::from_secs(2), wait_revoked)
            .await
            .expect("expected synchronous revocation callback on tab close");
        assert!(!hub.is_human_takeover(&tid, "tab-1"));
        {
            let events = notified.lock().unwrap();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].controller, LiveViewController::None);
            assert!(!events[0].can_operate);
        }

        // Also prove guest_replaced (generation bump while tab stays open) revokes the stale lease.
        let revoked_gen = Arc::new(Notify::new());
        let revoked_gen_cb = Arc::clone(&revoked_gen);
        let _ = hub
            .take_control(
                c1,
                Arc::clone(&alive1),
                &tid,
                Some("tab-1"),
                Some(Arc::new(move |_| {
                    revoked_gen_cb.notify_waiters();
                })),
            )
            .await
            .expect("re-take");
        assert!(hub.is_human_takeover(&tid, "tab-1"));
        let wait_gen = revoked_gen.notified();
        tokio::pin!(wait_gen);
        let _ = port.owners_tx.send(TabOwner::for_test(
            ScreenTabRef {
                thread_id: ThreadId::new("env:t-close"),
                tab_id: ScreenRelayTabId::new("tab-1").unwrap(),
                generation: 2,
            },
            BrowserTabOwner::Agent,
            2,
            false,
        ));
        tokio::time::timeout(Duration::from_secs(2), wait_gen)
            .await
            .expect("expected revocation on generation bump");
        assert!(!hub.is_human_takeover(&tid, "tab-1"));

        // P1-2: Broadcast lag revokes active leases AND dispatches HumanReleaseControl to browser.
        let revoked_lag = Arc::new(Notify::new());
        let revoked_lag_cb = Arc::clone(&revoked_lag);
        let _ = hub
            .take_control(
                c1,
                Arc::clone(&alive1),
                &tid,
                Some("tab-1"),
                Some(Arc::new(move |_| {
                    revoked_lag_cb.notify_waiters();
                })),
            )
            .await
            .expect("re-take for lag");
        port.sent_ops.lock().unwrap().clear();
        let wait_lag = revoked_lag.notified();
        tokio::pin!(wait_lag);
        // Overflow the 16-slot broadcast channel to trigger RecvError::Lagged.
        for seq in 10..40 {
            let _ = port.owners_tx.send(TabOwner::for_test(
                ScreenTabRef {
                    thread_id: ThreadId::new("env:other-thread"),
                    tab_id: ScreenRelayTabId::new("tab-other").unwrap(),
                    generation: 1,
                },
                BrowserTabOwner::Agent,
                seq,
                false,
            ));
        }
        tokio::time::timeout(Duration::from_secs(2), wait_lag)
            .await
            .expect("expected revocation on broadcast lag");
        assert!(!hub.is_human_takeover(&tid, "tab-1"));
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if port.sent_ops.lock().unwrap().iter().any(|op| op == "release") {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("broadcast lag revoke_all must dispatch HumanReleaseControl to release held browser input");
    }

    #[tokio::test]
    async fn synchronous_thread_release_scopes_to_thread_blocks_inputs_and_serializes_next_takeover()
     {
        let port = ControlFakePort::new(None);
        let hub = BrowserLiveFramesHub::new(port.clone());
        let t1 = ThreadId::new("t-rel-1");
        let t2 = ThreadId::new("t-rel-2");
        let c1 = hub.alloc_control_conn_id();
        let c2 = hub.alloc_control_conn_id();
        let conn_alive1 = Arc::new(AtomicBool::new(true));
        let conn_alive2 = Arc::new(AtomicBool::new(true));

        hub.take_control(c1, Arc::clone(&conn_alive1), &t1, Some("tab-1"), None)
            .await
            .expect("take t1");
        hub.take_control(c1, Arc::clone(&conn_alive1), &t2, Some("tab-1"), None)
            .await
            .expect("take t2");
        assert!(hub.is_human_takeover(&t1, "tab-1"));
        assert!(hub.is_human_takeover(&t2, "tab-1"));

        port.sent_ops.lock().unwrap().clear();
        let released = hub.release_thread_for_connection(c1, &t1, None);
        assert_eq!(released.controller, LiveViewController::Agent);
        assert!(!hub.is_human_takeover(&t1, "tab-1"));
        assert!(
            hub.is_human_takeover(&t2, "tab-1"),
            "other thread lease must remain intact"
        );

        // Any queued input for t1 immediately fails not_in_control with zero browser dispatch.
        let err = hub
            .send_input(
                c1,
                &t1,
                Some("tab-1"),
                LiveViewInputEvent::Probe { x: 10, y: 20 },
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "not_in_control");

        // Viewer 2 taking t1 runs Viewer 1's pending HumanReleaseControl strictly BEFORE Viewer 2's take.
        let state2 = hub
            .take_control(c2, Arc::clone(&conn_alive2), &t1, Some("tab-1"), None)
            .await
            .expect("take c2 after sync thread release");
        assert_eq!(state2.controller, LiveViewController::You);
        assert_eq!(
            *port.sent_ops.lock().unwrap(),
            vec!["release".to_owned(), "take".to_owned()]
        );

        // Per-thread ControlAlive=false cancels takeover fail-closed even while conn_alive is true.
        let t_alive = Arc::new(AtomicBool::new(false));
        let before = port.sent_ops.lock().unwrap().len();
        let cancelled = hub
            .take_control(
                c1,
                ControlAlive::with_thread(Arc::clone(&conn_alive1), t_alive),
                &ThreadId::new("t-cancelled"),
                Some("tab-1"),
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(cancelled.code, "not_in_control");
        assert_eq!(port.sent_ops.lock().unwrap().len(), before);
    }

    #[tokio::test]
    async fn tab_op_locks_prunes_closed_and_released_tabs_without_breaking_serialization() {
        let port = ControlFakePort::new(None);
        let hub = BrowserLiveFramesHub::new(port);
        let table = LiveControlTable::default();
        let conn = table.alloc_conn_id();
        let alive = ControlAlive::from(Arc::new(AtomicBool::new(true)));

        // While a tab lock is actively held, concurrent callers for the same tab get the same Arc.
        let key_active = ("t-active".to_owned(), "tab-active".to_owned());
        let l1 = table.tab_op_lock(&key_active);
        let l2 = table.tab_op_lock(&key_active);
        assert!(
            Arc::ptr_eq(&l1, &l2),
            "concurrent callers on same tab must share the exact same serialization mutex"
        );
        drop(l1);
        drop(l2);

        // Create and close/release 20 distinct tabs across threads.
        for i in 0..20 {
            let tid = ThreadId::new(format!("t-prune-{i}"));
            let tab = format!("tab-{i}");
            table
                .take_control(&hub, conn, alive.clone(), &tid, Some(&tab), None)
                .await
                .expect("take_control");
            if i % 2 == 0 {
                table
                    .release_control(&hub, conn, &tid, Some(&tab))
                    .await
                    .expect("release_control");
            } else {
                let tab_ref = ScreenTabRef {
                    thread_id: ThreadId::new(format!("env:t-prune-{i}")),
                    tab_id: ScreenRelayTabId::new(&tab).unwrap(),
                    generation: 1,
                };
                table.revoke_by_tab_ref(hub.clone(), &tab_ref, false);
            }
        }

        let remaining = table.tab_op_locks.lock().unwrap().len();
        assert_eq!(
            remaining, 0,
            "closed/released tabs must be pruned from tab_op_locks instead of leaking ({remaining} entries left)"
        );
    }
}
