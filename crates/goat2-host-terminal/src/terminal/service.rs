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

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};

use super::client::{HcClient, HcError, HcVersionStatus, StreamEvent, WeakHcClient};
use super::frame;
use super::history::{
    BoundedHistory, DEFAULT_HISTORY_BYTE_LIMIT, DEFAULT_HISTORY_LINE_LIMIT, HistoryRead,
};
use super::paths;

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
    /// The attach itself: read its buffer by position even after it left the registry (revoked,
    /// replaced by a newer attach), so a stream never mixes two attaches.
    pub attach: AttachHandle,
}

/// One attach, held by a stream.
#[derive(Clone)]
pub struct AttachHandle(Arc<Attached>);

impl AttachHandle {
    /// Which attach this is (a kept terminal's new shell is a new attach). Cursors take the epoch of
    /// each read instead: a clear starts a new one within the same attach.
    pub fn id(&self) -> u64 {
        self.0.id
    }

    /// This attach's buffer from `from` (its retained start when `None` or of another epoch: a reset).
    pub fn read(&self, from: Option<TerminalCursor>, max_bytes: usize) -> TerminalRead {
        self.0.read(from, max_bytes)
    }

    pub fn exited(&self) -> Option<Value> {
        self.0.exited()
    }

    /// The core reported this terminal's new shell (also when that came before this attach ended).
    pub fn restart_seen(&self) -> bool {
        self.0.restart_seen.load(Ordering::Acquire)
    }

    /// [`Self::restart_seen`], cleared: each `restarted` from the core is acted on once.
    pub fn take_restart_seen(&self) -> bool {
        self.0.restart_seen.swap(false, Ordering::AcqRel)
    }

    /// The terminal's grid as the core last applied it, `at` the end of the buffer now (after a
    /// lagged subscription missed a [`TerminalEvent::Resized`]).
    pub fn grid(&self) -> GridChange {
        self.0.state.lock().expect("terminal state").grid_now()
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
        let mut state = attached.state.lock().expect("terminal state");
        if state.settled_at((cols, rows)) {
            return Ok(());
        }
        state.queue_resize((cols, rows), sure)
    };
    let queued = QueuedResize(attached.clone(), id);
    let on_sent: super::client::FrameCommit = Box::new(move || {
        let queued = queued;
        let mut state = queued.0.state.lock().expect("terminal state");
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
            .expect("terminal state")
            .unqueue_resize(self.1);
    }
}

struct Attached {
    id: u64,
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
}

impl Attached {
    fn exited(&self) -> Option<Value> {
        self.state.lock().expect("terminal state").exited.clone()
    }

    fn read(&self, from: Option<TerminalCursor>, max_bytes: usize) -> TerminalRead {
        let state = self.state.lock().expect("terminal state");
        self.read_locked(&state, from, max_bytes)
    }

    fn read_locked(
        &self,
        state: &AttachedState,
        from: Option<TerminalCursor>,
        max_bytes: usize,
    ) -> TerminalRead {
        let reset = from.is_some_and(|c| c.epoch != state.epoch);
        let position = from.filter(|c| c.epoch == state.epoch).map(|c| c.position);
        TerminalRead {
            epoch: state.epoch,
            reset,
            read: state
                .history
                .read(position, max_bytes, state.exited.is_some()),
        }
    }
}

#[derive(Default)]
struct Registry {
    attached: HashMap<String, Arc<Attached>>,
    /// Ended attaches, oldest first, kept readable up to [`KEEP_ENDED`].
    ended: VecDeque<String>,
}

impl Registry {
    /// A person closed the terminal: its buffered history goes with it once the open streams (which
    /// hold their own handle, and get the kill's `Exited`) end; a new subscribe or read finds nothing.
    fn forget(&mut self, address: &str) {
        self.attached.remove(address);
        self.ended.retain(|a| a != address);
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
        if let Some(attached) = self.attached.remove(address) {
            attached.revoked.store(true, Ordering::Release);
            let reason = json!({"reason": "not_owned"});
            {
                let mut state = attached.state.lock().expect("terminal state");
                if state.exited.is_none() {
                    state.exited = Some(reason.clone());
                }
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
        }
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

    fn record_daemon_diagnostics(&self, client: &HcClient) {
        let status = client.version_status().clone();
        let snapshot = HcDaemonDiagnostics {
            expected_version: super::HC_PINNED_VERSION.to_owned(),
            running_version: client.server_version().map(str::to_owned),
            stale: status.is_stale(),
            warning: status.warning_message(),
            version_status: Some(status),
            connected: !client.is_closed(),
        };
        let mut state = self
            .daemon_diagnostics
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        state.snapshot = snapshot;
        state.client = Some(client.downgrade());
    }

    async fn connect_client(&self, spawn_if_missing: bool) -> Result<Option<HcClient>, HcError> {
        let mut connection = self.connection.lock().await;
        let mut restarted = None;
        if let Some(client) = connection.as_ref().filter(|c| !c.is_closed()) {
            // A connection a never-start caller made is checked by the first caller that may
            // start a core, once; a restart ends the connection, so it waits until only the cache
            // holds it.
            if !spawn_if_missing
                || !(self.adoption_pending.load(Ordering::SeqCst) || self.adoption_due())
                || client.handles() > 1
            {
                return Ok(Some(client.clone()));
            }
            self.adoption_pending.store(false, Ordering::SeqCst);
            let cached = connection.take().expect("an open cached connection");
            match self.adopt_core(cached).await? {
                (client, false) => {
                    *connection = Some(client.clone());
                    return Ok(Some(client));
                }
                (client, true) => restarted = Some(client),
            }
        }
        let client = match restarted {
            // The core restarted onto this host's hc: a new connection, set up below.
            Some(client) => client,
            None => match self.connect_or_start(spawn_if_missing).await? {
                Some(client) => client,
                None => return Ok(None),
            },
        };
        self.install_connection(&mut connection, client)
            .await
            .map(Some)
    }

    /// A core [Self::adopt_core] kept while terminals ran in it is due for another look (#4766: a
    /// kept core was never looked at again for the host's lifetime).
    fn adoption_due(&self) -> bool {
        self.adoption_deferred
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some_and(|at| at.elapsed() >= self.adoption_recheck)
    }

    /// Sets a new core connection up (diagnostics, the label watcher) and caches it.
    async fn install_connection(
        &self,
        connection: &mut Option<HcClient>,
        client: HcClient,
    ) -> Result<HcClient, HcError> {
        self.record_daemon_diagnostics(&client);
        // Follow label changes before anything is attached on this connection.
        let reply = client
            .call(
                "events.subscribe",
                json!({"labels": {LABEL_DATA: &*self.owner.data_label}}),
            )
            .await?;
        let channel = reply
            .get("channel")
            .and_then(Value::as_u64)
            .and_then(|c| u32::try_from(c).ok())
            .ok_or_else(|| {
                HcError::Protocol(format!("events.subscribe without a channel: {reply}"))
            })?;
        tokio::spawn(watch_labels(
            client.open_stream(channel),
            channel,
            client.downgrade(),
            self.owner.clone(),
            Arc::downgrade(&self.registry),
            Arc::clone(&self.finished),
        ));
        *connection = Some(client.clone());
        Ok(client)
    }

    /// A new connection to the core: the one that answers (checked by [Self::adopt_core] for a
    /// caller that may start a core), or, when none answers and `spawn_if_missing`, one started
    /// from this host's hc. Called under [Self::connection].
    async fn connect_or_start(&self, spawn_if_missing: bool) -> Result<Option<HcClient>, HcError> {
        match HcClient::connect(&self.config.socket).await {
            Ok((client, _)) if spawn_if_missing => {
                self.adoption_pending.store(false, Ordering::SeqCst);
                Ok(Some(self.adopt_core(client).await?.0))
            }
            // Only a caller that may start a core may restart one: the close and reap paths
            // (`try_existing_client`) run under short timeouts and must never start the core.
            // The next caller that may start one checks this connection.
            Ok((client, _)) => {
                self.adoption_pending.store(
                    !self.older_core_restart_tried.load(Ordering::SeqCst),
                    Ordering::SeqCst,
                );
                Ok(Some(client))
            }
            Err(HcError::Unavailable(first)) => {
                if !spawn_if_missing {
                    return Ok(None);
                }
                let Some(program) = &self.config.hc_program else {
                    return Err(HcError::Unavailable(format!(
                        "{first}; no hc program to start it"
                    )));
                };
                let staged = self.program_to_start(program).await;
                start_core(&staged.program).await?;
                self.adoption_pending.store(false, Ordering::SeqCst);
                let client = connect_after_start(&self.config.socket).await?;
                keep_staged(staged).await;
                Ok(Some(client))
            }
            Err(e) => Err(e),
        }
    }

    /// A core that answered on the socket, for a caller that may start a core. It moves to this
    /// host's `hc` with `hc server restart` (a new connection is returned, `true`: set it up
    /// again) when this host has not tried yet since it started, no terminal runs in it, and
    /// either it runs an older `hc` than this host's (an app update left the previous release's
    /// core running), or it started before this host, is not newer, and has no current holder
    /// (#4756: the next open must start a holder from the core's file, and after an update that
    /// file is another build, which the core refuses). Otherwise the same connection is returned
    /// (`false`); a core kept only because terminals ran in it is looked at again once none does
    /// ([Self::adoption_deferred], #4766); when the restart fails the core is kept (a new connection to it) and its
    /// version drift stays in [Self::daemon_diagnostics]. A count that fails or times out keeps the
    /// core and uses up the attempt, so a core that hangs on it is asked once per host start.
    ///
    /// `server restart` (hc 0.1.22, measured from a 0.1.21 core) keeps running programs in their
    /// holder and finished terminals in the core, so a terminal opened by another client between
    /// the count below and the restart keeps running; the count only narrows the restart to a
    /// core nobody is using. `server.stop` would end such a terminal, so it is never used.
    async fn adopt_core(&self, client: HcClient) -> Result<(HcClient, bool), HcError> {
        // Looked at now; set again below when terminals still run.
        *self
            .adoption_deferred
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = None;
        let status = client.version_status().clone();
        let Some(program) = self.config.hc_program.as_deref() else {
            return Ok((client, false));
        };
        if self.older_core_restart_tried.load(Ordering::SeqCst) {
            return Ok((client, false));
        }
        if !status.is_older() {
            if !status.is_not_newer() {
                return Ok((client, false));
            }
            match self.predates_host_without_holder(&client).await {
                Ok(true) => {}
                Ok(false) => return Ok((client, false)),
                Err(error) => {
                    self.older_core_restart_tried.store(true, Ordering::SeqCst);
                    tracing::warn!(%error, "keeping herdr-core (hc): could not read its status");
                    return Ok((client, false));
                }
            }
        }
        let running = status.running_version().unwrap_or("unknown").to_owned();
        match running_terminals(&client).await {
            Ok(0) => {}
            Ok(running_terminals) => {
                tracing::info!(
                    running_version = %running,
                    expected_version = super::HC_PINNED_VERSION,
                    running_terminals,
                    "keeping herdr-core (hc) on its own hc while terminals run in it; checking again once none does"
                );
                *self
                    .adoption_deferred
                    .lock()
                    .unwrap_or_else(|p| p.into_inner()) = Some(std::time::Instant::now());
                return Ok((client, false));
            }
            Err(error) => {
                self.older_core_restart_tried.store(true, Ordering::SeqCst);
                tracing::warn!(
                    running_version = %running,
                    %error,
                    "keeping herdr-core (hc) on its own hc: could not count its running terminals"
                );
                return Ok((client, false));
            }
        }
        self.older_core_restart_tried.store(true, Ordering::SeqCst);
        let staged = self.program_to_start(program).await;
        tracing::info!(
            running_version = %running,
            expected_version = super::HC_PINNED_VERSION,
            program = %staged.program.display(),
            "restarting herdr-core (hc) on this host's hc: no terminal runs in it"
        );
        // The restart ends this connection; only this call holds it (a fresh connection, or the
        // cached one once nobody else held it).
        drop(client);
        let client = self.restart_core(staged).await?;
        if let Some(warning) = client.version_status().warning_message() {
            tracing::warn!(%warning, "herdr-core (hc) is still not this host's version after one restart; keeping it");
        }
        Ok((client, true))
    }

    /// Whether the core started before this host and has no current holder (`server.status`
    /// `uptime_ms` and `holder`; either missing reads as no).
    async fn predates_host_without_holder(&self, client: &HcClient) -> Result<bool, HcError> {
        let status = client
            .call_within("server.status", json!({}), COUNT_TIMEOUT)
            .await?;
        let uptime = status.get("uptime_ms").and_then(Value::as_u64);
        let host_age = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(uptime.is_some_and(|uptime| uptime > host_age)
            && status.get("holder").is_some_and(Value::is_null))
    }

    /// `hc server restart` from `staged`, then a connection to the core that answers (one
    /// started from `staged` when the restart left none). When the restart failed, the file `staged`
    /// replaced is put back (#4766: the core that still runs starts its holders from that path, and
    /// would refuse every one of another build) unless the core that answers is known to have
    /// started after the attempt (`server.status` `uptime_ms`); a restart that worked keeps the new
    /// file.
    async fn restart_core(&self, staged: paths::StagedHc) -> Result<HcClient, HcError> {
        let program = staged.program.clone();
        let began = std::time::Instant::now();
        let restarted = run_core_command(&program, "restart").await;
        if let Err(error) = &restarted {
            tracing::warn!(%error, "herdr-core (hc) restart failed; keeping the running core");
        }
        match connect_after_start(&self.config.socket).await {
            Ok(client) => {
                if restarted.is_err() && staged.replaced() && !started_after(&client, began).await {
                    match tokio::task::spawn_blocking(move || staged.restore()).await {
                        Ok(Ok(())) => tracing::info!(
                            program = %program.display(),
                            "put the running herdr-core (hc)'s own hc back after its restart failed"
                        ),
                        Ok(Err(error)) => {
                            tracing::warn!(%error, "could not put the running herdr-core (hc)'s own hc back")
                        }
                        Err(error) => {
                            tracing::warn!(%error, "could not put the running herdr-core (hc)'s own hc back")
                        }
                    }
                } else {
                    keep_staged(staged).await;
                }
                Ok(client)
            }
            // The restart stopped the core and did not bring one up: start it as for a stopped core.
            Err(HcError::Unavailable(error)) => {
                tracing::warn!(%error, "no herdr-core (hc) answered after the restart; starting it");
                start_core(&program).await?;
                let client = connect_after_start(&self.config.socket).await?;
                keep_staged(staged).await;
                Ok(client)
            }
            Err(error) => Err(error),
        }
    }

    /// `terminal.run` on `used` was refused because the core has no holder of its own build
    /// (#4756, [is_holder_refusal]): the core restarts onto this host's `hc` (`hc server
    /// restart`, herdr-core's own hand-over: running programs stay in their holder) and the
    /// caller may run once more (`true`). Single flight under [Self::connection]: when the cached
    /// connection is no longer `used`, another caller already restarted or reconnected, and the
    /// caller only runs again on the new one. At most one restart per
    /// [Self::holder_restart_window]: inside it the refusal stands (`false`). The restart is
    /// done whatever version the core runs: it cannot open anything in this state (a newer
    /// channel's host moves it back by the older-core rule).
    async fn recover_refused_holder(&self, used: &HcClient) -> Result<bool, HcError> {
        let mut connection = self.connection.lock().await;
        if connection
            .as_ref()
            .is_some_and(|cached| !cached.is_closed() && !cached.same_connection(used))
        {
            return Ok(true);
        }
        let Some(program) = self.config.hc_program.as_deref() else {
            return Ok(false);
        };
        let previous = {
            let mut last = self
                .holder_restart_at
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if last.is_some_and(|at| at.elapsed() < self.holder_restart_window) {
                return Ok(false);
            }
            last.replace(std::time::Instant::now())
        };
        // A caller dropped before the restart was done (its open was cancelled) leaves the window as
        // it was, so the next refused open restarts again instead of waiting out the window.
        struct Unfinished<'a>(
            &'a Mutex<Option<std::time::Instant>>,
            Option<std::time::Instant>,
            bool,
        );
        impl Drop for Unfinished<'_> {
            fn drop(&mut self) {
                if !self.2 {
                    *self.0.lock().unwrap_or_else(|p| p.into_inner()) = self.1;
                }
            }
        }
        let mut unfinished = Unfinished(&self.holder_restart_at, previous, false);
        connection.take();
        let staged = self.program_to_start(program).await;
        tracing::warn!(
            program = %staged.program.display(),
            "herdr-core (hc) refused a holder of another build (its hc file was replaced); restarting it on this host's hc"
        );
        let client = self.restart_core(staged).await?;
        unfinished.2 = true;
        self.adoption_pending.store(false, Ordering::SeqCst);
        self.install_connection(&mut connection, client).await?;
        Ok(true)
    }

