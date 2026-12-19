//! Bot work ledger (Wave 3 S3b): what each bot delegated, so the host can supervise it.
//!
//! One entry per piece of delegated work, keyed by `(bot_id, work_key)`: the worker thread once
//! it exists, the machine it runs on, when it started and when it last made progress. Every
//! decision takes the time as an argument (`now_ms`), so a test drives it with a fake clock and
//! gets the same answer every run.
//!
//! - **maxLanes**: a bot runs at most `max_lanes` pieces of work at once (default 4, per bot
//!   configurable). Past it a request waits in a first-in first-out queue; when a running piece
//!   ends, is stopped or is abandoned, exactly one queued piece is promoted.
//! - **STOPPED_AGAIN**: when the person stops a piece of work, its key is blocked for 24 hours.
//!   A bot's retry or a routine asking for the same key gets `StoppedAgain { until_ms }`. Only
//!   the person's explicit resume (`origin: Person, resume: true`, or [WorkLedger::resume])
//!   lifts it early.
//! - **JOINED_NOTE**: a request for a key that is already queued or running starts nothing; it
//!   returns `JoinedNote { existing_thread_id }` so the caller adds its text to that work.
//! - **Runaway fan-out**: more than `fanout_limit` new pieces of work inside `fanout_window_ms`
//!   pauses the bot's automatic delegation for `fanout_pause_ms` (the person's own requests
//!   still pass). [super::watchdog::scan] reports it once.
//!
//! GOAT 1 has no work ledger: its channel tasks (`apps/server/src/channels/ChannelChildWork.ts`
//! @ 916b5ccc1b2) start every child at once and its only cap is the per-parent lane budget
//! (`goatclaw/PermissionProfiles.ts:237-240`, GOAT 2 `core::DEFAULT_MAX_CHILDREN_PER_PARENT`),
//! which refuses instead of queueing. The ledger is stored in `<dataDir>/bot-work-ledger.json`.

use std::collections::BTreeMap;
use std::path::Path;

use goat2_contracts::{BotId, ThreadId};
use serde::{Deserialize, Serialize};

use super::watchdog::Outgoing;

mod lanes;
mod observe;
mod remote;

pub const FILE: &str = "bot-work-ledger.json";
pub const DEFAULT_MAX_LANES: u32 = 4;
const MINUTE_MS: i64 = 60_000;
pub const STOP_COOLDOWN_MS: i64 = 24 * 60 * MINUTE_MS;
/// GOAT 1 `STALLED_AFTER_MS` (`apps/server/src/channels/channelWorkerStall.ts:10` @ 916b5ccc1b2).
pub const DEFAULT_STALL_MS: i64 = 20 * MINUTE_MS;
pub const DEFAULT_ASK_ORPHAN_MS: i64 = 30 * MINUTE_MS;
pub const DEFAULT_SILENT_GRACE_MS: i64 = 2 * MINUTE_MS;
pub const DEFAULT_FANOUT_WINDOW_MS: i64 = 10 * MINUTE_MS;
pub const DEFAULT_FANOUT_LIMIT: u32 = 12;
pub const DEFAULT_FANOUT_PAUSE_MS: i64 = 30 * MINUTE_MS;
/// A bot's work on another machine whose peer sent no report (progress, question or result) for
/// this long gives its lane back ([super::watchdog::scan], REMOTE_SILENT). The bot's host cannot
/// see a remote worker's card, so a report is its only sign of life; a peer that never comes
/// back must not hold a lane forever.
pub const DEFAULT_REMOTE_SILENCE_MS: i64 = 4 * 60 * MINUTE_MS;
/// How long remote work whose peer said it waits on a person (`needs_input`) keeps its lane
/// with no further report: the person may answer days later (a weekend), so the 4-hour silence
/// bound does not apply; a peer that never comes back still frees the lane after this.
pub const DEFAULT_REMOTE_WAIT_MS: i64 = 72 * 60 * MINUTE_MS;
/// Launch frames with no answer allowed per piece of remote work ([RemoteWatch::correlations]):
/// a further frame is not sent until a report settles the work.
pub const REMOTE_CORRELATIONS_MAX: usize = 8;
pub const WORK_KEY_MAX_CHARS: usize = 200;
pub const TASK_MAX_CHARS: usize = 8_000;
pub const NOTE_MAX_CHARS: usize = 2_000;
/// Notes kept on a piece of work that has no thread yet; older ones are dropped first.
pub const NOTES_MAX: usize = 20;

