//! The host's terminals: open, list, attach, write, resize and close herdr-core terminals for threads.
//!
//! Ownership (owner rule 2026-11-29): GOAT lists, attaches, writes and closes only terminals labelled
//! `goat2.data=<this host's data dir>` and `goat2.thread=<thread id>`. A terminal without them (a
//! person's own `hc` terminals, GOAT v1's) or with another data dir is refused before anything is sent.
//! Operations name terminals by their core address (`t7`), which the core never reuses, so a check and
//! the operation after it always mean the same terminal. A terminal that loses GOAT's labels while
//! attached is detached at once: the host follows the core's label events.
//!
//! Performance: one core attach per terminal however many UI views watch it, one reader task per attach
//! and one event task per connection (no timers), output appended to one bounded buffer and fanned out
//! by a broadcast channel; a subscriber that falls behind re-reads from the buffer by position instead
//! of growing a queue. Credit goes back to the core only after output is in the buffer, so the core
//! bounds what is in flight.
//!
//! Memory (Perf-R2): a terminal nobody watches, or one that ended, compresses its buffer after a
//! while and decompresses it on the next output or read ([suspend]); no timer runs at rest.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::client::{HcClient, HcError, HcVersionStatus, WeakHcClient};
use super::frame;
use super::history::{
    BoundedHistory, DEFAULT_HISTORY_BYTE_LIMIT, DEFAULT_HISTORY_LINE_LIMIT, HistoryRead,
};
use super::lease::{
    LeaseClock, LeaseHolderChanged, PaneLeaseState, TypingLeaseSnapshot, default_lease_clock,
};
use super::osc7501::{EffectiveProgramState, ProgramStateStore};
use super::paths;

mod attach;
mod close;
mod connect;
mod hc_process;
mod io;
mod open;
mod sessions;
mod suspend;

pub use close::normalize_path_for_match;
#[cfg(test)]
pub use close::path_within;
use hc_process::{ADOPTION_RECHECK, HOLDER_RESTART_WINDOW};
use suspend::{SuspendPolicy, SuspendState};

pub const LABEL_THREAD: &str = "goat2.thread";
pub const LABEL_DATA: &str = "goat2.data";
pub const LABEL_ROLE: &str = "goat2.role";
/// Opener identity for an agent-opened terminal (`thread:<threadId>`): only that opener may
/// mutate the terminal via MCP; person-opened drawer and TUI terminals leave this label absent.
pub const LABEL_AGENT_OWNER: &str = "goat2.agent_owner";
const TUI_ROLE: &str = "tui";
/// A terminal UI's shown arguments after its program (JSON array of strings): the resume
/// subcommand or flag and the session id. The CLI's real arguments never reach hc.
const LABEL_TUI_ARGS: &str = "goat2.tui_args";

/// Return credit to the core once this much output is buffered.
const CREDIT_BATCH: usize = 64 << 10;
/// Scrollback lines the core paints first when the host attaches (the drawer's restored history).
const ATTACH_HISTORY_LINES: u64 = 5_000;
const LIVE_EVENTS: usize = 256;
/// Ended terminals whose last output stays readable.
const KEEP_ENDED: usize = 32;
/// Persisted non-secret metadata of terminals opened by this host, used to detect and clean up
/// orphaned sessions across restarts/crashes.
const SESSIONS_FILE: &str = "terminal-sessions.json";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedTerminal {
    address: String,
    thread_id: String,
    cwd: String,
}

#[derive(Debug, Clone)]
pub struct TerminalConfig {
    /// This host's data dir; its display form is the `goat2.data` label.
    pub data_dir: PathBuf,
    /// herdr-core's client socket.
    pub socket: PathBuf,
    /// The `hc` program that starts a stopped core; `None` = never start one.
    pub hc_program: Option<PathBuf>,
    pub history_lines: usize,
    pub history_bytes: usize,
}