    /// The `hc` that starts or restarts a core: the data dir's copy when [Self::stable_hc]
    /// (refreshed now; the caller keeps or restores what it replaced, see [paths::StagedHc]), else
    /// `program`. A copy that cannot be made leaves `program`, as before.
    async fn program_to_start(&self, program: &Path) -> paths::StagedHc {
        if !self.stable_hc {
            return paths::StagedHc::as_is(program.to_path_buf());
        }
        stable_program(program, &self.config.data_dir).await
    }

    async fn client(&self) -> Result<HcClient, HcError> {
        self.connect_client(true).await.and_then(|client| {
            client.ok_or_else(|| HcError::Unavailable("herdr-core is unavailable".into()))
        })
    }

    /// Reuses an existing live core connection or connects to an already-running herdr-core socket
    /// without ever spawning `hc server start`. Returns `Ok(None)` when no core is listening.
    async fn try_existing_client(&self) -> Result<Option<HcClient>, HcError> {
        self.connect_client(false).await
    }

    async fn owned_record(
        &self,
        client: &HcClient,
        address: &str,
    ) -> Result<TerminalInfo, TerminalError> {
        check_address(address)?;
        let record = client
            .call("terminal.get", json!({"terminal": address}))
            .await?;
        match self.owner.info(&record) {
            Some(info) if info.address == address => Ok(info),
            _ => Err(TerminalError::NotOwned(address.to_string())),
        }
    }

    /// Starts an agent-owned terminal (MCP `terminal.open`) labelled with `goat2.agent_owner`.
    pub async fn open_agent(
        &self,
        thread_id: &str,
        cwd: &str,
        env: BTreeMap<String, String>,
        owner: &str,
        cols: u16,
        rows: u16,
    ) -> Result<TerminalInfo, TerminalError> {
        check_cwd(cwd).await?;
        let mut labels = BTreeMap::new();
        labels.insert(LABEL_AGENT_OWNER.to_owned(), owner.to_owned());
        self.open_with(
            thread_id,
            cwd,
            (cols, rows),
            OpenOptions {
                argv: Vec::new(),
                labels,
                env,
            },
        )
        .await
    }

    /// Current clear-generation for `address` (bumped on every `clear`).
    pub fn generation(&self, address: &str) -> u64 {
        *self
            .generations
            .lock()
            .expect("generations")
            .get(address)
            .unwrap_or(&0)
    }

    /// Starts a terminal for a thread (the machine's shell when `argv` is empty) and attaches to it.
    pub async fn open(
        &self,
        thread_id: &str,
        cwd: &str,
        argv: Vec<String>,
        cols: u16,
        rows: u16,
    ) -> Result<TerminalInfo, TerminalError> {
        self.open_with(
            thread_id,
            cwd,
            (cols, rows),
            OpenOptions {
                argv,
                ..Default::default()
            },
        )
        .await
    }

    async fn open_with(
        &self,
        thread_id: &str,
        cwd: &str,
        (cols, rows): (u16, u16),
        options: OpenOptions,
    ) -> Result<TerminalInfo, TerminalError> {
        self.open_with_beside(thread_id, cwd, (cols, rows), options, |_| {
            Ok(std::future::ready(Ok(())))
        })
        .await
    }

    /// [Self::open_with], with `beside` run next to each `terminal.run` attempt (the TUI relay):
    /// it may change the attempt's options, and a failure fails the attempt. An attempt that hc
    /// refused for want of a holder of its build ([is_holder_refusal]) is run once more after
    /// [Self::recover_refused_holder]; that refusal comes before hc creates anything.
    async fn open_with_beside<F, Fut>(
        &self,
        thread_id: &str,
        cwd: &str,
        (cols, rows): (u16, u16),
        mut options: OpenOptions,
        mut beside: F,
    ) -> Result<TerminalInfo, TerminalError>
    where
        F: FnMut(&mut OpenOptions) -> Result<Fut, TerminalError>,
        Fut: std::future::Future<Output = Result<(), TerminalError>>,
    {
        // Held until the terminal exists, so a restore or removal listing this folder's terminals
        // afterwards sees it (GOAT 1 #3690).
        let _folder = match self.open_guard.get() {
            Some(guard) => Some(guard(std::path::Path::new(cwd)).map_err(TerminalError::Cwd)?),
            None => None,
        };
        options.labels.extend([
            (LABEL_THREAD.to_owned(), thread_id.to_owned()),
            (LABEL_DATA.to_owned(), self.owner.data_label.to_string()),
        ]);
        let mut client = self.client().await?;
        let mut recovered = false;
        loop {
            let mut attempt = options.clone();
            let side = beside(&mut attempt)?;
            let result = tokio::try_join!(self.run_once(&client, cwd, (cols, rows), attempt), side);
            match result {
                Err(error)
                    if !recovered
                        && is_holder_refusal(&error)
                        && self.recover_refused_holder(&client).await? =>
                {
                    recovered = true;
                    client = self.client().await?;
                }
                result => return result.map(|(info, ())| info),
            }
        }
    }

    /// One `terminal.run` on `client`, then the attach.
    async fn run_once(
        &self,
        client: &HcClient,
        cwd: &str,
        (cols, rows): (u16, u16),
        options: OpenOptions,
    ) -> Result<TerminalInfo, TerminalError> {
        brain_holds()?;
        let record = client
            .call(
                "terminal.run",
                json!({
                    "argv": options.argv,
                    "cwd": goat2_engine_api::verbatim::plain_path(std::path::Path::new(cwd)),
                    "labels": options.labels,
                    "env": options.env,
                    "size": {"cols": cols, "rows": rows},
                    "no_parent": true,
                }),
            )
            .await?;
        let info = self.owner.info(&record).ok_or_else(|| {
            TerminalError::Core(HcError::Protocol("terminal.run lost GOAT's labels".into()))
        })?;
        self.record_persisted_session(&info);
        // The terminal exists now. An attach that fails for a passing reason (the core still
        // spawning it) leaves it to the first subscribe; only a terminal that is no longer ours fails.
        match self.attach(&info.address, cols, rows).await {
            Err(e @ TerminalError::NotOwned(_)) => Err(e),
            Ok(_) | Err(_) => Ok(info),
        }
    }

    fn tui_marker(&self, thread_id: &str) -> PathBuf {
        self.config
            .data_dir
            .join("threads")
            .join(thread_id)
            .join(".terminal-tui")
    }

    /// Remove the TUI fence marker under the thread store's write gate (review R1: a read-only
    /// store removes nothing). A marker already gone is fine; a refusal leaves it (the fence holds).
    fn remove_tui_marker(&self, thread_id: &str) -> std::io::Result<()> {
        let marker = self.tui_marker(thread_id);
        let mut removed = Err(std::io::Error::other(
            "refused by the thread store's write gate",
        ));
        let mut remove = || {
            removed = match std::fs::remove_file(&marker) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        };
        match self.thread_gate.get() {
            Some(gate) => {
                gate(thread_id, &mut remove);
            }
            None => remove(),
        }
        removed
    }