/// Limits and thresholds. Stored with the ledger, so a value set once survives a restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WorkConfig {
    pub max_lanes: u32,
    pub stop_cooldown_ms: i64,
    pub stall_ms: i64,
    pub ask_orphan_ms: i64,
    pub silent_grace_ms: i64,
    pub fanout_window_ms: i64,
    pub fanout_limit: u32,
    pub fanout_pause_ms: i64,
    pub remote_silence_ms: i64,
    pub remote_wait_ms: i64,
}

impl Default for WorkConfig {
    fn default() -> Self {
        Self {
            max_lanes: DEFAULT_MAX_LANES,
            stop_cooldown_ms: STOP_COOLDOWN_MS,
            stall_ms: DEFAULT_STALL_MS,
            ask_orphan_ms: DEFAULT_ASK_ORPHAN_MS,
            silent_grace_ms: DEFAULT_SILENT_GRACE_MS,
            fanout_window_ms: DEFAULT_FANOUT_WINDOW_MS,
            fanout_limit: DEFAULT_FANOUT_LIMIT,
            fanout_pause_ms: DEFAULT_FANOUT_PAUSE_MS,
            remote_silence_ms: DEFAULT_REMOTE_SILENCE_MS,
            remote_wait_ms: DEFAULT_REMOTE_WAIT_MS,
        }
    }
}

/// Who asked for the work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrigin {
    /// The bot's own delegation (including its retries).
    Bot,
    /// A scheduled routine.
    Routine,
    /// The person, directly.
    Person,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkState {
    /// Waiting for a free lane.
    Queued,
    /// Holds a lane: started (or about to be, while `thread_id` is None).
    Running,
    /// The worker's run ended; kept until its report is seen or the watchdog calls it a silent
    /// death. Holds no lane.
    Ended,
}

/// An open question or approval of a worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskWatch {
    pub opened_at_ms: i64,
    #[serde(default)]
    pub alerted: bool,
}

/// One piece of delegated work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkEntry {
    /// Arrival order (the FIFO queue order).
    pub seq: u64,
    pub work_key: String,
    pub bot_id: BotId,
    pub thread_id: Option<ThreadId>,
    pub target_machine: Option<String>,
    pub origin: WorkOrigin,
    /// The task text a queued piece starts with (at most [TASK_MAX_CHARS]).
    pub task: String,
    /// Joined notes waiting for a thread (at most [NOTES_MAX]).
    #[serde(default)]
    pub notes: Vec<String>,
    pub state: WorkState,
    pub requested_at_ms: i64,
    pub started_at_ms: Option<i64>,
    pub last_progress_at_ms: i64,
    #[serde(default)]
    pub ended_at_ms: Option<i64>,
    #[serde(default)]
    pub stall_alerted: bool,
    /// The person chose Wait on this quiet stretch's stall notice: its row leaves "no progress";
    /// progress clears it with [WorkEntry::stall_alerted].
    #[serde(default)]
    pub stall_waited: bool,
    #[serde(default)]
    pub silent_alerted: bool,
    /// The worker's run ended to wait on purpose, and no silent death is reported for it before
    /// this time: it handed work on that is still in flight (its children, threads it launched,
    /// an active goal; refreshed while that lasts), or it sent a `progress` / `needs_input`
    /// report. Such a run's result comes from a later run of the worker, which supersedes it
    /// ([crate::bot::watchdog::scan]). None: an ordinary run end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_until_ms: Option<i64>,
    #[serde(default)]
    pub asks: BTreeMap<String, AskWatch>,
    /// The worker's card showed open asks but its fold could not be read: it may be waiting on a
    /// person, so no stall is reported until a read settles its asks ([WorkLedger::sync_asks]).
    #[serde(default)]
    pub asks_unread: bool,
    /// True while the worker is paused on a provider usage limit (`RequestKind::UsageLimit` open):
    /// keeps the entry `WorkState::Running` (`WaitingReset`), holds its lane, and pauses stall
    /// alerts until the limit clears or the worker is stopped.
    #[serde(default)]
    pub waiting_usage_limit: bool,
    /// The worker's current run, as its card showed it: a launched worker's report must belong
    /// to it ([super::watchdog]).
    #[serde(default)]
    pub run: Option<RunWatch>,
    /// The newest card version of the worker seen (only a newer one is progress).
    #[serde(default)]
    pub last_card_seq: u64,
    /// Launcher log lines up to this seq were already searched for this run's report.
    #[serde(default)]
    pub report_checked_seq: u64,
    /// The request (its durable key) that holds this entry: the call whose start reserved the
    /// lane, or that queued it. None on a promoted piece no call has claimed yet and on work the
    /// ledger only observed. A retry of the same call finds its entry ([WorkLedger::request]).
    #[serde(default)]
    pub request_id: Option<String>,
    /// Work sent to another machine (`task.create` with `host`): its worker has no card here, so
    /// only the peer's reports settle it ([WorkLedger::remote_report]) and a silence of
    /// `remote_silence_ms` frees its lane. None for work on this machine.
    #[serde(default)]
    pub remote: Option<RemoteWatch>,
}