impl TerminalConfig {
    /// herdr-core's rules for the socket, GOAT 2's for the program (bundled first, then PATH).
    pub fn from_env(data_dir: PathBuf) -> Self {
        #[cfg(windows)]
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
            .map_or_else(|| PathBuf::from(r"C:\"), PathBuf::from);
        #[cfg(not(windows))]
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map_or_else(|| PathBuf::from("/"), PathBuf::from);
        #[cfg(unix)]
        let uid = unsafe { libc::getuid() };
        #[cfg(not(unix))]
        let uid = 0;
        let exe = std::env::current_exe().ok();
        Self {
            data_dir,
            socket: paths::core_socket(&paths::ProcessEnv, &home, uid),
            hc_program: paths::hc_program(&paths::ProcessEnv, exe.as_deref()),
            history_lines: DEFAULT_HISTORY_LINE_LIMIT,
            history_bytes: DEFAULT_HISTORY_BYTE_LIMIT,
        }
    }
}

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum TerminalError {
    #[error("terminal {0} does not belong to this GOAT")]
    NotOwned(String),
    #[error("terminal {0} is not attached")]
    NotAttached(String),
    #[error("terminal {0} has ended")]
    Ended(String),
    #[error("{0:?} is not a terminal address (t7)")]
    BadAddress(String),
    /// The folder to open a terminal in cannot be used (v1's message).
    #[error("{0}")]
    Cwd(String),
    #[error("clientRequestId was already used with different arguments")]
    IdempotencyConflict,
    #[error("could not {0} the session's terminal hand-off")]
    Tui(&'static str),
    #[error("terminal {0} is a session's terminal hand-off; close it and open the session again")]
    NotRestartable(String),
    /// A restart closed the old terminal (ended and removed) and then could not start it again:
    /// retrying the restart cannot help (the old id is gone), so the person opens a new terminal.
    #[error("terminal {0} was closed, but it could not start again ({1}); open a new terminal")]
    RestartFailed(String, Box<TerminalError>),
    #[error(transparent)]
    Core(#[from] HcError),
    /// The Pool's main bot (GOAT2_POOL=1): the brain permit of the MCP call ran out before the
    /// effect (this machine paused or slept, or a wait outlasted it); nothing was done.
    #[error("not done: this machine's Pool brain permit ran out before the terminal operation")]
    BrainDeadline,
    /// An active collaborative typing lease is held on this terminal by another client (H-45).
    #[error("terminal {address} typing lease is held by {}", holder.as_deref().unwrap_or("another client"))]
    NotLeaseHolder {
        address: String,
        holder: Option<String>,
    },
}

/// Right before a terminal effect: the Pool brain deadline of the MCP call this task runs (none
/// for a person's operation) still holds.
fn brain_holds() -> Result<(), TerminalError> {
    if goat2_engine_api::brain_deadline::call_brain_deadline_passed() {
        return Err(TerminalError::BrainDeadline);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalInfo {
    /// herdr-core's address (`t7`), never reused by that core.
    pub address: String,
    pub thread_id: String,
    pub cwd: String,
    pub argv: Vec<String>,
    pub cols: u16,
    pub rows: u16,
    pub live: bool,
    pub title: String,
    /// Why the program ended or is pending (herdr-core `reason`), when it did.
    pub reason: Option<String>,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    /// Agent opener identity (`goat2.agent_owner` label) when opened via MCP; `None` for person
    /// drawer and TUI terminals.
    pub agent_owner: Option<String>,
    /// True when this terminal is a session TUI hand-off (`goat2.role=tui`).
    pub is_tui: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TerminalEvent {
    /// Output bytes at positions `start..end` of this attach's buffer, under cursor epoch `epoch`.
    Output {
        epoch: u64,
        start: u64,
        end: u64,
        data: Arc<Vec<u8>>,
    },
    /// The terminal's grid changed: output before `at` was written under the old grid.
    Resized(GridChange),
    /// The attach ended: the core's reason (`exited`, `killed`, ...), `core_disconnected`, or
    /// `not_owned` when the terminal lost GOAT's labels.
    Exited { reason: Value },
    /// After `Exited` with `signaled`: the core started the kept terminal's new shell; subscribe again.
    Restarted,
    /// The core finished the terminal (herdr-core `finished` event, also for a kept terminal whose
    /// new shell never came): its final reason.
    Finished { reason: Value },
    /// A person cleared the terminal: the buffer starts again at `at` (a new cursor epoch, position
    /// 0). Read again.
    Cleared { at: TerminalCursor },
    /// Collaborative typing lease holder changed (acquired, released, expired, or taken over).
    LeaseHolderChanged(LeaseHolderChanged),
    /// Effective program state changed (coalesced across OSC 7501, OSC 133;A, and native agent status).
    ProgramStateChanged {
        state: Option<EffectiveProgramState>,
    },
}

/// Where a reader is: positions count bytes of one attach's buffer, so they mean nothing in another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalCursor {
    pub epoch: u64,
    pub position: u64,
}

/// A grid of one attach: `seq` counts its changes (0 for the grid it attached with), `at` is the
/// buffer position where it took effect (for a snapshot: the end of the buffer then).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridChange {
    pub cols: u16,
    pub rows: u16,
    pub seq: u64,
    pub at: TerminalCursor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRead {
    /// The attach the positions belong to.
    pub epoch: u64,
    /// The cursor came from another attach (the host reattached after a disconnect or restart):
    /// drop what you show and draw `read` from scratch.
    pub reset: bool,
    pub read: HistoryRead,
}

pub struct Subscription {
    pub read: TerminalRead,
    /// Set when the attach already ended; the buffer stays readable.
    pub exited: Option<Value>,
    /// Live events after `read`. On `Lagged`, continue with [`TerminalService::read`] from your cursor.
    pub events: broadcast::Receiver<TerminalEvent>,
    /// The terminal's grid when `events` started (`at`: the end of the buffer then); later changes
    /// arrive as [`TerminalEvent::Resized`] with a higher `seq`.
    pub grid: GridChange,
    /// Snapshot of the pane's active typing lease when `events` started (no `lease_token`).
    pub lease: TypingLeaseSnapshot,
    /// Effective program state when `events` started (native agent status or OSC 7501).
    pub program_state: Option<EffectiveProgramState>,
    /// The attach itself: read its buffer by position even after it left the registry (revoked,
    /// replaced by a newer attach), so a stream never mixes two attaches.
    pub attach: AttachHandle,
}

/// One attach, held by a stream. Each subscription's handle (and its clones) counts as one viewer
/// while it lives; when the last one goes, an unwatched terminal starts its idle time ([suspend]).
#[derive(Clone)]
pub struct AttachHandle(Arc<Viewer>);

/// One live subscription of an attach.
struct Viewer(Arc<Attached>);

impl Viewer {
    /// Counts a viewer; the caller holds the state lock.
    fn new(attached: Arc<Attached>, state: &mut AttachedState) -> Self {
        state.suspend.viewers += 1;
        Self(attached)
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.suspend.viewers = state.suspend.viewers.saturating_sub(1);
        if state.suspend.viewers == 0 {
            self.0.touch_and_arm(&mut state);
        }
    }
}

impl AttachHandle {
    /// Which attach this is (a kept terminal's new shell is a new attach). Cursors take the epoch of
    /// each read instead: a clear starts a new one within the same attach.
    pub fn id(&self) -> u64 {
        self.0.0.id
    }

    /// This attach's buffer from `from` (its retained start when `None` or of another epoch: a reset).
    pub fn read(&self, from: Option<TerminalCursor>, max_bytes: usize) -> TerminalRead {
        self.0.0.read(from, max_bytes)
    }

    pub fn exited(&self) -> Option<Value> {
        self.0.0.exited()
    }

    /// The core reported this terminal's new shell (also when that came before this attach ended).
    pub fn restart_seen(&self) -> bool {
        self.0.0.restart_seen.load(Ordering::Acquire)
    }

    /// [`Self::restart_seen`], cleared: each `restarted` from the core is acted on once.
    pub fn take_restart_seen(&self) -> bool {
        self.0.0.restart_seen.swap(false, Ordering::AcqRel)
    }

    /// The terminal's grid as the core last applied it, `at` the end of the buffer now (after a
    /// lagged subscription missed a [`TerminalEvent::Resized`]).
    pub fn grid(&self) -> GridChange {
        self.0
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .grid_now()
    }

    /// Current typing lease snapshot (for recovery after a lagged subscription).
    pub fn lease(&self) -> TypingLeaseSnapshot {
        let now_ms = self.0.0.lease_clock.now_ms();
        self.0
            .0
            .control
            .lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot(now_ms)
    }

    /// Current effective program state (for recovery after a lagged subscription).
    pub fn program_state(&self) -> Option<EffectiveProgramState> {
        self.0
            .0
            .control
            .program_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .effective_status()
    }
}

struct AttachedState {
    history: BoundedHistory,
    /// The epoch of cursors into `history`: the attach's id at first, a new one after each clear.
    epoch: u64,
    exited: Option<Value>,
    /// The grid the core has: the last resize written to it, or the one it told us another client set.
    /// Changed only together with its [`TerminalEvent::Resized`], under this lock.
    size: (u16, u16),
    /// How often `size` changed in this attach ([`GridChange::seq`]).
    size_seq: u64,
    /// Resize writes still queued, in the writer's order (registered and enqueued under
    /// `Attached::resize_order`): id, grid, and whether nothing can drop it unwritten (no guard).
    /// Each entry leaves when its frame is written or dropped ([`QueuedResize`]).
    queued: std::collections::VecDeque<(u64, (u16, u16), bool)>,
    next_queued: u64,
    /// Viewers and the idle timer ([suspend]).
    suspend: SuspendState,
}

impl AttachedState {
    /// The core has this grid now: tells every subscription once, under the state lock, so a
    /// [`Subscription::grid`] and the events after it never disagree. Output already buffered was
    /// written under the old grid; the event says where the new one starts.
    fn applied(&mut self, events: &broadcast::Sender<TerminalEvent>, (cols, rows): (u16, u16)) {
        if self.size != (cols, rows) {
            self.size = (cols, rows);
            self.size_seq += 1;
            let _ = events.send(TerminalEvent::Resized(self.grid_now()));
        }
    }

    fn grid_now(&self) -> GridChange {
        GridChange {
            cols: self.size.0,
            rows: self.size.1,
            seq: self.size_seq,
            at: TerminalCursor {
                epoch: self.epoch,
                position: self.history.position(),
            },
        }
    }

    /// Whether a resize to this grid has nothing to do: nothing is queued and the core has it, or
    /// the newest write still queued is this grid and nothing can drop it (the writer keeps order,
    /// so the core ends there). A guarded write may be dropped without a word, so it never settles
    /// a later request.
    fn settled_at(&self, grid: (u16, u16)) -> bool {
        match self.queued.back() {
            None => self.size == grid,
            Some(&(_, last, sure)) => sure && last == grid,
        }
    }

    /// Registers a resize write as queued; its [`QueuedResize`] removes it again.
    fn queue_resize(&mut self, grid: (u16, u16), sure: bool) -> u64 {
        self.next_queued += 1;
        self.queued.push_back((self.next_queued, grid, sure));
        self.next_queued
    }

    fn unqueue_resize(&mut self, id: u64) {
        self.queued.retain(|&(queued, ..)| queued != id);
    }
}

/// Writes a resize to the core unless it has nothing to do ([`AttachedState::settled_at`]). The
/// grid counts as changed (and every viewer hears of it) once the frame is written. Registration
/// and enqueue happen under `resize_order`, so the queued list keeps the writer's order; the
/// entry leaves however the frame ends (written, refused by a guard or deadline, dropped with a
/// closed connection, or this future cancelled while waiting for room).
async fn queue_resize_frame(
    attached: Arc<Attached>,
    (cols, rows): (u16, u16),
    allow: Option<super::client::FrameGuard>,
) -> Result<(), TerminalError> {
    let _order = attached.resize_order.lock().await;
    // Inside a gated call the client adds a deadline guard, so even an unguarded write may drop.
    let sure = allow.is_none() && goat2_engine_api::brain_deadline::call_brain_deadline().is_none();
    let id = {
        let mut state = attached
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.settled_at((cols, rows)) {
            return Ok(());
        }
        state.queue_resize((cols, rows), sure)
    };
    let queued = QueuedResize(attached.clone(), id);
    let on_sent: super::client::FrameCommit = Box::new(move || {
        let queued = queued;
        let mut state = queued
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.applied(&queued.0.events, (cols, rows));
    });
    attached
        .client
        .send_frame_guarded_with_commit(
            attached.channel,
            frame::RESIZE,
            &frame::resize_payload(cols, rows),
            allow,
            Some(on_sent),
        )
        .await?;
    Ok(())
}

/// One resize write still queued, owned by its commit closure: dropped once the frame is written
/// (after the commit) or dropped unwritten (guard refused, connection closed, the caller's future
/// cancelled while waiting for room in the writer's queue).
struct QueuedResize(Arc<Attached>, u64);

impl Drop for QueuedResize {
    fn drop(&mut self) {
        self.0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .unqueue_resize(self.1);
    }
}

struct Attached {
    id: u64,
    /// This attach, for the idle timer it arms ([suspend]).
    me: Weak<Attached>,
    suspend_policy: Arc<SuspendPolicy>,
    /// Wakes this attach's sleeping idle timer when the terminal ends ([suspend]).
    suspend_wake: Arc<tokio::sync::Notify>,
    thread_id: String,
    cwd: String,
    channel: u32,
    client: HcClient,
    revoked: AtomicBool,
    /// Set once the attach passed its second ownership check; until then nothing reads or writes it.
    ready: AtomicBool,
    /// herdr-core said `restarted` for this terminal while this attach was current.
    restart_seen: AtomicBool,
    state: Mutex<AttachedState>,
    events: broadcast::Sender<TerminalEvent>,
    /// Held while a resize is registered and enqueued, so `AttachedState::queued` has the
    /// writer's order whichever connections resize at once.
    resize_order: tokio::sync::Mutex<()>,
    /// Per-pane typing lease, monotonic input ledger, and OSC 7501 program-state store (shared
    /// with `Registry::controls` so monotonic epochs survive transient stream reconnects).
    control: Arc<PaneControl>,
    lease_clock: Arc<dyn LeaseClock>,
}

impl Attached {
    fn exited(&self) -> Option<Value> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .exited
            .clone()
    }

    fn read(&self, from: Option<TerminalCursor>, max_bytes: usize) -> TerminalRead {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.read_locked(&mut state, from, max_bytes)
    }

    /// A read of a suspended buffer decompresses it; an unwatched or ended terminal then starts its
    /// idle time again.
    fn read_locked(
        &self,
        state: &mut AttachedState,
        from: Option<TerminalCursor>,
        max_bytes: usize,
    ) -> TerminalRead {
        let reset = from.is_some_and(|c| c.epoch != state.epoch);
        let position = from.filter(|c| c.epoch == state.epoch).map(|c| c.position);
        let woke = state.history.ensure_resident();
        let finished = state.exited.is_some();
        let read = TerminalRead {
            epoch: state.epoch,
            reset,
            read: state.history.read(position, max_bytes, finished),
        };
        if woke {
            self.touch_and_arm(state);
        }
        read
    }
}

pub(super) struct PaneControl {
    pub(super) lease: Arc<Mutex<PaneLeaseState>>,
    pub(super) input_order: Arc<tokio::sync::Mutex<()>>,
    pub(super) program_state: Arc<Mutex<ProgramStateStore>>,
}

impl PaneControl {
    fn new(initial_lease_epoch: u64) -> Self {
        Self {
            lease: Arc::new(Mutex::new(PaneLeaseState::new(initial_lease_epoch))),
            input_order: Arc::new(tokio::sync::Mutex::new(())),
            program_state: Arc::new(Mutex::new(ProgramStateStore::new())),
        }
    }
}

#[derive(Default)]
struct Registry {
    attached: HashMap<String, Arc<Attached>>,
    /// Ended attaches, oldest first, kept readable up to [`KEEP_ENDED`].
    ended: VecDeque<String>,
    /// Per-pane collaborative lease + OSC 7501 state, surviving transient hc stream reconnects
    /// and cleaned up on every `forget` / `revoke` / orphan sweep.
    controls: HashMap<String, Arc<PaneControl>>,
}

impl Registry {
    pub(super) fn control_for(
        &mut self,
        address: &str,
        initial_lease_epoch: u64,
    ) -> Arc<PaneControl> {
        self.controls
            .entry(address.to_owned())
            .or_insert_with(|| Arc::new(PaneControl::new(initial_lease_epoch)))
            .clone()
    }

    /// Prunes any control state for addresses that no longer exist in `attached`.
    pub(super) fn prune_controls_outside(&mut self, keep: &std::collections::HashSet<String>) {
        self.controls
            .retain(|addr, _| self.attached.contains_key(addr) || keep.contains(addr));
    }

    /// A person closed the terminal: its buffered history goes with it once the open streams (which
    /// hold their own handle, and get the kill's `Exited`) end; a new subscribe or read finds nothing.
    fn forget(&mut self, address: &str) {
        self.attached.remove(address);
        self.ended.retain(|a| a != address);
        self.controls.remove(address);
    }

    fn forget_where(&mut self, predicate: impl Fn(&Attached) -> bool) -> Vec<String> {
        let addresses: Vec<String> = self
            .attached
            .iter()
            .filter(|(_, attached)| predicate(attached))
            .map(|(address, _)| address.clone())
            .collect();
        for address in &addresses {
            self.forget(address);
        }
        // Drop any orphaned ended markers that no longer have an attached entry.
        self.ended.retain(|a| self.attached.contains_key(a));
        addresses
    }

    fn forget_thread(&mut self, thread_id: &str) -> Vec<String> {
        self.forget_where(|attached| attached.thread_id == thread_id)
    }

    fn revoke(&mut self, address: &str) {
        self.controls.remove(address);
        if let Some(attached) = self.attached.remove(address) {
            attached.revoked.store(true, Ordering::Release);
            let reason = json!({"reason": "not_owned"});
            {
                let mut state = attached
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if state.exited.is_none() {
                    state.exited = Some(reason.clone());
                }
                attached.ended_arm(&mut state);
            }
            let _ = attached.events.send(TerminalEvent::Exited { reason });
            let (client, channel) = (attached.client.clone(), attached.channel);
            tokio::spawn(async move {
                let _ = client.send_frame(channel, frame::CLOSE, &[]).await;
            });
        }
    }

    fn ended(&mut self, address: &str, attached: &Arc<Attached>) {
        if !self
            .attached
            .get(address)
            .is_some_and(|a| Arc::ptr_eq(a, attached))
        {
            return;
        }
        self.ended.retain(|a| a != address);
        self.ended.push_back(address.to_string());
        while self.ended.len() > KEEP_ENDED {
            if let Some(old) = self.ended.pop_front()
                && self
                    .attached
                    .get(&old)
                    .is_some_and(|a| a.exited().is_some())
            {
                self.attached.remove(&old);
            }
        }
    }
}

/// What owns a terminal: shared by the service and its tasks.
#[derive(Clone)]
struct Owner {
    data_label: Arc<str>,
}

impl Owner {
    fn thread_of_labels(&self, labels: Option<&Value>) -> Option<String> {
        let labels = labels?;
        if labels.get(LABEL_DATA).and_then(Value::as_str) != Some(&*self.data_label) {
            return None;
        }
        labels
            .get(LABEL_THREAD)
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
    }

    fn info(&self, record: &Value) -> Option<TerminalInfo> {
        let thread_id = self.thread_of_labels(record.get("labels"))?;
        let str_of = |k: &str| {
            record
                .get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let u16_of = |k: &str| {
            record
                .get(k)
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .min(u16::MAX.into()) as u16
        };
        let mut argv: Vec<String> = record
            .get("argv")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|arg| arg.as_str().map(str::to_owned))
            .collect();
        if tui_record(record)
            && argv
                .get(1)
                .is_some_and(|arg| arg == super::tui::LAUNCH_FLAG)
        {
            // [launcher, --terminal-tui, program]: show the program and its display arguments.
            argv.drain(..2);
            argv.truncate(1);
            argv.extend(
                record["labels"][LABEL_TUI_ARGS]
                    .as_str()
                    .and_then(|args| serde_json::from_str::<Vec<String>>(args).ok())
                    .unwrap_or_default(),
            );
        }
        let is_tui = tui_record(record);
        let agent_owner = record
            .get("labels")
            .and_then(|labels| labels.get(LABEL_AGENT_OWNER))
            .and_then(Value::as_str)
            .filter(|owner| !owner.is_empty())
            .map(str::to_owned);
        Some(TerminalInfo {
            address: str_of("address"),
            thread_id,
            cwd: str_of("cwd"),
            argv,
            cols: u16_of("cols"),
            rows: u16_of("rows"),
            live: record.get("state").and_then(Value::as_str) == Some("live"),
            title: str_of("title"),
            reason: record
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_string),
            exit_code: record
                .get("exit_code")
                .and_then(Value::as_i64)
                .and_then(|c| i32::try_from(c).ok()),
            signal: record
                .get("signal")
                .and_then(Value::as_i64)
                .and_then(|c| i32::try_from(c).ok()),
            agent_owner,
            is_tui,
        })
    }
}

fn tui_record(record: &Value) -> bool {
    record["labels"][LABEL_ROLE].as_str() == Some(TUI_ROLE)
}

/// After `t` and a first digit 1-9, core ids count in these 30 symbols (herdr-core
/// `terminals.rs` `SYMBOLS`, `id_shaped`): `t1`..`t9`, `t10`..`t9z`, `t100`, ...
const ID_SYMBOLS: &[u8] = b"0123456789bcdfghjkmnpqrstvwxyz";

/// `t7`, or `machine/t7` for a terminal on a machine the core added. Names are refused: the core lets a
/// later terminal take a name, so only an id pins one terminal.
pub fn check_address(address: &str) -> Result<(), TerminalError> {
    let (machine, local) = match address.split_once('/') {
        None => (None, address),
        Some((machine, local)) => (Some(machine), local),
    };
    let machine_ok = machine.is_none_or(|m| {
        !m.is_empty()
            && m.len() <= 32
            && m.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
            })
    });
    let id_ok = local.strip_prefix('t').is_some_and(|rest| {
        rest.starts_with(|c: char| matches!(c, '1'..='9'))
            && rest.bytes().all(|b| ID_SYMBOLS.contains(&b))
    });
    if machine_ok && id_ok {
        Ok(())
    } else {
        Err(TerminalError::BadAddress(address.to_string()))
    }
}

/// Diagnostic snapshot of the `herdr-core` (`hc`) daemon observed by [TerminalService].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HcDaemonDiagnostics {
    pub expected_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_status: Option<HcVersionStatus>,
    pub stale: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    pub connected: bool,
}

impl Default for HcDaemonDiagnostics {
    fn default() -> Self {
        Self {
            expected_version: super::HC_PINNED_VERSION.to_owned(),
            running_version: None,
            version_status: None,
            stale: false,
            warning: None,
            connected: false,
        }
    }
}

#[derive(Default)]
struct DaemonDiagnosticsState {
    snapshot: HcDaemonDiagnostics,
    client: Option<WeakHcClient>,
}

pub struct TerminalService {
    config: TerminalConfig,
    owner: Owner,
    connection: tokio::sync::Mutex<Option<HcClient>>,
    daemon_diagnostics: Mutex<DaemonDiagnosticsState>,
    registry: Arc<Mutex<Registry>>,
    attaching: Arc<tokio::sync::Mutex<()>>,
    next_epoch: Arc<AtomicU64>,
    /// Recent `open_once` results by clientRequestId, with their arguments (oldest first).
    opens: Mutex<VecDeque<OpenRecord>>,
    /// Per-terminal clear generation counter for MCP handles (bumped on every `clear`).
    generations: Mutex<HashMap<String, u64>>,
    /// Serializes read-modify-write updates to `<data_dir>/terminal-sessions.json`.
    sessions_file_lock: Mutex<()>,
    /// Bumped when one of this host's terminals may have finished (a `finished` event, a
    /// `missed` snapshot or a lost core connection). Threads held by a terminal UI re-check then.
    finished: Arc<tokio::sync::watch::Sender<u64>>,
    /// The `--terminal-tui` launcher; None = this goat2-host executable.
    launcher: Option<PathBuf>,
    /// Start a stopped core from the data dir's copy of `hc_program` (paths::stable_hc on macOS
    /// and Linux, paths::versioned_hc on Windows) when it is the bundled hc: the core outlives the
    /// host, so it must not run from a folder an update replaces, unmounts or locks (#4766), and on
    /// macOS its privacy grants then survive updates.
    stable_hc: bool,
    /// Taken around every terminal open (see [OpenGuard]); unset in unit tests.
    open_guard: std::sync::OnceLock<OpenGuard>,
    /// The thread store's write gate for the TUI marker in a thread's folder (see
    /// [ThreadWriteGate]); unset in unit tests.
    thread_gate: std::sync::OnceLock<ThreadWriteGate>,
    /// Set when this host tried to move an older core to its own `hc` ([Self::adopt_core]): at
    /// most one restart per host start, whatever it led to.
    older_core_restart_tried: AtomicBool,
    /// When [Self::adopt_core] last kept a core it would have moved to this host's `hc` because
    /// terminals ran in it (None: no such core). The next caller that may start a core and holds
    /// the only handle checks again, at most once per [Self::adoption_recheck], and moves it once
    /// none runs. Read and written under [Self::connection].
    adoption_deferred: Mutex<Option<std::time::Instant>>,
    adoption_recheck: Duration,
    /// The cached connection was made by a caller that never starts a core (close, reap) and has
    /// not been through [Self::adopt_core] yet: the next caller that may start a core does that,
    /// once, while nobody else holds the connection. Read and written under [Self::connection].
    adoption_pending: AtomicBool,
    /// When this service started: a core that answers and is older than this ran before this host
    /// (an update or another host started it). See [Self::adopt_core].
    started: std::time::Instant,
    /// When this host last restarted the core because it refused a holder (#4756), read and
    /// written under [Self::connection]: at most one such restart per [Self::holder_restart_window].
    holder_restart_at: Mutex<Option<std::time::Instant>>,
    holder_restart_window: Duration,
    /// When unwatched and ended terminals compress their buffers ([suspend]); shared by every attach.
    suspend_policy: Arc<SuspendPolicy>,
    /// Monotonic clock for typing lease TTLs (injectable in tests).
    lease_clock: Arc<dyn LeaseClock>,
    /// Per-host-start seed for initial pane `lease_epoch` values.
    lease_epoch_seed: u64,
}

/// The thread store's write gate (`Store::with_thread_write_gate`, goat2_win_store_write_gate
/// decision 2): runs the write while the store holds the thread's lock and its hot log passed the
/// append's identity check, and answers false (without running it) when the store refused.
pub type ThreadWriteGate = Arc<dyn Fn(&str, &mut dyn FnMut()) -> bool + Send + Sync>;

/// Held while a terminal is being opened in a folder (GOAT 1 #3690; v1 `Manager.ts`
/// `openWithWorkspaceLease`): the host wires the worktree lease's shared hold, so no terminal starts
/// in a folder that is being restored, set aside or removed, and none of those starts while a
/// terminal is being opened there. `Err` is the refusal; dropping the box lets the folder go.
pub type OpenGuard =
    Arc<dyn Fn(&std::path::Path) -> Result<Box<dyn std::any::Any + Send>, String> + Send + Sync>;

/// One `open_once` request: clientRequestId, its arguments, the answer once it is in.
type OpenRecord = (String, String, OpenCell);

/// The terminals in a folder: this host's (live or ended) and how many live ones it does not own.
#[derive(Debug, Default)]
pub struct UnderPath {
    pub own: Vec<TerminalInfo>,
    pub others_live: usize,
}

/// The live terminals' folders [TerminalService::open_terminals] read; `None`: they could not be.
#[derive(Debug, Clone)]
pub struct OpenTerminals(Option<Vec<PathBuf>>);

impl OpenTerminals {
    /// Why storage cleanup keeps `folder`: a live terminal works in it (or below it), or the
    /// terminals could not be read (fail closed).
    pub fn reason(&self, folder: &Path) -> Option<String> {
        let Some(open) = &self.0 else {
            return Some("open terminals could not be read".into());
        };
        let root = normalize_path_for_match(folder);
        let held = !root.as_os_str().is_empty() && open.iter().any(|cwd| cwd.starts_with(&root));
        held.then(|| "open terminal".into())
    }
}
type OpenCell = Arc<tokio::sync::OnceCell<Result<TerminalInfo, TerminalError>>>;

#[derive(Default, Clone)]
struct OpenOptions {
    argv: Vec<String>,
    labels: BTreeMap<String, String>,
    env: BTreeMap<String, String>,
}

impl TerminalService {
    pub fn new(config: TerminalConfig) -> Self {
        super::tui::sweep_stale_relays();
        let data_label: Arc<str> = config.data_dir.display().to_string().into();
        let stable_hc = cfg!(any(unix, windows))
            && config.hc_program.as_deref().is_some_and(|program| {
                let exe = std::env::current_exe().ok();
                paths::is_bundled_hc(&paths::ProcessEnv, exe.as_deref(), program)
            });
        // Epochs differ across host starts, so a cursor from before a restart reads as a reset.
        let base = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_micros() as u64);
        Self {
            config,
            owner: Owner { data_label },
            connection: tokio::sync::Mutex::new(None),
            daemon_diagnostics: Mutex::new(DaemonDiagnosticsState::default()),
            registry: Arc::default(),
            attaching: Arc::default(),
            next_epoch: Arc::new(AtomicU64::new(base)),
            opens: Mutex::default(),
            generations: Mutex::default(),
            sessions_file_lock: Mutex::new(()),
            finished: Arc::new(tokio::sync::watch::channel(0).0),
            launcher: None,
            stable_hc,
            open_guard: std::sync::OnceLock::new(),
            thread_gate: std::sync::OnceLock::new(),
            older_core_restart_tried: AtomicBool::new(false),
            adoption_pending: AtomicBool::new(false),
            adoption_deferred: Mutex::new(None),
            adoption_recheck: ADOPTION_RECHECK,
            started: std::time::Instant::now(),
            holder_restart_at: Mutex::new(None),
            holder_restart_window: HOLDER_RESTART_WINDOW,
            suspend_policy: Arc::new(SuspendPolicy::from_env()),
            lease_clock: default_lease_clock(),
            lease_epoch_seed: base,
        }
    }