    /// Serialized by the thread actor with engine admission. The marker survives a host restart
    /// and keeps admission fenced if hc's daemon is down while its holder still runs the CLI.
    pub async fn tui_holds(&self, thread_id: &str) -> Result<bool, TerminalError> {
        let marker = self.tui_marker(thread_id);
        if !tokio::fs::try_exists(&marker)
            .await
            .map_err(|_| TerminalError::Tui("check"))?
        {
            return Ok(false);
        }
        let client = self.client().await?;
        let result = client.call(
            "terminal.list",
            json!({"labels": {LABEL_THREAD: thread_id, LABEL_DATA: &*self.owner.data_label, LABEL_ROLE: TUI_ROLE}}),
        ).await?;
        let terminals = result["terminals"]
            .as_array()
            .ok_or(TerminalError::Tui("check"))?;
        if terminals.iter().any(|record| {
            tui_record(record)
                && record["state"].as_str() == Some("live")
                && self.owner.thread_of_labels(record.get("labels")).as_deref() == Some(thread_id)
        }) {
            return Ok(true);
        }
        self.remove_tui_marker(thread_id)
            .map_err(|_| TerminalError::Tui("release"))?;
        Ok(false)
    }

    /// Called only from the thread actor, after the idle engine has shut down.
    pub async fn open_tui(
        &self,
        thread_id: &str,
        cwd: &str,
        size: (u16, u16),
        launch: crate::engine::TerminalLaunch,
    ) -> Result<TerminalInfo, TerminalError> {
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (thread_id, cwd, size, launch);
            Err(TerminalError::Tui("start"))
        }
        #[cfg(any(unix, windows))]
        {
            use super::tui::{LAUNCH_FLAG, LAUNCH_SOCKET, Relay};
            let host = match &self.launcher {
                Some(launcher) => launcher.clone(),
                None => std::env::current_exe().map_err(|_| TerminalError::Tui("start"))?,
            };
            // hc persists and lists argv: the CLI's arguments go through the relay only.
            let argv = [
                host.into_os_string(),
                LAUNCH_FLAG.into(),
                launch.program.into_os_string(),
            ]
            .into_iter()
            .map(|arg| arg.into_string().map_err(|_| TerminalError::Tui("start")))
            .collect::<Result<_, _>>()?;
            let shown = serde_json::to_string(&launch.display_args)
                .map_err(|_| TerminalError::Tui("start"))?;
            self.client().await?;
            let options = OpenOptions {
                argv,
                labels: [
                    (LABEL_ROLE.to_owned(), TUI_ROLE.to_owned()),
                    (LABEL_TUI_ARGS.to_owned(), shown),
                ]
                .into(),
                env: BTreeMap::new(),
            };
            // Always establish the fence before asking hc to spawn. If delivery is uncertain,
            // the next admission confirms the terminal state with hc before releasing the fence.
            self.create_tui_marker(thread_id)
                .map_err(|_| TerminalError::Tui("reserve"))?;
            // A relay per attempt, bound when the attempt starts: its handshake deadline never runs
            // across a core restart (a refused attempt drops its relay; the launcher never ran).
            self.open_with_beside(thread_id, cwd, size, options, |attempt| {
                let relay = Relay::bind().map_err(|_| TerminalError::Tui("start"))?;
                attempt.env.insert(
                    LAUNCH_SOCKET.to_owned(),
                    relay.socket.to_string_lossy().into_owned(),
                );
                let (args, env) = (launch.args.clone(), launch.env.clone());
                Ok(async move {
                    relay
                        .send(args, env)
                        .await
                        .map_err(|_| TerminalError::Tui("start"))
                })
            })
            .await
        }
    }

