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

#[cfg(test)]
use goat2_contracts::screen_relay::{ScreenRelayTabId, ScreenTabRefusalReason};
use goat2_contracts::screen_relay::{ScreenTabOutcome, ScreenTabRef, ScreenTabRequest};
use goat2_contracts::{LiveViewControlState, LiveViewRemoteState, LiveViewRemoteViewer, ThreadId};
#[cfg(test)]
use goat2_contracts::{LiveViewController, LiveViewInputEvent, LiveViewMouseAction};
use tokio::sync::watch;
use tokio::time::Instant;

use super::live_frames::BrowserLiveFramesHub;
use super::relay::TabSend;

const CONTROL_OP_DEADLINE: Duration = Duration::from_secs(3);

mod close;
mod guard;
mod input;
mod navigate;
mod remote;
mod revoke;
mod take;

pub use self::close::{LiveCloseTabRequest, LiveTabClose};
pub use self::guard::is_forbidden_live_key;
use self::guard::paused_error;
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
    /// Per-tab inactivity decay tasks for active live-view leases.
    decay_tasks: Mutex<HashMap<TabControlKey, tokio::task::AbortHandle>>,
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
            decay_tasks: Mutex::new(HashMap::new()),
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

    pub(crate) fn has_lease(&self, thread_id: &ThreadId, tab_id: &str) -> bool {
        let bare = crate::screen::supervisor::clean_tab_id(Some(tab_id))
            .unwrap_or_else(|| tab_id.to_owned());
        self.leases
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .any(|(tid, tb)| {
                tid == thread_id.as_str()
                    && (tb == tab_id
                        || crate::screen::supervisor::clean_tab_id(Some(tb.as_str())).as_deref()
                            == Some(bare.as_str()))
            })
    }

    pub(super) fn schedule_decay_check(
        &self,
        hub: &Arc<BrowserLiveFramesHub>,
        key: TabControlKey,
        thread_id: ThreadId,
        tab_id: String,
        expected_turn: u64,
        expected_deadline: u64,
    ) {
        self.cancel_decay_task(&key, hub);
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        hub.cobrowsing()
            .set_probed_decay_owned(&thread_id, &tab_id, true);
        let delay_ms = expected_deadline
            .saturating_sub(hub.cobrowsing().now_ms())
            .max(50);
        let weak = Arc::downgrade(hub);
        let key_clone = key.clone();
        let handle = runtime.spawn(async move {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            let Some(hub) = weak.upgrade() else {
                return;
            };
            // Probe for an unanswered JS dialog opened during the user's turn before allowing
            // inactivity auto-return: an open dialog extends to a 60s hold and never auto-returns.
            if let Some(tab_ref) = hub
                .port()
                .resolve_live_tab(&thread_id, Some(tab_id.as_str()))
            {
                // Use raw_snapshot (no tick) so the dialog probe ALWAYS runs before expiry.
                let snap_before = hub.cobrowsing().raw_snapshot(&thread_id, &tab_id);
                if snap_before.in_use {
                    let probe = ScreenTabRequest::Observe {
                        internal: Some(true),
                        tab_ref,
                        limits: None,
                        interactive_only: Some(true),
                        full_page: Some(false),
                        scope: None,
                        query: None,
                        compact: Some(true),
                    };
                    match hub
                        .port()
                        .send_live_frame(&thread_id, probe, Instant::now() + Duration::from_secs(2))
                        .await
                    {
                        TabSend::Answered(ScreenTabOutcome::Ok {
                            value: Some(val), ..
                        }) => {
                            let dialog_open =
                                val.as_value().get("dialog").is_some_and(|v| !v.is_null());
                            if dialog_open {
                                let out = hub.cobrowsing().record_human_input(
                                    &thread_id,
                                    &tab_id,
                                    crate::screen::cobrowsing::HumanInputEvent::UserDialogOpened,
                                );
                                if let Some(until) = out.decay_until_ms {
                                    hub.control_schedule_decay(
                                        key_clone, thread_id, tab_id, out.turn, until,
                                    );
                                }
                                return;
                            } else if snap_before.user_dialog_open {
                                let out = hub.cobrowsing().record_human_input(
                                    &thread_id,
                                    &tab_id,
                                    crate::screen::cobrowsing::HumanInputEvent::UserDialogClosed,
                                );
                                if let Some(until) = out.decay_until_ms {
                                    hub.control_schedule_decay(
                                        key_clone, thread_id, tab_id, out.turn, until,
                                    );
                                }
                                return;
                            }
                        }
                        _ if snap_before.user_dialog_open => {
                            let next_until = hub
                                .cobrowsing()
                                .now_ms()
                                .saturating_add(crate::screen::cobrowsing::DECAY_HOLD_MS);
                            hub.control_schedule_decay(
                                key_clone,
                                thread_id,
                                tab_id,
                                snap_before.turn,
                                next_until,
                            );
                            return;
                        }
                        _ => {}
                    }
                }
            }
            match hub.cobrowsing().try_expire_decay(
                &thread_id,
                &tab_id,
                expected_turn,
                expected_deadline,
            ) {
                crate::screen::cobrowsing::DecayExpiryOutcome::Expired => {
                    hub.yield_tab_control(&thread_id, &tab_id);
                }
                crate::screen::cobrowsing::DecayExpiryOutcome::Reschedule {
                    turn,
                    deadline_ms,
                    ..
                } => {
                    hub.control_schedule_decay(key_clone, thread_id, tab_id, turn, deadline_ms);
                }
                crate::screen::cobrowsing::DecayExpiryOutcome::NoOp => {}
            }
        });
        self.decay_tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, handle.abort_handle());
    }

    pub(super) fn cancel_decay_task(&self, key: &TabControlKey, hub: &BrowserLiveFramesHub) {
        if let Some(handle) = self
            .decay_tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key)
        {
            handle.abort();
        }
        hub.cobrowsing().set_probed_decay_owned(
            &ThreadId::new(key.0.as_str()),
            key.1.as_str(),
            false,
        );
    }

    fn remove_if_matching(
        &self,
        hub: &BrowserLiveFramesHub,
        key: &(String, String),
        lease_id: u64,
    ) -> Option<ControlLease> {
        let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        if leases.get(key).is_some_and(|l| l.lease_id == lease_id) {
            self.cancel_decay_task(key, hub);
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