/// What the bot's host knows of a piece of work on another machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWatch {
    /// The machine it was sent to (the `host` of its `task.create`).
    pub host: String,
    /// Correlation ids of the launch frames sent for it (at most [REMOTE_CORRELATIONS_MAX]):
    /// a report naming one of them is this work's. Empty: no frame left yet.
    #[serde(default)]
    pub correlations: Vec<String>,
    /// The peer reported that the worker waits on a person (`needs_input`): the lane is held for
    /// `remote_wait_ms` instead of `remote_silence_ms` until the work's result. Progress does not
    /// clear it (the peer sends no "answered" report; progress may come with the question open).
    #[serde(default)]
    pub waiting_on_person: bool,
}

impl RemoteWatch {
    /// Remember a frame's correlation. None is ever dropped: any of them may be the one that
    /// started the work ([WorkLedger::remote_sending] refuses a frame past the bound instead).
    fn push_correlation(&mut self, correlation_id: &str) {
        if !self.correlations.iter().any(|c| c == correlation_id) {
            self.correlations.push(correlation_id.to_owned());
        }
    }
}

/// What a peer's report about remote work said ([WorkLedger::remote_report_as]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteReport {
    /// `progress`: alive and working.
    Progress,
    /// `needs_input`: the worker waits on a person.
    NeedsInput,
    /// `completed` or `failed`: the work's result.
    Result,
}

/// The run a worker's report must belong to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunWatch {
    pub run_id: String,
    /// The run's `run.started` time (None when the card did not carry it).
    pub started_at_ms: Option<i64>,
    /// `started_at_ms` is the run's own start. False when it is unknown or only a lower bound
    /// (the run before it ended then): a report tied to the run by time alone does not count.
    #[serde(default = "exact_by_default")]
    pub start_exact: bool,
    /// When the worker's next run started (set once one did): a report tied to this run by
    /// time alone must be older than that, or it is the later run's.
    #[serde(default)]
    pub until_ms: Option<i64>,
}

fn exact_by_default() -> bool {
    true
}

/// The person stopped this work: blocked until `until_ms`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopRecord {
    pub bot_id: BotId,
    pub work_key: String,
    pub stopped_at_ms: i64,
    pub until_ms: i64,
}

/// The person resumed work they stopped at `resumed_at_ms`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeRecord {
    pub bot_id: BotId,
    pub work_key: String,
    pub resumed_at_ms: i64,
}

/// A bot's recent delegations and its fan-out pause.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FanoutState {
    /// When each new piece of work inside the current window was admitted.
    #[serde(default)]
    pub recent: Vec<i64>,
    #[serde(default)]
    pub paused_until_ms: Option<i64>,
    /// How many delegations were asked for in the window that tripped the pause (a refused one
    /// included).
    #[serde(default)]
    pub tripped_at_count: u32,
    #[serde(default)]
    pub alerted: bool,
}

/// A request to delegate work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkRequest {
    pub bot_id: BotId,
    pub work_key: String,
    pub target_machine: Option<String>,
    pub task: String,
    pub origin: WorkOrigin,
    /// The person's explicit resume of work they stopped (ignored unless origin is Person).
    pub resume: bool,
    /// The request's durable key (the MCP call's `clientRequestId`, scoped to the caller): a
    /// retry of the same request gets the same decision and reserves nothing new.
    pub request_id: Option<String>,
    /// Sent to another machine (`target_machine` names it): tracked by the peer's reports.
    pub remote: bool,
}