    /// [`Self::open`] once per `client_request_id`: a repeat with the same arguments gets the first
    /// result (and `true`: deduped), with other arguments [`TerminalError::IdempotencyConflict`].
    /// `env` is set in the terminal's shell; it is not part of the request's identity (the host
    /// derives it, the client never sends it) and is never logged.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_once(
        &self,
        client_request_id: &str,
        thread_id: &str,
        cwd: &str,
        argv: Vec<String>,
        env: BTreeMap<String, String>,
        cols: u16,
        rows: u16,
    ) -> Result<(TerminalInfo, bool), TerminalError> {
        let args = serde_json::to_string(&json!([thread_id, cwd, argv, cols, rows])).expect("json");
        let (cell, repeat) = self.request_cell(client_request_id, args)?;
        let result = cell
            .get_or_init(|| async {
                check_cwd(cwd).await?;
                self.open_with(
                    thread_id,
                    cwd,
                    (cols, rows),
                    OpenOptions {
                        argv,
                        env,
                        ..Default::default()
                    },
                )
                .await
            })
            .await
            .clone();
        result.map(|info| (info, repeat))
    }

    /// One cell per clientRequestId (open and restart share them): a repeat with the same arguments
    /// waits for the first and gets `true`, other arguments are a conflict; other requests run alongside.
    fn request_cell(
        &self,
        client_request_id: &str,
        args: String,
    ) -> Result<(OpenCell, bool), TerminalError> {
        let mut opens = self.opens.lock().expect("opens");
        match opens.iter().find(|(k, _, _)| k == client_request_id) {
            Some((_, first_args, _)) if *first_args != args => {
                Err(TerminalError::IdempotencyConflict)
            }
            Some((_, _, cell)) => Ok((cell.clone(), true)),
            None => {
                if opens.len() >= 256 {
                    opens.pop_front();
                }
                let cell = Arc::new(tokio::sync::OnceCell::new());
                opens.push_back((client_request_id.to_string(), args, cell.clone()));
                Ok((cell, false))
            }
        }
    }

    /// [`Self::restart`] once per `client_request_id`, as [`Self::open_once`]. As there, the
    /// environment (`env_for`, from the terminal's thread) is not part of the request's identity.
    pub async fn restart_once(
        &self,
        client_request_id: &str,
        address: &str,
        cols: u16,
        rows: u16,
        env_for: impl FnOnce(&str) -> BTreeMap<String, String>,
    ) -> Result<(TerminalInfo, bool), TerminalError> {
        self.restart_once_in_cwd(client_request_id, address, cols, rows, None, env_for)
            .await
    }

    pub async fn restart_once_in_cwd(
        &self,
        client_request_id: &str,
        address: &str,
        cols: u16,
        rows: u16,
        cwd_override: Option<&str>,
        env_for: impl FnOnce(&str) -> BTreeMap<String, String>,
    ) -> Result<(TerminalInfo, bool), TerminalError> {
        let args = serde_json::to_string(&json!(["restart", address, cols, rows])).expect("json");
        let (cell, repeat) = self.request_cell(client_request_id, args)?;
        let result = cell
            .get_or_init(|| self.restart_in_cwd(address, cols, rows, cwd_override, env_for))
            .await
            .clone();
        result.map(|info| (info, repeat))
    }

    /// v1 `terminal.restart` (Manager.ts:2794-2884 @ 916b5ccc1b2): checks the folder (v1
    /// assertValidCwd, :2803), ends the program of a terminal this host owns, live or ended, and starts
    /// it again in the same folder with the same arguments and labels at `cols`x`rows`, with empty
    /// history (v1 clears it, :2863). herdr-core cannot respawn a terminal in place and never reuses an
    /// address, so the old terminal is removed (as `close`) and the new one has a new address; views
    /// of the old one get its `killed` end. A session's terminal hand-off is refused: its CLI
    /// arguments went through a one-time relay. `env_for` gets the terminal's thread and returns
    /// the environment of the new run (the drawer's project variables, as `terminal_open` sets them).
    pub async fn restart(
        &self,
        address: &str,
        cols: u16,
        rows: u16,
        env_for: impl FnOnce(&str) -> BTreeMap<String, String>,
    ) -> Result<TerminalInfo, TerminalError> {
        self.restart_in_cwd(address, cols, rows, None, env_for)
            .await
    }

    async fn restart_in_cwd(
        &self,
        address: &str,
        cols: u16,
        rows: u16,
        cwd_override: Option<&str>,
        env_for: impl FnOnce(&str) -> BTreeMap<String, String>,
    ) -> Result<TerminalInfo, TerminalError> {
        check_address(address)?;
        let client = self.client().await?;
        let record = client
            .call("terminal.get", json!({"terminal": address}))
            .await?;
        let info = match self.owner.info(&record) {
            Some(info) if info.address == address => info,
            _ => return Err(TerminalError::NotOwned(address.to_string())),
        };
        if tui_record(&record) {
            return Err(TerminalError::NotRestartable(address.to_string()));
        }
        let target_cwd = cwd_override.unwrap_or(&info.cwd);
        check_cwd(target_cwd).await?;
        brain_holds()?;
        self.close(address).await?;
        // Every label is copied, GOAT's own owner labels (thread, data folder) included on purpose:
        // the new terminal belongs to the same thread and GOAT, and open_with sets them again anyway.
        let labels = record["labels"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
            .collect();
        let options = OpenOptions {
            argv: info.argv,
            labels,
            env: env_for(&info.thread_id),
        };
        self.open_with(&info.thread_id, target_cwd, (cols, rows), options)
            .await
            .map_err(|e| TerminalError::RestartFailed(address.to_string(), Box::new(e)))
    }

    /// This host's terminals for a thread, live and finished.
    pub async fn list(&self, thread_id: &str) -> Result<Vec<TerminalInfo>, TerminalError> {
        let client = self.client().await?;
        let result = client
            .call(
                "terminal.list",
                json!({"all": true, "labels": {LABEL_THREAD: thread_id, LABEL_DATA: &*self.owner.data_label}}),
            )
            .await?;
        // The core filters by labels; check again so a core that does not still never hands out others.
        Ok(result
            .get("terminals")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|r| self.owner.info(r))
            .filter(|t| t.thread_id == thread_id)
            .collect())
    }

    fn registered(&self, address: &str) -> Option<Arc<Attached>> {
        self.registry
            .lock()
            .expect("registry")
            .attached
            .get(address)
            .filter(|a| a.ready.load(Ordering::Acquire))
            .cloned()
    }

    /// The attach for a terminal: the live one, else a new one (new epoch). An ended attach is reused
    /// only while the core says the terminal is not live; its buffer stays readable.
    async fn attach(
        &self,
        address: &str,
        cols: u16,
        rows: u16,
    ) -> Result<Arc<Attached>, TerminalError> {
        check_address(address)?;
        let client = self.client().await?;
        // Ownership is checked on every subscribe, not only on the first attach.
        let info = match self.owned_record(&client, address).await {
            Ok(info) => Some(info),
            Err(TerminalError::Core(HcError::Rpc { kind, .. })) if kind == "not_found" => None,
            Err(e) => {
                if matches!(e, TerminalError::NotOwned(_)) {
                    self.registry.lock().expect("registry").revoke(address);
                }
                return Err(e);
            }
        };
        if let Some(found) = self.registered(address) {
            // The core can close a stream while the terminal lives on (a kept terminal whose program
            // was lost gets a new shell; a remote relay that cannot resume; a lost connection): attach
            // again whenever the core says the terminal is live.
            let live = info.as_ref().is_some_and(|i| i.live);
            if found.exited().is_none() || !live {
                return Ok(found);
            }
        }
        let Some(info) = info else {
            return Err(TerminalError::Core(HcError::Rpc {
                kind: "not_found".into(),
                message: format!("no terminal {address}"),
                hint: None,
            }));
        };
        // The attach runs in its own task so a cancelled caller never strands a core channel.
        let task = tokio::spawn(attach_task(AttachTask {
            client,
            address: address.to_string(),
            thread_id: info.thread_id,
            cwd: info.cwd,
            cols,
            rows,
            owner: self.owner.clone(),
            registry: self.registry.clone(),
            attaching: self.attaching.clone(),
            epoch: self.next_epoch.fetch_add(1, Ordering::Relaxed),
            history_lines: self.config.history_lines,
            history_bytes: self.config.history_bytes,
        }));
        task.await
            .map_err(|e| TerminalError::Core(HcError::Protocol(format!("attach task: {e}"))))?
    }

    /// Attaches if needed, then the buffered output from `from` (the retained start when `None` or when
    /// the cursor belongs to another attach, up to `max_bytes`) and the live events after it, taken
    /// together so nothing is missed or repeated.
    pub async fn subscribe(
        &self,
        address: &str,
        from: Option<TerminalCursor>,
        max_bytes: usize,
        cols: u16,
        rows: u16,
    ) -> Result<Subscription, TerminalError> {
        let attached = self.attach(address, cols, rows).await?;
        let state = attached.state.lock().expect("terminal state");
        Ok(Subscription {
            read: attached.read_locked(&state, from, max_bytes),
            exited: state.exited.clone(),
            events: attached.events.subscribe(),
            grid: state.grid_now(),
            attach: AttachHandle(attached.clone()),
        })
    }

    /// The core's record of a terminal this host owns.
    pub async fn record(&self, address: &str) -> Result<TerminalInfo, TerminalError> {
        let client = self.client().await?;
        self.owned_record(&client, address).await
    }

    /// More buffered output from a cursor (after a lagged subscription, or a large replay).
    pub fn read(
        &self,
        address: &str,
        from: Option<TerminalCursor>,
        max_bytes: usize,
    ) -> Result<TerminalRead, TerminalError> {
        let attached = self
            .registered(address)
            .ok_or_else(|| TerminalError::NotAttached(address.to_string()))?;
        Ok(attached.read(from, max_bytes))
    }

    /// Read buffered output for MCP `terminal.read` without resizing an already-attached terminal
    /// (attaches with the terminal's current dimensions only when not yet attached), returning the
    /// read plus the buffer's current end position.
    pub async fn read_for_mcp(
        &self,
        address: &str,
        from: Option<TerminalCursor>,
        max_bytes: usize,
        cols: u16,
        rows: u16,
    ) -> Result<(TerminalRead, u64), TerminalError> {
        let attached = match self.registered(address) {
            Some(attached) => attached,
            None => self.attach(address, cols.max(1), rows.max(1)).await?,
        };
        let state = attached.state.lock().expect("terminal state");
        let end_position = state.history.position();
        Ok((attached.read_locked(&state, from, max_bytes), end_position))
    }

    /// Send bytes to an agent-owned terminal (attaching at its current dimensions if needed).
    pub async fn write_for_mcp(
        &self,
        address: &str,
        bytes: &[u8],
        cols: u16,
        rows: u16,
    ) -> Result<(), TerminalError> {
        let attached = match self.registered(address) {
            Some(attached) => attached,
            None => self.attach(address, cols.max(1), rows.max(1)).await?,
        };
        if attached.revoked.load(Ordering::Acquire) {
            return Err(TerminalError::NotOwned(address.to_string()));
        }
        if attached.exited().is_some() {
            return Err(TerminalError::Ended(address.to_string()));
        }
        brain_holds()?;
        attached.client.send_input(attached.channel, bytes).await?;
        Ok(())
    }

    /// v1 `terminal.clear` (Manager.ts:2762-2789 @ 916b5ccc1b2): a terminal this host owns, live or
    /// ended, drops its buffered output, as v1's history.clear() (positions from 0, a new generation:
    /// here a new cursor epoch, so every view and every older cursor reads a reset). Nothing reaches
    /// the program, as in v1. herdr-core keeps its own scrollback: an attach made later (a host
    /// restart, a lost core connection) paints that again.
    pub async fn clear(&self, address: &str) -> Result<(), TerminalError> {
        let client = self.client().await?;
        self.owned_record(&client, address).await?;
        brain_holds()?;
        {
            let mut gens = self.generations.lock().expect("generations");
            let entry = gens.entry(address.to_owned()).or_insert(0);
            *entry = entry.saturating_add(1);
        }
        if let Some(attached) = self.registered(address) {
            let mut state = attached.state.lock().expect("terminal state");
            state.history.clear();
            state.epoch = self.next_epoch.fetch_add(1, Ordering::Relaxed);
            let at = TerminalCursor {
                epoch: state.epoch,
                position: state.history.position(),
            };
            let _ = attached.events.send(TerminalEvent::Cleared { at });
        }
        Ok(())
    }

    fn live(&self, address: &str) -> Result<Arc<Attached>, TerminalError> {
        let attached = self
            .registered(address)
            .filter(|a| !a.revoked.load(Ordering::Acquire))
            .ok_or_else(|| TerminalError::NotAttached(address.to_string()))?;
        if attached.exited().is_some() {
            return Err(TerminalError::Ended(address.to_string()));
        }
        Ok(attached)
    }

    /// Keys or pasted text (terminal-encoded bytes) for an attached terminal.
    pub async fn write(&self, address: &str, bytes: &[u8]) -> Result<(), TerminalError> {
        let attached = self.live(address)?;
        attached.client.send_input(attached.channel, bytes).await?;
        Ok(())
    }

    pub async fn write_guarded(
        &self,
        address: &str,
        bytes: &[u8],
        allow: super::client::FrameGuard,
    ) -> Result<(), TerminalError> {
        if !allow() {
            return Ok(());
        }
        let attached = self.live(address)?;
        attached
            .client
            .send_input_guarded(attached.channel, bytes, Some(allow))
            .await?;
        Ok(())
    }

    pub async fn resize(&self, address: &str, cols: u16, rows: u16) -> Result<(), TerminalError> {
        let attached = self.live(address)?;
        queue_resize_frame(attached, (cols, rows), None).await
    }

    pub async fn resize_guarded(
        &self,
        address: &str,
        cols: u16,
        rows: u16,
        allow: super::client::FrameGuard,
    ) -> Result<(), TerminalError> {
        if !allow() {
            return Ok(());
        }
        let attached = self.live(address)?;
        queue_resize_frame(attached, (cols, rows), Some(allow)).await
    }

    /// A person closed a terminal this host owns: ends its program, then removes its record and
    /// history from the core (`terminal.rm`, hc 0.1.22) and drops this host's buffer of it, as the
    /// lifted close dialog says ("stops the running process and clears its history"). Any other
    /// terminal is refused before anything is sent. A terminal that ended on its own stays readable
    /// until a person closes it.
    pub async fn close(&self, address: &str) -> Result<(), TerminalError> {
        let client = self.client().await?;
        self.close_with_client(&client, address).await
    }

    async fn close_with_client(
        &self,
        client: &HcClient,
        address: &str,
    ) -> Result<(), TerminalError> {
        let info = match self.owned_record(client, address).await {
            Ok(info) => info,
            // Already removed (a resent close, or another view closed it first): nothing is left to end.
            Err(TerminalError::Core(HcError::Rpc { kind, .. })) if kind == "not_found" => {
                self.registry.lock().expect("registry").forget(address);
                self.generations
                    .lock()
                    .expect("generations")
                    .remove(address);
                self.forget_persisted_sessions(|s| s.address == address);
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        brain_holds()?;
        if info.live {
            // herdr-core has no conditional kill: a relabel between this check and the kill (same
            // terminal, ids are never reused) is still killed. Narrow, and only the person relabelling
            // a GOAT terminal at that instant can hit it.
            match client
                .call("terminal.kill", json!({"terminal": info.address}))
                .await
            {
                Ok(_) => {}
                // Removed since the lookup (a concurrent close, or a resend arriving mid-close):
                // nothing is left to end or remove.
                Err(HcError::Rpc { kind, .. }) if kind == "not_found" => {
                    self.registry
                        .lock()
                        .expect("registry")
                        .forget(&info.address);
                    self.generations
                        .lock()
                        .expect("generations")
                        .remove(&info.address);
                    self.forget_persisted_sessions(|s| s.address == info.address);
                    return Ok(());
                }
                Err(e) => return Err(e.into()),
            }
        }
        match client
            .call("terminal.rm", json!({"terminal": info.address}))
            .await
        {
            Ok(_) => {}
            // Already removed (another view closed it first).
            Err(HcError::Rpc { kind, .. }) if kind == "not_found" => {}
            // The program was already ended: a removal refused at the brain deadline leaves the
            // close half done, which is reported as such (never as nothing done).
            Err(HcError::BrainDeadline) if info.live => {
                return Err(TerminalError::Core(HcError::LateWrite));
            }
            Err(e) => return Err(e.into()),
        }
        self.registry
            .lock()
            .expect("registry")
            .forget(&info.address);
        self.generations
            .lock()
            .expect("generations")
            .remove(&info.address);
        self.forget_persisted_sessions(|s| s.address == info.address);
        Ok(())
    }

    /// Ends and removes every terminal of a thread (live and finished) and clears all local
    /// tracking state, without starting a stopped herdr-core daemon (used when a thread is
    /// deleted or archived). Bounded by a 5 s daemon timeout so a wedged daemon never stalls
    /// cleanup tasks indefinitely; local state is always cleared even on connect/RPC/timeout errors.
    pub async fn close_thread(&self, thread_id: &str) -> Result<(), TerminalError> {
        const CLOSE_THREAD_TIMEOUT: Duration = Duration::from_secs(5);
        self.close_thread_with_timeout(thread_id, CLOSE_THREAD_TIMEOUT)
            .await
    }

    pub async fn close_thread_with_timeout(
        &self,
        thread_id: &str,
        timeout: Duration,
    ) -> Result<(), TerminalError> {
        let mut first_error: Option<TerminalError> = None;
        let daemon_close = async {
            match self.try_existing_client().await {
                Ok(Some(client)) => {
                    match client
                        .call(
                            "terminal.list",
                            json!({"all": true, "labels": {LABEL_THREAD: thread_id, LABEL_DATA: &*self.owner.data_label}}),
                        )
                        .await
                    {
                        Ok(result) => {
                            let terminals: Vec<TerminalInfo> = result
                                .get("terminals")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .filter_map(|r| self.owner.info(r))
                                .filter(|t| t.thread_id == thread_id)
                                .collect();
                            for terminal in terminals {
                                if let Err(err) =
                                    self.close_with_client(&client, &terminal.address).await
                                    && !matches!(
                                        &err,
                                        TerminalError::Core(HcError::Rpc { kind, .. })
                                            if kind == "not_found"
                                    )
                                    && first_error.is_none()
                                {
                                    first_error = Some(err);
                                }
                            }
                        }
                        Err(err) => {
                            first_error = Some(err.into());
                        }
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    first_error = Some(err.into());
                }
            }
        };
        if tokio::time::timeout(timeout, daemon_close).await.is_err() && first_error.is_none() {
            first_error = Some(TerminalError::Core(HcError::Unavailable(
                "terminal daemon timed out while closing thread terminals".into(),
            )));
        }
        // Always clear any lingering local registry, generation, and open-dedupe entries for this thread.
        let forgotten = self
            .registry
            .lock()
            .expect("registry")
            .forget_thread(thread_id);
        if !forgotten.is_empty() {
            let mut gens = self.generations.lock().expect("generations");
            for address in &forgotten {
                gens.remove(address);
            }
        }
        self.opens.lock().expect("opens").retain(|(_, args, cell)| {
            let matches_info = cell
                .get()
                .and_then(|r| r.as_ref().ok())
                .is_some_and(|info| info.thread_id == thread_id);
            let matches_open_args = serde_json::from_str::<Value>(args)
                .ok()
                .and_then(|v| {
                    v.as_array()
                        .and_then(|a| a.first())
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .is_some_and(|first| first == thread_id);
            !(matches_info || matches_open_args)
        });
        match first_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// The terminals whose `cwd` is equal to or inside `root` (component boundary), without spawning
    /// a stopped `herdr-core` daemon (none running: none). The daemon is one per user, shared by
    /// every GOAT server of every data folder and by the person's own terminals, so the ones this host
    /// does not own are counted too (GOAT 1 #3690: a folder set aside takes all of their shells along).
    pub async fn terminals_under_path(&self, root: &Path) -> Result<UnderPath, TerminalError> {
        let norm_root = normalize_path_for_match(root);
        let mut under = UnderPath::default();
        let Some(client) = self.try_existing_client().await? else {
            return Ok(under);
        };
        let result = client.call("terminal.list", json!({"all": true})).await?;
        for record in result
            .get("terminals")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let cwd = record
                .get("cwd")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !cwd_within_normalized(cwd, &norm_root) {
                continue;
            }
            match self.owner.info(record) {
                Some(info) => under.own.push(info),
                None if record.get("state").and_then(Value::as_str) == Some("live") => {
                    under.others_live += 1;
                }
                None => {}
            }
        }
        Ok(under)
    }

    /// The folders of every live terminal in the per-user core, this host's or not, read once for
    /// a storage cleanup pass (GOAT 1 `storageCleanup.ts` `hasTerminal` :537-547 @ `905c3e48af9`)
    /// without starting a stopped core (none running: none open). Unread within 5 s: unknown.
    /// Every state but `finished` counts (GOAT 1 keeps `starting` too); a list without its
    /// terminals is unknown, and paths are resolved off the async workers.
    pub async fn open_terminals(&self) -> OpenTerminals {
        const LIST_TIMEOUT: Duration = Duration::from_secs(5);
        let read = async {
            let Some(client) = self.try_existing_client().await? else {
                return Ok::<_, TerminalError>(Vec::new());
            };
            let result = client
                .call_within("terminal.list", json!({"all": true}), LIST_TIMEOUT)
                .await?;
            let list = result
                .get("terminals")
                .and_then(Value::as_array)
                .ok_or_else(|| HcError::Protocol("terminal.list without its terminals".into()))?;
            Ok(list
                .iter()
                .filter(|r| r.get("state").and_then(Value::as_str) != Some("finished"))
                .filter_map(|r| r.get("cwd").and_then(Value::as_str))
                .filter(|cwd| !cwd.is_empty())
                .map(str::to_owned)
                .collect())
        };
        let cwds = match tokio::time::timeout(LIST_TIMEOUT, read).await {
            Ok(Ok(cwds)) => cwds,
            Ok(Err(error)) => {
                tracing::warn!(%error, "could not list open terminals for storage cleanup");
                return OpenTerminals(None);
            }
            Err(_) => return OpenTerminals(None),
        };
        let resolve = tokio::task::spawn_blocking(move || {
            cwds.iter()
                .map(|cwd| normalize_path_for_match(Path::new(cwd)))
                .collect::<Vec<_>>()
        });
        match tokio::time::timeout(LIST_TIMEOUT, resolve).await {
            Ok(Ok(folders)) => OpenTerminals(Some(folders)),
            _ => OpenTerminals(None),
        }
    }

    /// Ends and removes every terminal owned by this host whose `cwd` is equal to or inside `root`
    /// (component-boundary matched), without ever spawning a stopped `herdr-core` daemon. Used when
    /// a worktree is removed so active shells inside it are reaped before directory removal.
    pub async fn close_under_path(&self, root: &Path) -> Result<usize, TerminalError> {
        const CLOSE_PATH_TIMEOUT: Duration = Duration::from_secs(5);
        self.close_under_path_with_timeout(root, CLOSE_PATH_TIMEOUT)
            .await
    }

    pub async fn close_under_path_with_timeout(
        &self,
        root: &Path,
        timeout: Duration,
    ) -> Result<usize, TerminalError> {
        if root.as_os_str().is_empty() {
            return Ok(0);
        }
        let norm_root = normalize_path_for_match(root);
        let mut first_error: Option<TerminalError> = None;
        let mut closed = 0usize;
        let daemon_close = async {
            match self.try_existing_client().await {
                Ok(Some(client)) => {
                    match client
                        .call(
                            "terminal.list",
                            json!({"all": true, "labels": {LABEL_DATA: &*self.owner.data_label}}),
                        )
                        .await
                    {
                        Ok(result) => {
                            let terminals: Vec<TerminalInfo> = result
                                .get("terminals")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .filter_map(|r| self.owner.info(r))
                                .filter(|t| cwd_within_normalized(&t.cwd, &norm_root))
                                .collect();
                            for terminal in terminals {
                                match self.close_with_client(&client, &terminal.address).await {
                                    Ok(()) => closed += 1,
                                    Err(TerminalError::Core(HcError::Rpc { kind, .. }))
                                        if kind == "not_found" => {}
                                    Err(err) => {
                                        if first_error.is_none() {
                                            first_error = Some(err);
                                        }
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            first_error = Some(err.into());
                        }
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    first_error = Some(err.into());
                }
            }
        };
        if tokio::time::timeout(timeout, daemon_close).await.is_err() && first_error.is_none() {
            first_error = Some(TerminalError::Core(HcError::Unavailable(
                "terminal daemon timed out while closing worktree terminals".into(),
            )));
        }
        // Always clear lingering local state for terminals under `root` even on daemon errors.
        let forgotten = self
            .registry
            .lock()
            .expect("registry")
            .forget_where(|attached| cwd_within_normalized(&attached.cwd, &norm_root));
        if !forgotten.is_empty() {
            let mut gens = self.generations.lock().expect("generations");
            for address in &forgotten {
                gens.remove(address);
            }
        }
        self.opens.lock().expect("opens").retain(|(_, args, cell)| {
            let matches_info = cell
                .get()
                .and_then(|r| r.as_ref().ok())
                .is_some_and(|info| cwd_within_normalized(&info.cwd, &norm_root));
            let matches_open_args = serde_json::from_str::<Value>(args)
                .ok()
                .and_then(|v| {
                    let arr = v.as_array()?;
                    // `open_once` stores `[thread_id, cwd, argv, cols, rows]`, while `restart_once`
                    // stores `["restart", address, cols, rows]`.
                    if arr.len() == 5 {
                        arr.get(1).and_then(Value::as_str).map(str::to_owned)
                    } else {
                        None
                    }
                })
                .is_some_and(|cwd| cwd_within_normalized(&cwd, &norm_root));
            !(matches_info || matches_open_args)
        });
        match first_error {
            Some(err) => Err(err),
            None => Ok(closed),
        }
    }

    fn sessions_file(&self) -> PathBuf {
        self.config.data_dir.join(SESSIONS_FILE)
    }

    /// True when `<data_dir>/terminal-sessions.json` records at least one prior terminal session
    /// (or exists with unreadable contents, failing safe so startup runs a cleanup sweep).
    pub fn has_persisted_sessions(&self) -> bool {
        let _guard = self
            .sessions_file_lock
            .lock()
            .expect("terminal sessions file");
        let path = self.sessions_file();
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Vec<PersistedTerminal>>(&bytes) {
                Ok(list) => !list.is_empty(),
                Err(_) => true,
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(_) => true,
        }
    }

    fn read_persisted_sessions_locked(&self) -> Vec<PersistedTerminal> {
        let Ok(bytes) = std::fs::read(self.sessions_file()) else {
            return Vec::new();
        };
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    fn write_persisted_sessions_locked(&self, entries: &[PersistedTerminal]) {
        let path = self.sessions_file();
        if entries.is_empty() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        if !self.config.data_dir.is_dir() {
            return;
        }
        let Ok(bytes) = serde_json::to_vec_pretty(entries) else {
            return;
        };
        let tmp = self.config.data_dir.join(format!(
            "{SESSIONS_FILE}.tmp.{}.{}",
            std::process::id(),
            self.next_epoch.fetch_add(1, Ordering::Relaxed)
        ));
        if std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    fn record_persisted_session(&self, info: &TerminalInfo) {
        if !self.config.data_dir.is_dir() {
            return;
        }
        let _guard = self
            .sessions_file_lock
            .lock()
            .expect("terminal sessions file");
        let mut entries = self.read_persisted_sessions_locked();
        let entry = PersistedTerminal {
            address: info.address.clone(),
            thread_id: info.thread_id.clone(),
            cwd: info.cwd.clone(),
        };
        if let Some(slot) = entries.iter_mut().find(|e| e.address == entry.address) {
            *slot = entry;
        } else {
            entries.push(entry);
        }
        self.write_persisted_sessions_locked(&entries);
    }

    fn forget_persisted_sessions(&self, should_remove: impl Fn(&PersistedTerminal) -> bool) {
        let _guard = self
            .sessions_file_lock
            .lock()
            .expect("terminal sessions file");
        let path = self.sessions_file();
        if !path.exists() {
            return;
        }
        let mut entries = self.read_persisted_sessions_locked();
        let before = entries.len();
        entries.retain(|e| !should_remove(e));
        if entries.len() != before || entries.is_empty() {
            self.write_persisted_sessions_locked(&entries);
        }
    }

    fn persisted_session_addresses(&self) -> HashSet<String> {
        let _guard = self
            .sessions_file_lock
            .lock()
            .expect("terminal sessions file");
        self.read_persisted_sessions_locked()
            .into_iter()
            .map(|e| e.address)
            .collect()
    }

    /// Reconcile `terminal-sessions.json` after an orphan sweep without clobbering terminals
    /// opened concurrently while the sweep was in flight:
    /// - Confirmed-reaped addresses are always removed.
    /// - Pre-sweep entries (`pre_sweep_addresses`) stay only if still present in `kept`.
    /// - Entries opened after the sweep began (`!pre_sweep_addresses.contains(&e.address)`) are
    ///   preserved intact.
    /// - Any owned `kept` terminal not yet persisted is upserted.
    fn reconcile_persisted_sessions(
        &self,
        pre_sweep_addresses: &HashSet<String>,
        reaped_addresses: &HashSet<String>,
        kept: &[TerminalInfo],
    ) {
        let _guard = self
            .sessions_file_lock
            .lock()
            .expect("terminal sessions file");
        let kept_set: HashSet<&str> = kept.iter().map(|t| t.address.as_str()).collect();
        let mut entries = self.read_persisted_sessions_locked();
        entries.retain(|e| {
            if reaped_addresses.contains(&e.address) {
                return false;
            }
            kept_set.contains(e.address.as_str()) || !pre_sweep_addresses.contains(&e.address)
        });
        for terminal in kept {
            let updated = PersistedTerminal {
                address: terminal.address.clone(),
                thread_id: terminal.thread_id.clone(),
                cwd: terminal.cwd.clone(),
            };
            if let Some(slot) = entries.iter_mut().find(|e| e.address == updated.address) {
                *slot = updated;
            } else {
                entries.push(updated);
            }
        }
        self.write_persisted_sessions_locked(&entries);
    }

    /// Reaps terminals owned by this host (`goat2.data=<this host's data_dir>` + `goat2.thread`)
    /// left orphaned in `herdr-core` across a host restart or crash:
    /// - any owned terminal whose thread no longer exists or is archived (`!is_live_thread(tid)`),
    /// - any owned terminal whose `cwd` points inside this host's managed `worktrees/` directory
    ///   at a folder that no longer exists on disk.
    ///
    /// Never spawns a stopped `herdr-core` daemon, never touches terminals without this host's exact
    /// ownership labels, cleans up stale persisted session metadata without clobbering concurrent
    /// opens, and is bounded by a timeout so a wedged daemon never stalls startup.
    pub async fn reap_orphan_terminals(
        &self,
        is_live_thread: impl Fn(&str) -> bool,
    ) -> Result<usize, TerminalError> {
        const REAP_ORPHANS_TIMEOUT: Duration = Duration::from_secs(5);
        self.reap_orphan_terminals_with_timeout(is_live_thread, REAP_ORPHANS_TIMEOUT)
            .await
    }

    pub async fn reap_orphan_terminals_with_timeout(
        &self,
        is_live_thread: impl Fn(&str) -> bool,
        timeout: Duration,
    ) -> Result<usize, TerminalError> {
        let managed_worktrees_root =
            normalize_path_for_match(&self.config.data_dir.join("worktrees"));
        let pre_sweep_addresses = self.persisted_session_addresses();
        let mut first_error: Option<TerminalError> = None;
        let mut reaped = 0usize;
        let daemon_reap = async {
            match self.try_existing_client().await {
                Ok(Some(client)) => {
                    match client
                        .call(
                            "terminal.list",
                            json!({"all": true, "labels": {LABEL_DATA: &*self.owner.data_label}}),
                        )
                        .await
                    {
                        Ok(result) => {
                            // Strictly filter via `self.owner.info` so we never touch foreign or
                            // unlabelled terminals. Evaluate `is_live_thread` after listing so
                            // threads created concurrently after startup are never misclassified.
                            let owned: Vec<TerminalInfo> = result
                                .get("terminals")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .filter_map(|r| self.owner.info(r))
                                .collect();
                            let mut kept = Vec::new();
                            let mut orphans = Vec::new();
                            for terminal in owned {
                                let orphan = !is_live_thread(&terminal.thread_id)
                                    || is_missing_managed_worktree(
                                        &terminal.cwd,
                                        &managed_worktrees_root,
                                    );
                                if orphan {
                                    orphans.push(terminal);
                                } else {
                                    kept.push(terminal);
                                }
                            }
                            let mut reaped_addresses = HashSet::new();
                            for terminal in orphans {
                                match self.close_with_client(&client, &terminal.address).await {
                                    Ok(()) => {
                                        reaped += 1;
                                        reaped_addresses.insert(terminal.address.clone());
                                        if terminal.is_tui && !is_live_thread(&terminal.thread_id) {
                                            let _ = self.remove_tui_marker(&terminal.thread_id);
                                        }
                                    }
                                    Err(TerminalError::Core(HcError::Rpc { kind, .. }))
                                        if kind == "not_found" =>
                                    {
                                        reaped_addresses.insert(terminal.address);
                                    }
                                    Err(err) => {
                                        if first_error.is_none() {
                                            first_error = Some(err);
                                        }
                                        kept.push(terminal);
                                    }
                                }
                            }
                            self.reconcile_persisted_sessions(
                                &pre_sweep_addresses,
                                &reaped_addresses,
                                &kept,
                            );
                        }
                        Err(err) => {
                            first_error = Some(err.into());
                        }
                    }
                }
                Ok(None) => {
                    // No daemon is listening (e.g. after reboot): prune stale pre-sweep entries
                    // without dropping anything opened concurrently.
                    self.reconcile_persisted_sessions(&pre_sweep_addresses, &HashSet::new(), &[]);
                }
                Err(err) => {
                    first_error = Some(err.into());
                }
            }
        };
        if tokio::time::timeout(timeout, daemon_reap).await.is_err() && first_error.is_none() {
            first_error = Some(TerminalError::Core(HcError::Unavailable(
                "terminal daemon timed out while reaping orphan terminals".into(),
            )));
        }
        let forgotten = self
            .registry
            .lock()
            .expect("registry")
            .forget_where(|attached| {
                !is_live_thread(&attached.thread_id)
                    || is_missing_managed_worktree(&attached.cwd, &managed_worktrees_root)
            });
        if !forgotten.is_empty() {
            let mut gens = self.generations.lock().expect("generations");
            for address in &forgotten {
                gens.remove(address);
            }
        }
        match first_error {
            Some(err) => Err(err),
            None => Ok(reaped),
        }
    }
}

/// Normalize `path` for directory-boundary matching: canonicalizes `path` (or its deepest existing
/// ancestor when the folder or a child directory was already deleted) and resolves `.` / `..`
/// components on any non-existent suffix so component-wise `Path::starts_with` works across
/// symlinked roots without ever matching sibling prefixes like `/foo/bar-baz` against `/foo/bar`.
pub fn normalize_path_for_match(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path;
    let base = loop {
        if let Ok(canon) = std::fs::canonicalize(cur) {
            break Some(canon);
        }
        let Some(name) = cur.file_name() else {
            break None;
        };
        suffix.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break None;
        };
        cur = parent;
    };
    let mut out = base.unwrap_or_else(|| cur.to_path_buf());
    for part in suffix.into_iter().rev() {
        if part == "." {
            continue;
        }
        if part == ".." {
            out.pop();
        } else {
            out.push(part);
        }
    }
    out
}

fn cwd_within_normalized(cwd: &str, norm_root: &Path) -> bool {
    if cwd.is_empty() || norm_root.as_os_str().is_empty() {
        return false;
    }
    normalize_path_for_match(Path::new(cwd)).starts_with(norm_root)
}

/// True when `candidate` is equal to or strictly inside `root` by path component boundary.
#[cfg(test)]
pub fn path_within(candidate: &Path, root: &Path) -> bool {
    if candidate.as_os_str().is_empty() || root.as_os_str().is_empty() {
        return false;
    }
    normalize_path_for_match(candidate).starts_with(normalize_path_for_match(root))
}

fn is_missing_managed_worktree(cwd: &str, managed_worktrees_root: &Path) -> bool {
    if cwd.is_empty() {
        return false;
    }
    let path = Path::new(cwd);
    if path.exists() {
        return false;
    }
    let norm = normalize_path_for_match(path);
    norm != managed_worktrees_root && norm.starts_with(managed_worktrees_root)
}

struct AttachTask {
    client: HcClient,
    address: String,
    thread_id: String,
    cwd: String,
    cols: u16,
    rows: u16,
    owner: Owner,
    registry: Arc<Mutex<Registry>>,
    attaching: Arc<tokio::sync::Mutex<()>>,
    epoch: u64,
    history_lines: usize,
    history_bytes: usize,
}

async fn attach_task(t: AttachTask) -> Result<Arc<Attached>, TerminalError> {
    let _one_at_a_time = t.attaching.lock().await;
    if let Some(found) = t
        .registry
        .lock()
        .expect("registry")
        .attached
        .get(&t.address)
        && found.exited().is_none()
    {
        return Ok(found.clone());
    }
    // resize_notifications: the core tells this viewer the grid others set, so `resize` knows the real size.
    let reply = match t
        .client
        .call(
            "terminal.attach",
            json!({"terminal": t.address, "cols": t.cols, "rows": t.rows, "history": ATTACH_HISTORY_LINES,
                "resize_notifications": true}),
        )
        .await
    {
        Ok(reply) => reply,
        // A kept terminal between its lost program and the new shell ("retry after the restarted
        // event"): the ended attach and its last output stand until the core says `restarted`.
        Err(HcError::Rpc { kind, .. })
            if kind == "unavailable"
                && let Some(ended) = t.registry.lock().expect("registry").attached.get(&t.address).cloned() =>
        {
            return Ok(ended);
        }
        Err(e) => return Err(e.into()),
    };
    let channel = reply
        .get("channel")
        .and_then(Value::as_u64)
        .and_then(|c| u32::try_from(c).ok())
        .ok_or_else(|| HcError::Protocol(format!("attach reply without a channel: {reply}")))?;
    let stream = t.client.open_stream(channel);
    let attached = Arc::new(Attached {
        id: t.epoch,
        thread_id: t.thread_id,
        cwd: t.cwd,
        channel,
        client: t.client.clone(),
        revoked: AtomicBool::new(false),
        ready: AtomicBool::new(false),
        restart_seen: AtomicBool::new(false),
        state: Mutex::new(AttachedState {
            history: BoundedHistory::new(t.history_lines, t.history_bytes),
            epoch: t.epoch,
            exited: None,
            size: (t.cols, t.rows),
            size_seq: 0,
            queued: Default::default(),
            next_queued: 0,
        }),
        events: broadcast::channel(LIVE_EVENTS).0,
        resize_order: tokio::sync::Mutex::new(()),
    });
    {
        let mut registry = t.registry.lock().expect("registry");
        registry.ended.retain(|a| a != &t.address);
        registry
            .attached
            .insert(t.address.clone(), attached.clone());
    }
    tokio::spawn(pump(
        t.address.clone(),
        Arc::downgrade(&attached),
        stream,
        Arc::downgrade(&t.registry),
    ));
    // Labels may have changed between the check and the attach; events cover changes from here on.
    let still_owned = match t
        .client
        .call("terminal.get", json!({"terminal": t.address}))
        .await
    {
        Ok(record) => t.owner.info(&record).is_some(),
        Err(_) => false,
    };
    if !still_owned {
        t.registry.lock().expect("registry").revoke(&t.address);
        return Err(TerminalError::NotOwned(t.address));
    }
    // A revoke that ran meanwhile set `revoked`; `live()` checks it too.
    attached.ready.store(true, Ordering::Release);
    Ok(attached)
}

async fn pump(
    address: String,
    attached: Weak<Attached>,
    mut stream: mpsc::UnboundedReceiver<StreamEvent>,
    registry: Weak<Mutex<Registry>>,
) {
    let mut credit = 0usize;
    while let Some(event) = stream.recv().await {
        let Some(attached) = attached.upgrade() else {
            return;
        };
        match event {
            StreamEvent::Data(bytes) => {
                let n = bytes.len();
                {
                    let mut state = attached.state.lock().expect("terminal state");
                    // Checked under the lock `revoke` takes, so no output follows its `Exited`.
                    if state.exited.is_some() {
                        continue;
                    }
                    let start = state.history.position();
                    state.history.append(&bytes);
                    let end = state.history.position();
                    let _ = attached.events.send(TerminalEvent::Output {
                        epoch: state.epoch,
                        start,
                        end,
                        data: Arc::new(bytes),
                    });
                }
                credit += n;
                if credit >= CREDIT_BATCH {
                    let _ = attached
                        .client
                        .send_frame(
                            attached.channel,
                            frame::CREDIT,
                            &u32::try_from(credit).unwrap_or(u32::MAX).to_le_bytes(),
                        )
                        .await;
                    credit = 0;
                }
            }
            StreamEvent::Resize { cols, rows } => {
                // Another client of the core set this grid; a repeat of the one we have says nothing.
                // A resize of ours still queued is written after this one and ends the grid.
                let mut state = attached.state.lock().expect("terminal state");
                state.applied(&attached.events, (cols, rows));
            }
            StreamEvent::Closed(reason) => {
                {
                    let mut state = attached.state.lock().expect("terminal state");
                    if state.exited.is_none() {
                        state.exited = Some(reason.clone());
                        let _ = attached.events.send(TerminalEvent::Exited { reason });
                    }
                }
                if let Some(registry) = registry.upgrade() {
                    registry
                        .lock()
                        .expect("registry")
                        .ended(&address, &attached);
                }
                return;
            }
        }
    }
}

/// Detaches any terminal that stops carrying this host's labels (herdr-core `labels` events; a
/// `missed` snapshot is checked the same way).
async fn watch_labels(
    mut stream: mpsc::UnboundedReceiver<StreamEvent>,
    channel: u32,
    client: super::client::WeakHcClient,
    owner: Owner,
    registry: Weak<Mutex<Registry>>,
    finished: Arc<tokio::sync::watch::Sender<u64>>,
) {
    let bump = || finished.send_modify(|n| *n = n.wrapping_add(1));
    let mut pending = Vec::new();
    let mut credit = 0usize;
    while let Some(event) = stream.recv().await {
        let StreamEvent::Data(bytes) = event else {
            if matches!(event, StreamEvent::Closed(_)) {
                bump();
                return;
            }
            continue;
        };
        // The event stream is credit-limited like an attach: return what was read.
        credit += bytes.len();
        if credit >= CREDIT_BATCH {
            let Some(client) = client.upgrade() else {
                return;
            };
            let _ = client
                .send_frame(
                    channel,
                    frame::CREDIT,
                    &u32::try_from(credit).unwrap_or(u32::MAX).to_le_bytes(),
                )
                .await;
            credit = 0;
        }
        pending.extend_from_slice(&bytes);
        while let Some(newline) = pending.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = pending.drain(..=newline).collect();
            let Ok(message) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            let Some(registry) = registry.upgrade() else {
                return;
            };
            let params = &message["params"];
            match message["method"].as_str() {
                Some("event") if params["type"] == "labels" => {
                    if let Some(address) = params["terminal"].as_str()
                        && owner
                            .thread_of_labels(params["data"].get("labels"))
                            .is_none()
                    {
                        registry.lock().expect("registry").revoke(address);
                    }
                }
                Some("event") if params["type"] == "restarted" => {
                    let ended = params["terminal"].as_str().and_then(|address| {
                        registry
                            .lock()
                            .expect("registry")
                            .attached
                            .get(address)
                            .cloned()
                    });
                    // Remembered on the attach: the stream may see it before or after the close.
                    if let Some(ended) = ended {
                        ended.restart_seen.store(true, Ordering::Release);
                        let _ = ended.events.send(TerminalEvent::Restarted);
                    }
                }
                Some("event") if params["type"] == "finished" => {
                    bump();
                    let attached = params["terminal"].as_str().and_then(|address| {
                        registry
                            .lock()
                            .expect("registry")
                            .attached
                            .get(address)
                            .cloned()
                    });
                    if let Some(attached) = attached {
                        let _ = attached.events.send(TerminalEvent::Finished {
                            reason: params["data"].clone(),
                        });
                    }
                }
                Some("missed") => {
                    bump();
                    let owned: Vec<&str> = params["terminals"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|r| owner.info(r).is_some())
                        .filter_map(|r| r["address"].as_str())
                        .collect();
                    let mut registry = registry.lock().expect("registry");
                    let gone: Vec<String> = registry
                        .attached
                        .iter()
                        .filter(|(a, att)| att.exited().is_none() && !owned.contains(&a.as_str()))
                        .map(|(a, _)| a.clone())
                        .collect();
                    for address in gone {
                        registry.revoke(&address);
                    }
                }
                _ => {}
            }
        }
    }
}

/// v1 Manager.ts:1401-1413 (assertValidCwd): the folder must exist and be a directory, with v1's
/// messages (contracts terminal.ts:415-417, 426-428, 438-440). Symlinks are followed, like stat.
async fn check_cwd(cwd: &str) -> Result<(), TerminalError> {
    match tokio::fs::metadata(cwd).await {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(TerminalError::Cwd(format!(
            "Terminal cwd is not a directory: {cwd}"
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(TerminalError::Cwd(format!(
            "Terminal folder does not exist: {cwd}. Restore the folder at this path before retrying."
        ))),
        Err(_) => Err(TerminalError::Cwd(format!(
            "Failed to access terminal cwd: {cwd}"
        ))),
    }
}

/// Connects right after `hc server start` exits, tolerating a brief named-pipe / socket listener
/// spin-up window (especially on Windows).
async fn connect_after_start(socket: &Path) -> Result<HcClient, HcError> {
    const START_CONNECT_TIMEOUT: Duration = Duration::from_millis(1_500);
    const START_CONNECT_RETRY_DELAY: Duration = Duration::from_millis(50);

    let deadline = tokio::time::Instant::now() + START_CONNECT_TIMEOUT;
    loop {
        match HcClient::connect(socket).await {
            Ok((client, _)) => return Ok(client),
            Err(HcError::Unavailable(err)) => {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    return Err(HcError::Unavailable(err));
                }
                tokio::time::sleep(START_CONNECT_RETRY_DELAY.min(deadline - now)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// The data dir's copy of `program` (paths::stable_hc on Unix, paths::versioned_hc on Windows);
/// `program` when it cannot be made.
async fn stable_program(program: &Path, data_dir: &Path) -> paths::StagedHc {
    let (bundled, data) = (program.to_path_buf(), data_dir.to_path_buf());
    let staged = tokio::task::spawn_blocking(move || {
        #[cfg(unix)]
        return paths::stable_hc(&bundled, &data);
        #[cfg(windows)]
        return paths::versioned_hc(&bundled, &data);
        #[cfg(not(any(unix, windows)))]
        return Ok::<_, String>(paths::StagedHc::as_is(bundled));
    })
    .await;
    let error = match staged {
        Ok(Ok(staged)) => return staged,
        Ok(Err(error)) => error,
        Err(error) => error.to_string(),
    };
    tracing::warn!(%error, "herdr-core starts from the bundled hc");
    paths::StagedHc::as_is(program.to_path_buf())
}

/// A core runs from `staged` now: drop what it replaced (paths::StagedHc::keep).
async fn keep_staged(staged: paths::StagedHc) {
    let _ = tokio::task::spawn_blocking(move || staged.keep()).await;
}

/// Whether the core behind `client` is known to have started after `instant` (`server.status`
/// `uptime_ms`; an answer without it, or none, reads as no).
async fn started_after(client: &HcClient, instant: std::time::Instant) -> bool {
    let since = u64::try_from(instant.elapsed().as_millis()).unwrap_or(u64::MAX);
    client
        .call_within("server.status", json!({}), COUNT_TIMEOUT)
        .await
        .ok()
        .and_then(|status| status.get("uptime_ms").and_then(Value::as_u64))
        .is_some_and(|uptime| uptime <= since)
}

/// How often a core kept while terminals ran in it is checked again (see
/// [TerminalService::adopt_core]).
const ADOPTION_RECHECK: Duration = Duration::from_secs(5);

/// Each call of [running_terminals] gives up after this long (it runs under the connection lock).
const COUNT_TIMEOUT: Duration = Duration::from_secs(2);

/// After a restart for a refused holder, the next one waits this long (see
/// [TerminalService::recover_refused_holder]).
const HOLDER_RESTART_WINDOW: Duration = Duration::from_secs(30);

/// hc refused `terminal.run` because none of its holders is of the core's own build (herdr-core
/// v0.1.22 `runtime/holders.rs` `take_over`: "holder build .. is not current for core build ..").
/// The core remembers its build when it starts (the file identity of its `hc` on macOS and
/// Windows, the ELF build id on Linux) and starts each holder from the same path, so once an update
/// replaced that file it refuses every new holder (#4756). hc refuses before it creates a record.
fn is_holder_refusal(error: &TerminalError) -> bool {
    matches!(error, TerminalError::Core(HcError::Rpc { message, .. })
        if message.contains("is not current for core build"))
}

/// How many terminals run in the core, anyone's: the larger of hc's `server.status` `live`
/// count, the terminals its holders keep (programs a previous core handed over) and the live
/// terminals `terminal.list` returns. A missing or malformed count is an error, never zero.
async fn running_terminals(client: &HcClient) -> Result<u64, HcError> {
    let status = client
        .call_within("server.status", json!({}), COUNT_TIMEOUT)
        .await?;
    let malformed =
        || HcError::Protocol(format!("server.status without terminal counts: {status}"));
    let live = status
        .get("live")
        .and_then(Value::as_u64)
        .ok_or_else(malformed)?;
    let mut held = 0u64;
    for holder in status
        .get("holders")
        .and_then(Value::as_array)
        .ok_or_else(malformed)?
    {
        let terminals = holder
            .get("terminals")
            .and_then(Value::as_u64)
            .ok_or_else(malformed)?;
        held = held.saturating_add(terminals);
    }
    let listed = client
        .call_within("terminal.list", json!({}), COUNT_TIMEOUT)
        .await?;
    let listed = listed
        .get("terminals")
        .and_then(Value::as_array)
        .ok_or_else(|| HcError::Protocol(format!("terminal.list without terminals: {listed}")))?
        .iter()
        .filter(|record| record.get("state").and_then(Value::as_str) != Some("finished"))
        .count() as u64;
    Ok(live.max(held).max(listed))
}

/// Starts this machine's core with `hc server start` (it loads the login environment itself). A
/// start in its own systemd scope that fails is tried once more as a plain child (the core then
/// lives in this host's unit, as before #4766, and the warning says so).
async fn start_core(program: &std::path::Path) -> Result<(), HcError> {
    let placement = core_placement();
    match run_core_command_in(program, "start", placement).await {
        Err(error) if *placement != CorePlacement::Here => {
            tracing::warn!(%error, "herdr-core (hc) did not start in its own systemd scope; starting it inside this host's service, which stops it with the service");
            run_core_command_in(program, "start", &CorePlacement::Here).await
        }
        other => other,
    }
}

/// Runs `hc server <action>` (`start`, or `restart` to move a running core to `program`) and
/// waits for it, bounded.
async fn run_core_command(program: &std::path::Path, action: &str) -> Result<(), HcError> {
    run_core_command_in(program, action, core_placement()).await
}

/// Where `hc server start|restart` runs, and so where the core it starts (and every holder and
/// terminal it starts later) lives.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
enum CorePlacement {
    /// A plain child of this host.
    Here,
    /// Its own transient systemd user scope (`systemd-run --user --scope`), outside this host's
    /// service: the host's unit stops with `KillMode=mixed` and `SendSIGKILL=yes`, which would
    /// SIGKILL a core left in its cgroup, and every terminal with it, at each server update (#4766).
    /// `runtime_dir`: the user's runtime folder, set for `systemd-run` when this host lacks it.
    Scope {
        systemd_run: PathBuf,
        runtime_dir: Option<PathBuf>,
    },
}

/// This host's [CorePlacement], worked out once.
fn core_placement() -> &'static CorePlacement {
    static PLACEMENT: std::sync::OnceLock<CorePlacement> = std::sync::OnceLock::new();
    PLACEMENT.get_or_init(|| {
        #[cfg(target_os = "linux")]
        {
            let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok();
            let env_runtime = std::env::var_os("XDG_RUNTIME_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from);
            // SAFETY: getuid has no preconditions.
            let uid = unsafe { libc::getuid() };
            let runtime = env_runtime
                .clone()
                .unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")));
            let systemd_run = std::env::var_os("PATH").and_then(|path| {
                goat2_engine_api::path_env::executable_folders(&path)
                    .map(|dir| dir.join("systemd-run"))
                    .find(|candidate| candidate.is_file())
            });
            let placement = placement_for(
                cgroup.as_deref(),
                runtime.join("bus").exists(),
                systemd_run,
                env_runtime.is_none().then_some(runtime),
            );
            if placement == CorePlacement::Here
                && cgroup.as_deref().is_some_and(in_service_cgroup)
            {
                tracing::warn!("this host runs in a systemd service but cannot reach the user manager or systemd-run: herdr-core (hc) starts inside the service, and stopping the service ends every terminal");
            }
            placement
        }
        #[cfg(not(target_os = "linux"))]
        CorePlacement::Here
    })
}

/// [CorePlacement] from `/proc/self/cgroup` (None: unreadable), whether the user manager's bus
/// socket is there, `systemd-run` on PATH, and the runtime folder to pass when this host has none.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn placement_for(
    cgroup: Option<&str>,
    bus: bool,
    systemd_run: Option<PathBuf>,
    runtime_dir: Option<PathBuf>,
) -> CorePlacement {
    match (cgroup.is_some_and(in_service_cgroup), bus, systemd_run) {
        (true, true, Some(systemd_run)) => CorePlacement::Scope {
            systemd_run,
            runtime_dir,
        },
        _ => CorePlacement::Here,
    }
}

/// Whether a `/proc/self/cgroup` text puts this process inside a systemd service (any `.service`
/// in its path except the user manager `user@<uid>.service` that holds every user unit), as
/// goat2-host-service's `auto_update::in_service_cgroup` reads it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn in_service_cgroup(cgroup: &str) -> bool {
    cgroup
        .lines()
        .filter_map(|line| line.splitn(3, ':').nth(2))
        .flat_map(|path| path.split('/'))
        .any(|part| part.ends_with(".service") && !part.starts_with("user@"))
}

/// The command for `hc server <action>` at `placement`.
fn core_command(
    program: &std::path::Path,
    action: &str,
    placement: &CorePlacement,
) -> tokio::process::Command {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    // No console window for hc or systemd-run (Windows).
    match placement {
        CorePlacement::Here => {
            let mut command = tokio::process::Command::new(program);
            command.no_console_window();
            command.args(["server", action]);
            command
        }
        CorePlacement::Scope {
            systemd_run,
            runtime_dir,
        } => {
            let mut command = tokio::process::Command::new(systemd_run);
            command.no_console_window();
            if let Some(runtime) = runtime_dir {
                command.env("XDG_RUNTIME_DIR", runtime);
                if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
                    let mut bus = std::ffi::OsString::from("unix:path=");
                    bus.push(runtime.join("bus"));
                    command.env("DBUS_SESSION_BUS_ADDRESS", bus);
                }
            }
            // systemd refuses a second scope under a loaded unit name, so two calls in the same
            // millisecond (a start and a restart, or parallel services in one process) need the
            // per-process sequence number to stay apart.
            static SCOPE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let unit = format!(
                "goat2-hc-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis()),
                SCOPE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            );
            command
                .args(["--user", "--scope", "--collect", "--quiet", "--unit"])
                .arg(unit)
                .arg("--")
                .arg(program)
                .args(["server", action]);
            command
        }
    }
}

async fn run_core_command_in(
    program: &std::path::Path,
    action: &str,
    placement: &CorePlacement,
) -> Result<(), HcError> {
    let mut command = core_command(program, action, placement);
    command
        .stdin(std::process::Stdio::null())
        // Both piped, as tokio's `output()` set them before it spawned.
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // The core inherits this environment and hands it to every terminal shell it starts: scrub
    // GOAT 2's host-runtime wiring (data dir, port, owner id, bundled helpers, tokens) and any
    // Node inspector options so user/agent drawer terminals stay isolated from this host.
    goat2_engine_api::process::scrub_host_runtime_env(command.as_std_mut());
    goat2_engine_api::node_inspector::remove_inspector_node_options(command.as_std_mut(), true);
    // Spawned under the host's spawn lock (goat2_engine_api::spawn_guard): its stdio pipes are made
    // there, so no guarded spawn on another thread inherits them. The wait runs outside the lock.
    let child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
        .map_err(|e| HcError::Unavailable(format!("{}: {e}", program.display())))?;
    let output = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
        .await
        .map_err(|_| {
            HcError::Unavailable(format!(
                "{} server {action} did not finish in 20 s",
                program.display()
            ))
        })?
        .map_err(|e| HcError::Unavailable(format!("{}: {e}", program.display())))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = format_start_core_stderr(&stderr);
        return Err(HcError::Unavailable(format!(
            "{} server {action} failed ({}): {detail}",
            program.display(),
            output.status,
        )));
    }
    Ok(())
}

/// Formats `hc server start` stderr: parses herdr-core's structured JSON error
/// (`{"error":{"message":...,"hint":...}}`, matching herdr-app `hc.rs`), falling back to raw
/// trimmed stderr when non-JSON.
fn format_start_core_stderr(stderr: &str) -> String {
    let trimmed = stderr.trim();
    if let Ok(reply) = serde_json::from_str::<Value>(trimmed)
        && let Some(error) = reply.get("error").or(Some(&reply))
        && let Some(message) = error
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        let hint = error
            .get("hint")
            .or_else(|| error.get("data").and_then(|d| d.get("hint")))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        return match hint {
            Some(hint) => format!("{message} ({hint})"),
            None => message.to_owned(),
        };
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod thread_write_gate_tests {
    use super::*;

    /// #48: the TUI marker is created only through the thread store's write gate.
    #[test]
    fn the_tui_marker_is_created_only_through_the_thread_write_gate() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("threads").join("t");
        std::fs::create_dir_all(&folder).unwrap();
        let terminals = TerminalService::new(TerminalConfig {
            data_dir: dir.path().to_path_buf(),
            socket: dir.path().join("hc.sock"),
            hc_program: None,
            history_lines: 10,
            history_bytes: 1024,
        });
        let allow = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let gate_allow = allow.clone();
        terminals.set_thread_write_gate(Arc::new(move |_thread: &str, write: &mut dyn FnMut()| {
            if gate_allow.load(std::sync::atomic::Ordering::SeqCst) {
                write();
                true
            } else {
                false
            }
        }));
        assert!(terminals.create_tui_marker("t").is_err());
        assert!(!folder.join(".terminal-tui").exists());
        allow.store(true, std::sync::atomic::Ordering::SeqCst);
        terminals.create_tui_marker("t").unwrap();
        assert!(folder.join(".terminal-tui").is_file());
        // Removal goes through the gate too: refused, the marker stays (review R1).
        allow.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(terminals.remove_tui_marker("t").is_err());
        assert!(folder.join(".terminal-tui").is_file());
        allow.store(true, std::sync::atomic::Ordering::SeqCst);
        terminals.remove_tui_marker("t").unwrap();
        assert!(!folder.join(".terminal-tui").exists());
        // A removed thread folder is never made again.
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(terminals.create_tui_marker("t").is_err());
        assert!(!folder.exists());
    }

    #[test]
    fn format_start_core_stderr_extracts_json_message_and_hint() {
        assert_eq!(
            format_start_core_stderr(
                r#"{"error":{"message":"core is running elevated","hint":"restart GOAT 2 at matching elevation"}}"#
            ),
            "core is running elevated (restart GOAT 2 at matching elevation)"
        );
        assert_eq!(
            format_start_core_stderr(r#"{"error":{"message":"already running","hint":""}}"#),
            "already running"
        );
        assert_eq!(
            format_start_core_stderr(
                r#"{"jsonrpc":"2.0","error":{"code":-32000,"message":"bad session","data":{"hint":"use letters"}}}"#
            ),
            "bad session (use letters)"
        );
        assert_eq!(
            format_start_core_stderr("  plain stderr error\n"),
            "plain stderr error"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn permission_denied_propagates_without_pruning_sessions_or_spawning_hc() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("elevated.sock");
        let _listener = tokio::net::UnixListener::bind(&sock).unwrap();
        std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o000)).unwrap();

        let sentinel_marker = dir.path().join("hc-was-spawned");
        let fake_hc = dir.path().join("fake-hc");
        std::fs::write(
            &fake_hc,
            format!("#!/bin/sh\ntouch '{}'\nexit 0\n", sentinel_marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&fake_hc, std::fs::Permissions::from_mode(0o755)).unwrap();

        // Seed terminal-sessions.json to prove reap_orphan_terminals does NOT treat
        // PermissionDenied as "no daemon listening / rebooted" and prune persisted sessions.
        let persisted = serde_json::json!([{
            "address": "t1",
            "threadId": "thr_1",
            "cwd": dir.path().display().to_string(),
        }]);
        std::fs::write(
            dir.path().join(SESSIONS_FILE),
            serde_json::to_vec(&persisted).unwrap(),
        )
        .unwrap();

        let service = TerminalService::new(TerminalConfig {
            data_dir: dir.path().to_path_buf(),
            socket: sock.clone(),
            hc_program: Some(fake_hc),
            history_lines: 100,
            history_bytes: 1024,
        });

        let reap_err = service.reap_orphan_terminals(|_| true).await.unwrap_err();
        assert!(
            matches!(reap_err, TerminalError::Core(HcError::PermissionDenied(_))),
            "reap_orphan_terminals must propagate PermissionDenied, got {reap_err:?}"
        );
        assert!(
            service.has_persisted_sessions(),
            "PermissionDenied must not prune terminal-sessions.json"
        );

        let under_err = service.terminals_under_path(dir.path()).await.unwrap_err();
        assert!(
            matches!(under_err, TerminalError::Core(HcError::PermissionDenied(_))),
            "terminals_under_path must propagate PermissionDenied, got {under_err:?}"
        );

        let open_err = service
            .open("thr_1", &dir.path().display().to_string(), vec![], 80, 24)
            .await
            .unwrap_err();
        assert!(
            matches!(open_err, TerminalError::Core(HcError::PermissionDenied(_))),
            "open must fail fast with PermissionDenied, got {open_err:?}"
        );
        assert!(
            !sentinel_marker.exists(),
            "PermissionDenied must not spawn hc server start"
        );

        let _ = std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600));
    }
}

#[cfg(test)]
mod resize_bookkeeping_tests {
    use super::*;

    fn state() -> AttachedState {
        AttachedState {
            history: BoundedHistory::new(100, 1 << 10),
            epoch: 1,
            exited: None,
            size: (80, 24),
            size_seq: 0,
            queued: Default::default(),
            next_queued: 0,
        }
    }

    /// Terra C review round 2: a guarded write may be dropped unwritten, so it never settles a
    /// later request; a queued unguarded write settles a repeat of its own grid only.
    #[test]
    fn only_a_queued_unguarded_write_settles_a_repeat() {
        let mut s = state();
        assert!(s.settled_at((80, 24)), "nothing queued and the core has it");
        assert!(!s.settled_at((100, 40)));
        // A guarded 100x40 waits in the writer; asking for 80x24 must still go out.
        s.queue_resize((100, 40), false);
        assert!(!s.settled_at((80, 24)));
        assert!(!s.settled_at((100, 40)), "the guarded write may be dropped");
        s.queue_resize((80, 24), true);
        assert!(s.settled_at((80, 24)), "a repeat of the last sure write");
        assert!(!s.settled_at((100, 40)));

        // The other way round: an unguarded 100x40 waits; a guarded 80x24 goes out after it.
        let mut s = state();
        s.queue_resize((100, 40), true);
        assert!(!s.settled_at((80, 24)));
        assert!(s.settled_at((100, 40)));
        s.queue_resize((80, 24), false);
        assert!(
            !s.settled_at((100, 40)),
            "100x40 is no longer the last write"
        );
    }

    /// Terra C review round 3: a write that leaves the queue unwritten (its caller cancelled while
    /// waiting for room) takes its own entry along, so the newest write still queued decides.
    #[test]
    fn a_dropped_write_leaves_the_newest_remaining_write_in_charge() {
        let mut s = state();
        let a = s.queue_resize((100, 40), true);
        let b = s.queue_resize((80, 24), true);
        assert!(s.settled_at((80, 24)));
        s.unqueue_resize(b);
        assert!(
            !s.settled_at((80, 24)),
            "100x40 is still queued and would win: 80x24 must be written again"
        );
        assert!(s.settled_at((100, 40)));
        // An older write leaving changes nothing for a newer one.
        let c = s.queue_resize((120, 40), true);
        s.unqueue_resize(a);
        assert!(s.settled_at((120, 40)));
        s.unqueue_resize(c);
        assert!(
            s.settled_at((80, 24)),
            "nothing queued: the core's grid decides"
        );
    }
}

#[cfg(test)]
mod core_placement_tests {
    use super::*;

    #[test]
    fn hc_runs_in_its_own_scope_only_from_inside_a_systemd_service() {
        let service =
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/goat2-host.service\n";
        let session = "0::/user.slice/user-1000.slice/session-3.scope\n";
        let manager =
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-gnome-goat2-77.scope\n";
        assert!(in_service_cgroup(service));
        assert!(!in_service_cgroup(session));
        assert!(!in_service_cgroup(manager));
        let run = || Some(PathBuf::from("/usr/bin/systemd-run"));
        assert_eq!(
            placement_for(Some(service), true, run(), None),
            CorePlacement::Scope {
                systemd_run: PathBuf::from("/usr/bin/systemd-run"),
                runtime_dir: None
            }
        );
        for (cgroup, bus, systemd_run) in [
            (Some(session), true, run()),
            (Some(manager), true, run()),
            (Some(service), false, run()),
            (Some(service), true, None),
            (None, true, run()),
        ] {
            assert_eq!(
                placement_for(cgroup, bus, systemd_run, None),
                CorePlacement::Here,
                "{cgroup:?} {bus}"
            );
        }

        let scope = CorePlacement::Scope {
            systemd_run: PathBuf::from("/usr/bin/systemd-run"),
            runtime_dir: Some(PathBuf::from("/run/user/1000")),
        };
        let command = core_command(Path::new("/data/bin/hc"), "restart", &scope);
        let std = command.as_std();
        assert_eq!(std.get_program(), "/usr/bin/systemd-run");
        let args: Vec<_> = std
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            &args[..5],
            ["--user", "--scope", "--collect", "--quiet", "--unit"]
        );
        assert!(args[5].starts_with("goat2-hc-"), "{args:?}");
        assert_eq!(&args[6..], ["--", "/data/bin/hc", "server", "restart"]);
        // Two calls in the same millisecond still name different scopes (systemd refuses a loaded name).
        let again = core_command(Path::new("/data/bin/hc"), "start", &scope);
        let again_unit = again.as_std().get_args().nth(5).unwrap().to_owned();
        assert_ne!(again_unit.to_string_lossy(), args[5], "{args:?}");
        assert!(
            std.get_envs().any(|(k, v)| k == "XDG_RUNTIME_DIR"
                && v == Some(std::ffi::OsStr::new("/run/user/1000")))
        );
        let here = core_command(Path::new("/data/bin/hc"), "start", &CorePlacement::Here);
        assert_eq!(here.as_std().get_program(), "/data/bin/hc");
        let args: Vec<_> = here.as_std().get_args().collect();
        assert_eq!(args, ["server", "start"]);
    }
}