    /// Overrides the monotonic lease clock and optional starting epoch seed (tests).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_lease_clock(&mut self, clock: Arc<dyn LeaseClock>) {
        self.lease_clock = clock;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_lease_epoch_seed(&mut self, seed: u64) {
        self.lease_epoch_seed = seed;
    }

    /// Sets how long an unwatched terminal and an ended one wait before compressing their buffers
    /// (`None`: never), for attaches made from now on (tests; a host reads
    /// `GOAT2_TERMINAL_IDLE_SUSPEND_SECS`).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_history_suspend(&mut self, idle: Option<Duration>, exited: Option<Duration>) {
        self.suspend_policy = Arc::new(SuspendPolicy::new(idle, exited));
    }

    /// Whether a terminal's buffer is suspended now, and the heap bytes it holds (tests).
    #[cfg(all(test, unix))]
    pub(super) fn history_suspended(&self, address: &str) -> Option<(bool, usize)> {
        let attached = self.registered(address)?;
        let state = attached
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Some((state.history.is_suspended(), state.history.resident_bytes()))
    }

    /// When each compression of this service's terminals finished, in order (tests).
    #[cfg(all(test, unix))]
    pub(super) fn suspensions_finished(&self) -> Vec<std::time::Instant> {
        self.suspend_policy
            .finished
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Holds the next compression after its copy was taken: the receiver fires then, and the
    /// compression goes on when the sender fires (tests).
    #[cfg(all(test, unix))]
    pub(super) fn hold_next_compression(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self
            .suspend_policy
            .compress_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((started_tx, release_rx));
        (started_rx, release_tx)
    }

    /// Sets how long after a restart for a refused holder the next one waits (tests).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_holder_restart_window(&mut self, window: Duration) {
        self.holder_restart_window = window;
    }

    /// Sets how often a kept core is checked again for running terminals (tests).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_adoption_recheck(&mut self, every: Duration) {
        self.adoption_recheck = every;
    }

    /// Starts a stopped core from the data dir's copy of `hc_program` (tests; a host decides
    /// this itself: the bundled hc).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_stable_hc(&mut self, on: bool) {
        self.stable_hc = on;
    }

    /// Sets the hold every terminal open takes (once, at host start).
    pub fn set_open_guard(&self, guard: OpenGuard) {
        let _ = self.open_guard.set(guard);
    }

    /// Sets the thread store's write gate (once, at host start).
    pub fn set_thread_write_gate(&self, gate: ThreadWriteGate) {
        let _ = self.thread_gate.set(gate);
    }

    /// Create the TUI fence marker (a new, empty file) in the thread's folder under the thread
    /// store's write gate (#48). `create_new` never makes a missing folder, and a refusal creates
    /// nothing.
    #[cfg_attr(not(any(unix, windows)), allow(dead_code))]
    fn create_tui_marker(&self, thread_id: &str) -> std::io::Result<()> {
        let marker = self.tui_marker(thread_id);
        let mut made = Err(std::io::Error::other(
            "refused by the thread store's write gate",
        ));
        let mut create = || made = std::fs::File::create_new(&marker).map(drop);
        match self.thread_gate.get() {
            Some(gate) => {
                gate(thread_id, &mut create);
            }
            None => create(),
        }
        made
    }

    pub fn data_dir(&self) -> &std::path::Path {
        &self.config.data_dir
    }

    /// Tests run the real goat2-host binary as the launcher (their own executable is the test
    /// harness).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_launcher(&mut self, launcher: PathBuf) {
        self.launcher = Some(launcher);
    }

    /// Changes after this call whenever one of this host's terminals may have finished.
    pub fn watch_finished(&self) -> tokio::sync::watch::Receiver<u64> {
        self.finished.subscribe()
    }

    /// Returns diagnostic information about the running `herdr-core` (`hc`) daemon observed on the
    /// most recent handshake, including whether its reported version drifts from
    /// [super::HC_PINNED_VERSION].
    pub fn daemon_diagnostics(&self) -> HcDaemonDiagnostics {
        let state = self
            .daemon_diagnostics
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut snapshot = state.snapshot.clone();
        snapshot.connected = state
            .client
            .as_ref()
            .and_then(WeakHcClient::upgrade)
            .is_some_and(|client| !client.is_closed());
        snapshot
    }
}

#[cfg(test)]
mod thread_write_gate_tests;

#[cfg(test)]
mod resize_bookkeeping_tests;

#[cfg(test)]
mod core_placement_tests;

#[cfg(all(test, unix))]
mod lease_service_tests;