/// What the ledger decided for a [WorkRequest].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Admission {
    /// A lane is reserved: start the worker now, then [WorkLedger::bind] its thread (or
    /// [WorkLedger::abandon] when it could not start).
    Start { work_key: String },
    /// Waiting in the bot's queue (1 = next).
    Queued { position: usize },
    /// The same work is already queued or running: nothing new starts. With a thread, send the
    /// request's text to it; without one the note is kept and delivered with the work.
    JoinedNote {
        existing_thread_id: Option<ThreadId>,
    },
    /// The person stopped this work; it stays stopped until `until_ms`.
    StoppedAgain { until_ms: i64 },
    /// The bot delegated too much too fast; automatic delegation waits until `until_ms`.
    FanoutPaused { until_ms: i64 },
}

/// A queued piece of work that just got a lane: start it now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Promotion {
    pub seq: u64,
    pub bot_id: BotId,
    pub work_key: String,
    pub task: String,
    pub notes: Vec<String>,
    pub target_machine: Option<String>,
}

/// What [WorkLedger::observe_worker] made of a worker the host saw running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observed {
    /// Already tracked under this thread.
    Known,
    /// Took the lane a [Admission::Start] or a queued entry reserved for this key.
    Bound,
    /// New work the ledger did not admit (started outside [WorkLedger::request]).
    New {
        /// Another thread already runs this key (advisory JOINED_NOTE).
        duplicate_of: Option<ThreadId>,
        /// This start tripped the bot's fan-out pause.
        tripped_fanout: bool,
    },
    /// New work (tracked like [Observed::New]) that repeats a key the person stopped less than
    /// 24 hours ago (advisory STOPPED_AGAIN).
    StoppedAgain { until_ms: i64 },
}

/// What a remote report did to its work ([WorkLedger::remote_report]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteSettled {
    /// Not a result: the work runs on and its silence clock restarts.
    Alive,
    /// The result: the work left the ledger and its lane went to this queued piece, if any.
    Done(Option<Promotion>),
}

/// The ledger. Pure state: no clock, no disk, no host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkLedger {
    #[serde(default)]
    pub config: WorkConfig,
    /// Per-bot lane limits that differ from `config.max_lanes`.
    #[serde(default)]
    pub max_lanes: BTreeMap<BotId, u32>,
    #[serde(default)]
    pub(crate) next_seq: u64,
    #[serde(default)]
    pub entries: Vec<WorkEntry>,
    #[serde(default)]
    pub stops: Vec<StopRecord>,
    /// The person's resumes of work they stopped, kept for the stop cooldown: a stop the host's
    /// store shows on a worker from before a resume no longer blocks the key
    /// ([super::dispatch_safety]).
    #[serde(default)]
    pub resumes: Vec<ResumeRecord>,
    #[serde(default)]
    pub fanout: BTreeMap<BotId, FanoutState>,
    /// Notices the host still has to deliver ([super::watchdog]).
    #[serde(default)]
    pub outbox: Vec<Outgoing>,
    /// Ids of the notices delivered last (at most [super::watchdog::SENT_MAX]), so a notice is
    /// never queued twice.
    #[serde(default)]
    pub sent: Vec<String>,
    /// Every card up to this `cardSeq` was seen by the supervisor (None: never ran).
    #[serde(default)]
    pub card_cursor: Option<u64>,
    /// When `card_cursor` last moved.
    #[serde(default)]
    pub card_cursor_at_ms: Option<i64>,
    /// Run ends already handled (`<thread>:<runId>`, at most [RUN_ENDS_MAX]), so a run end is
    /// never handled twice when the supervisor catches up after a lag or a restart.
    #[serde(default)]
    pub ended_runs: Vec<String>,
    /// A catch-up could not read a worker's log: the cursor stays where it is and the next
    /// tick reconciles again.
    #[serde(default)]
    pub catch_up_retry: bool,
    /// Requests whose remote work reported its result here (at most [RUN_ENDS_MAX]): a keyed
    /// retry of one is answered by the peer from its record and takes no lane.
    #[serde(default)]
    pub remote_settled: Vec<String>,
}

/// Run ends remembered ([WorkLedger::ended_runs]).
pub const RUN_ENDS_MAX: usize = 500;

/// The ledger's key for a piece of work: trimmed, lower case, inner whitespace collapsed, at
/// most [WORK_KEY_MAX_CHARS] characters.
pub fn normalize_work_key(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .chars()
        .take(WORK_KEY_MAX_CHARS)
        .collect()
}

fn cap(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}
