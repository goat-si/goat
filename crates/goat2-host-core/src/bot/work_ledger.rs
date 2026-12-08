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
use std::path::{Path, PathBuf};

use goat2_contracts::{BotId, ThreadId};
use serde::{Deserialize, Serialize};

use super::watchdog::Outgoing;
use crate::core::Host;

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

impl WorkLedger {
    pub fn new(config: WorkConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    /// The bot's lane limit (at least 1).
    pub fn lanes_for(&self, bot: &BotId) -> u32 {
        self.max_lanes
            .get(bot)
            .copied()
            .unwrap_or(self.config.max_lanes)
            .max(1)
    }

    /// Set a bot's lane limit; 0 returns it to the default.
    pub fn set_max_lanes(&mut self, bot: &BotId, lanes: u32) {
        if lanes == 0 {
            self.max_lanes.remove(bot);
        } else {
            self.max_lanes.insert(bot.clone(), lanes);
        }
    }

    /// Pieces of work holding one of the bot's lanes.
    pub fn running(&self, bot: &BotId) -> usize {
        self.entries
            .iter()
            .filter(|e| &e.bot_id == bot && e.state == WorkState::Running)
            .count()
    }

    /// The bot's queue, first in first.
    pub fn queued(&self, bot: &BotId) -> Vec<&WorkEntry> {
        let mut q: Vec<&WorkEntry> = self
            .entries
            .iter()
            .filter(|e| &e.bot_id == bot && e.state == WorkState::Queued)
            .collect();
        q.sort_by_key(|e| e.seq);
        q
    }

    pub fn entry_for_thread(&self, thread: &ThreadId) -> Option<&WorkEntry> {
        self.index_of(thread).map(|i| &self.entries[i])
    }

    /// The thread's queued or running entry (at most one per thread).
    fn live_index(&self, thread: &ThreadId) -> Option<usize> {
        self.entries.iter().position(|e| {
            e.thread_id.as_ref() == Some(thread)
                && matches!(e.state, WorkState::Queued | WorkState::Running)
        })
    }

    /// The thread's live entry, else its newest ended one. A worker can hold several ended
    /// entries, one per run that still waits for its report ([Self::record_ended]).
    fn index_of(&self, thread: &ThreadId) -> Option<usize> {
        self.live_index(thread).or_else(|| {
            self.entries
                .iter()
                .enumerate()
                .filter(|(_, e)| e.thread_id.as_ref() == Some(thread))
                .max_by_key(|(_, e)| e.seq)
                .map(|(i, _)| i)
        })
    }

    /// Whether the thread has a queued or running entry.
    pub fn has_live(&self, thread: &ThreadId) -> bool {
        self.live_index(thread).is_some()
    }

    /// A run of the worker started at `started_at_ms`: every earlier run of it that still
    /// waits for its report is bounded there ([RunWatch::until_ms]).
    pub fn bound_older_runs(&mut self, thread: &ThreadId, started_at_ms: i64) {
        for e in &mut self.entries {
            if e.thread_id.as_ref() != Some(thread) || e.state != WorkState::Ended {
                continue;
            }
            if let Some(run) = &mut e.run
                && run.until_ms.is_none()
                && run.started_at_ms.is_none_or(|s| s < started_at_ms)
            {
                run.until_ms = Some(started_at_ms);
            }
        }
    }

    /// Until when the person's stop blocks this key (None = not blocked at `now_ms`).
    pub fn stopped_until(&self, bot: &BotId, work_key: &str, now_ms: i64) -> Option<i64> {
        let key = normalize_work_key(work_key);
        self.stops
            .iter()
            .filter(|s| &s.bot_id == bot && s.work_key == key && s.until_ms > now_ms)
            .map(|s| s.until_ms)
            .max()
    }

    fn active_index(&self, bot: &BotId, key: &str) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                &e.bot_id == bot
                    && e.work_key == key
                    && matches!(e.state, WorkState::Queued | WorkState::Running)
            })
            .min_by_key(|(_, e)| e.seq)
            .map(|(i, _)| i)
    }

    fn next_seq(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }

    /// The bot's fan-out state with expired pauses and old timestamps dropped.
    fn fanout_now(&mut self, bot: &BotId, now_ms: i64) -> &mut FanoutState {
        let window = self.config.fanout_window_ms;
        let f = self.fanout.entry(bot.clone()).or_default();
        if f.paused_until_ms.is_some_and(|until| until <= now_ms) {
            *f = FanoutState::default();
        }
        f.recent.retain(|at| now_ms - at < window);
        f
    }

    /// Count one new piece of work toward the bot's fan-out window. Returns true when this one
    /// tripped the pause.
    fn count_fanout(&mut self, bot: &BotId, now_ms: i64) -> bool {
        let limit = self.config.fanout_limit as usize;
        let pause = self.config.fanout_pause_ms;
        let f = self.fanout_now(bot, now_ms);
        f.recent.push(now_ms);
        if f.paused_until_ms.is_none() && f.recent.len() > limit {
            f.paused_until_ms = Some(now_ms + pause);
            f.tripped_at_count = u32::try_from(f.recent.len()).unwrap_or(u32::MAX);
            f.alerted = false;
            return true;
        }
        false
    }

    /// Decide a delegation request at `now_ms`.
    pub fn request(&mut self, req: WorkRequest, now_ms: i64) -> Admission {
        self.request_with(req, now_ms, |_| false)
    }

    /// [Self::request], where `in_flight(request_id)` says that a call of this process still
    /// holds that request's remote start ([RemoteLaneHold]): such a start is never presumed lost.
    pub fn request_with(
        &mut self,
        req: WorkRequest,
        now_ms: i64,
        in_flight: impl Fn(&str) -> bool,
    ) -> Admission {
        let key = normalize_work_key(&req.work_key);
        let bot = req.bot_id.clone();
        if let Some(again) = self.retried(&req) {
            return again;
        }
        let claim = req
            .request_id
            .clone()
            .unwrap_or_else(|| crate::util::new_id("req"));
        let remote = req.remote.then(|| RemoteWatch {
            host: req.target_machine.clone().unwrap_or_default(),
            correlations: Vec::new(),
            waiting_on_person: false,
        });
        if req.resume && req.origin == WorkOrigin::Person {
            self.stops
                .retain(|s| !(s.bot_id == bot && s.work_key == key));
        } else if let Some(until_ms) = self.stopped_until(&bot, &key, now_ms) {
            return Admission::StoppedAgain { until_ms };
        }
        if let Some(i) = self.active_index(&bot, &key) {
            let stall_ms = self.config.stall_ms;
            let e = &mut self.entries[i];
            // A lane is held for this work and no start is under way: a promoted piece no call
            // claimed yet, or a start that has not produced its worker within the stall window
            // (its outcome unknown so far, presumed lost). This request starts it.
            let unstarted = e.state == WorkState::Running && e.thread_id.is_none();
            // A remote start whose frame may have left (its outcome unknown), or that a call
            // here still holds, is not lost: its peer's report or the silence bound settles it.
            let remote_pending = e.remote.as_ref().is_some_and(|r| {
                !r.correlations.is_empty() || e.request_id.as_deref().is_some_and(&in_flight)
            });
            let lost = !remote_pending && e.started_at_ms.is_some_and(|at| now_ms - at >= stall_ms);
            if unstarted && (e.request_id.is_none() || lost) {
                e.request_id = Some(claim);
                e.started_at_ms = Some(now_ms);
                e.last_progress_at_ms = now_ms;
                e.stall_alerted = false;
                e.stall_waited = false;
                // This call starts it, here or on the machine it names: a frame an earlier
                // (lost) start sent is not this one's.
                if req.remote {
                    e.target_machine = req.target_machine.clone();
                }
                e.remote = remote;
                return Admission::Start { work_key: key };
            }
            let existing_thread_id = e.thread_id.clone();
            if existing_thread_id.is_none() && !req.task.trim().is_empty() {
                e.notes.push(cap(&req.task, NOTE_MAX_CHARS));
                let over = e.notes.len().saturating_sub(NOTES_MAX);
                e.notes.drain(..over);
            }
            return Admission::JoinedNote { existing_thread_id };
        }
        let limit = self.config.fanout_limit as usize;
        let pause = self.config.fanout_pause_ms;
        if req.origin != WorkOrigin::Person {
            let f = self.fanout_now(&bot, now_ms);
            if let Some(until_ms) = f.paused_until_ms {
                return Admission::FanoutPaused { until_ms };
            }
            if f.recent.len() >= limit {
                let until_ms = now_ms + pause;
                f.paused_until_ms = Some(until_ms);
                f.tripped_at_count = u32::try_from(f.recent.len() + 1).unwrap_or(u32::MAX);
                f.alerted = false;
                return Admission::FanoutPaused { until_ms };
            }
        }
        self.count_fanout(&bot, now_ms);
        let running = self.running(&bot);
        let lanes = self.lanes_for(&bot) as usize;
        let seq = self.next_seq();
        let start = running < lanes;
        self.entries.push(WorkEntry {
            seq,
            work_key: key.clone(),
            bot_id: bot.clone(),
            thread_id: None,
            target_machine: req.target_machine,
            origin: req.origin,
            task: cap(&req.task, TASK_MAX_CHARS),
            notes: Vec::new(),
            state: if start {
                WorkState::Running
            } else {
                WorkState::Queued
            },
            requested_at_ms: now_ms,
            started_at_ms: start.then_some(now_ms),
            last_progress_at_ms: now_ms,
            ended_at_ms: None,
            stall_alerted: false,
            stall_waited: false,
            silent_alerted: false,
            asks: BTreeMap::new(),
            asks_unread: false,
            waiting_usage_limit: false,
            run: None,
            last_card_seq: 0,
            report_checked_seq: 0,
            request_id: Some(claim),
            remote,
        });
        if start {
            Admission::Start { work_key: key }
        } else {
            Admission::Queued {
                position: self.queued(&bot).len(),
            }
        }
    }

    /// What a retry of a live request (same [WorkRequest::request_id], same bot) gets: the
    /// decision it got before (its worker's thread once it has one). None: not a retry.
    fn retried(&self, req: &WorkRequest) -> Option<Admission> {
        let id = req.request_id.as_deref()?;
        let e = self.entries.iter().find(|e| {
            e.bot_id == req.bot_id
                && e.request_id.as_deref() == Some(id)
                && matches!(e.state, WorkState::Queued | WorkState::Running)
        })?;
        Some(match (e.state, &e.thread_id) {
            (WorkState::Queued, _) => Admission::Queued {
                position: self
                    .queued(&e.bot_id)
                    .iter()
                    .position(|q| q.seq == e.seq)
                    .map_or(1, |p| p + 1),
            },
            (_, None) => Admission::Start {
                work_key: e.work_key.clone(),
            },
            (_, Some(thread)) => Admission::JoinedNote {
                existing_thread_id: Some(thread.clone()),
            },
        })
    }

    /// The worker for a started (or promoted) piece of work exists now.
    pub fn bind(&mut self, bot: &BotId, work_key: &str, thread: &ThreadId, now_ms: i64) -> bool {
        let key = normalize_work_key(work_key);
        let Some(e) = self.entries.iter_mut().find(|e| {
            &e.bot_id == bot
                && e.work_key == key
                && e.state == WorkState::Running
                && e.thread_id.is_none()
                && e.remote.is_none()
        }) else {
            return false;
        };
        e.thread_id = Some(thread.clone());
        e.last_progress_at_ms = now_ms;
        e.notes.clear();
        true
    }

    /// The worker of the start that request `request_id` holds exists now.
    pub fn bind_request(
        &mut self,
        bot: &BotId,
        request_id: &str,
        thread: &ThreadId,
        now_ms: i64,
    ) -> bool {
        let Some(e) = self.entries.iter_mut().find(|e| {
            &e.bot_id == bot
                && e.state == WorkState::Running
                && e.thread_id.is_none()
                && e.request_id.as_deref() == Some(request_id)
        }) else {
            return false;
        };
        e.thread_id = Some(thread.clone());
        e.last_progress_at_ms = now_ms;
        e.notes.clear();
        true
    }

    /// The start that request `request_id` holds did not happen (nothing was made): the
    /// piece leaves the ledger and its lane goes to the next queued one. A start another
    /// request took over, or one whose worker exists, is left alone.
    pub fn abandon_request(
        &mut self,
        bot: &BotId,
        request_id: &str,
        now_ms: i64,
    ) -> Option<Promotion> {
        let i = self.entries.iter().position(|e| {
            &e.bot_id == bot
                && e.state == WorkState::Running
                && e.thread_id.is_none()
                && e.request_id.as_deref() == Some(request_id)
        })?;
        self.entries.remove(i);
        self.promote(bot, now_ms)
    }

    /// A started piece of work could not start after all: free its lane.
    pub fn abandon(&mut self, bot: &BotId, work_key: &str, now_ms: i64) -> Option<Promotion> {
        let key = normalize_work_key(work_key);
        let i = self.entries.iter().position(|e| {
            &e.bot_id == bot
                && e.work_key == key
                && e.state == WorkState::Running
                && e.thread_id.is_none()
        })?;
        self.entries.remove(i);
        self.promote(bot, now_ms)
    }

    /// Give the oldest queued piece of the bot a lane, if one is free. One per call.
    pub fn promote(&mut self, bot: &BotId, now_ms: i64) -> Option<Promotion> {
        if self.running(bot) >= self.lanes_for(bot) as usize {
            return None;
        }
        let i = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| &e.bot_id == bot && e.state == WorkState::Queued)
            .min_by_key(|(_, e)| e.seq)
            .map(|(i, _)| i)?;
        let e = &mut self.entries[i];
        e.state = WorkState::Running;
        e.started_at_ms = Some(now_ms);
        e.last_progress_at_ms = now_ms;
        // Any call may start it now ([Self::request]).
        e.request_id = None;
        Some(Promotion {
            seq: e.seq,
            bot_id: e.bot_id.clone(),
            work_key: e.work_key.clone(),
            task: e.task.clone(),
            notes: e.notes.clone(),
            target_machine: e.target_machine.clone(),
        })
    }

    /// The running remote piece that request `request_id` of the bot holds.
    fn remote_index(&self, bot: &BotId, request_id: &str) -> Option<usize> {
        self.entries.iter().position(|e| {
            &e.bot_id == bot
                && e.state == WorkState::Running
                && e.remote.is_some()
                && e.request_id.as_deref() == Some(request_id)
        })
    }

    /// Whether request `request_id` already holds remote work whose worker is known: a retry of
    /// it goes to the peer again (the peer answers it from its own record) and reserves nothing.
    pub fn remote_request_bound(&self, bot: &BotId, request_id: &str) -> bool {
        self.remote_index(bot, request_id)
            .is_some_and(|i| self.entries[i].thread_id.is_some())
    }

    /// Whether request `request_id`'s remote work already reported its result here.
    pub fn remote_request_settled(&self, request_id: &str) -> bool {
        self.remote_settled.iter().any(|r| r == request_id)
    }

    /// The launch frame `correlation_id` for request `request_id` is about to leave: from here
    /// a report naming it is this work's, and the work may run on the peer whatever the call
    /// returns. Returns whether the entry changed; Err when [REMOTE_CORRELATIONS_MAX] frames of
    /// it are still unanswered (the frame must not leave).
    pub fn remote_sending(
        &mut self,
        bot: &BotId,
        request_id: &str,
        correlation_id: &str,
    ) -> Result<bool, String> {
        let Some(i) = self.remote_index(bot, request_id) else {
            return Ok(false);
        };
        let Some(r) = self.entries[i].remote.as_mut() else {
            return Ok(false);
        };
        if r.correlations.iter().any(|c| c == correlation_id) {
            return Ok(false);
        }
        if r.correlations.len() >= REMOTE_CORRELATIONS_MAX {
            return Err(format!(
                "{} launches of this work got no answer; nothing more is sent until its machine reports",
                r.correlations.len()
            ));
        }
        r.push_correlation(correlation_id);
        Ok(true)
    }

    /// The peer started request `request_id`'s work: its worker is `thread` there and its
    /// reports name `correlation_id` (on a replay the peer answers with the first frame's id).
    pub fn remote_started(
        &mut self,
        bot: &BotId,
        request_id: &str,
        correlation_id: &str,
        thread: Option<&ThreadId>,
        now_ms: i64,
    ) -> bool {
        let Some(i) = self.remote_index(bot, request_id) else {
            return false;
        };
        let e = &mut self.entries[i];
        if let Some(r) = e.remote.as_mut()
            && !r.correlations.iter().any(|c| c == correlation_id)
        {
            r.push_correlation(correlation_id);
        }
        if e.thread_id.is_none() {
            e.thread_id = thread.cloned();
        }
        e.last_progress_at_ms = e.last_progress_at_ms.max(now_ms);
        e.notes.clear();
        true
    }

    /// Request `request_id`'s remote start did not happen: its frame `sent` never left or the
    /// peer refused it. The piece leaves the ledger and its lane goes to the next queued one,
    /// unless an earlier frame of it may still have started it on the peer (outcome unknown:
    /// it waits for that frame's report or the silence bound) or, without `alone`, another call
    /// of the same request still holds it ([RemoteLaneHold]: that call settles it).
    pub fn abandon_remote(
        &mut self,
        bot: &BotId,
        request_id: &str,
        sent: Option<&str>,
        alone: bool,
        now_ms: i64,
    ) -> Option<Promotion> {
        let i = self.remote_index(bot, request_id)?;
        if self.entries[i].thread_id.is_some() {
            return None;
        }
        let r = self.entries[i].remote.as_mut()?;
        if let Some(sent) = sent {
            r.correlations.retain(|c| c != sent);
        }
        if !alone || !r.correlations.is_empty() {
            return None;
        }
        self.entries.remove(i);
        self.promote(bot, now_ms)
    }

    /// A report of remote work arrived from its peer (already checked against the correlation
    /// and the peer that holds it): a result (`terminal`) ends the work and frees its lane; any
    /// other report is a sign of life that restarts its silence clock. None: no live remote
    /// work names `correlation_id` (unknown, or settled already).
    pub fn remote_report(
        &mut self,
        correlation_id: &str,
        thread: &ThreadId,
        terminal: bool,
        now_ms: i64,
    ) -> Option<RemoteSettled> {
        let kind = if terminal {
            RemoteReport::Result
        } else {
            RemoteReport::Progress
        };
        self.remote_report_as(correlation_id, thread, kind, now_ms)
    }

    /// [Self::remote_report] with what the report said: a result settles the work, a question
    /// (`needs_input`) holds its lane on the waiting bound, progress on the silence bound.
    pub fn remote_report_as(
        &mut self,
        correlation_id: &str,
        thread: &ThreadId,
        kind: RemoteReport,
        now_ms: i64,
    ) -> Option<RemoteSettled> {
        let terminal = kind == RemoteReport::Result;
        let i = self.entries.iter().position(|e| {
            e.state == WorkState::Running
                && e.remote
                    .as_ref()
                    .is_some_and(|r| r.correlations.iter().any(|c| c == correlation_id))
        })?;
        if terminal {
            let e = self.entries.remove(i);
            if let Some(id) = e.request_id {
                self.remote_settled.push(id);
                let over = self.remote_settled.len().saturating_sub(RUN_ENDS_MAX);
                self.remote_settled.drain(..over);
            }
            return Some(RemoteSettled::Done(self.promote(&e.bot_id, now_ms)));
        }
        let e = &mut self.entries[i];
        if e.thread_id.is_none() {
            e.thread_id = Some(thread.clone());
        }
        e.last_progress_at_ms = e.last_progress_at_ms.max(now_ms);
        e.stall_alerted = false;
        // Only a result ends the wait: the peer sends no "answered" report, and progress may
        // come while the question is still open (review R2).
        if kind == RemoteReport::NeedsInput
            && let Some(r) = e.remote.as_mut()
        {
            r.waiting_on_person = true;
        }
        Some(RemoteSettled::Alive)
    }

    /// The machine a live piece of work on `thread` was sent to (None: this machine's).
    pub fn remote_host_of(&self, thread: &ThreadId) -> Option<String> {
        self.entry_for_thread(thread)
            .and_then(|e| e.remote.as_ref())
            .map(|r| r.host.clone())
    }

    /// A bot's worker the host saw running. Work the ledger reserved for this key takes it;
    /// otherwise it is tracked as new work (it still counts toward the fan-out window).
    pub fn observe_worker(
        &mut self,
        bot: &BotId,
        work_key: &str,
        thread: &ThreadId,
        target_machine: Option<String>,
        now_ms: i64,
    ) -> Observed {
        if let Some(i) = self.live_index(thread) {
            self.entries[i].state = WorkState::Running;
            return Observed::Known;
        }
        if let Some(i) = self.index_of(thread) {
            // The worker runs again. Its earlier runs that still wait for their reports keep
            // their own entries; this run gets a new one (a continuation: no fan-out count).
            let before = self.entries[i].clone();
            let seq = self.next_seq();
            self.entries.push(WorkEntry {
                seq,
                state: WorkState::Running,
                requested_at_ms: now_ms,
                started_at_ms: Some(now_ms),
                last_progress_at_ms: now_ms,
                ended_at_ms: None,
                stall_alerted: false,
                stall_waited: false,
                silent_alerted: false,
                asks: BTreeMap::new(),
                asks_unread: false,
                waiting_usage_limit: false,
                run: None,
                last_card_seq: 0,
                report_checked_seq: 0,
                notes: Vec::new(),
                request_id: None,
                ..before
            });
            return Observed::Known;
        }
        let key = normalize_work_key(work_key);
        // Work held for another machine is not taken by a worker seen here: its lane waits for
        // the peer's report.
        if let Some(e) = self.entries.iter_mut().find(|e| {
            &e.bot_id == bot
                && e.work_key == key
                && e.thread_id.is_none()
                && e.remote.is_none()
                && matches!(e.state, WorkState::Queued | WorkState::Running)
        }) {
            e.state = WorkState::Running;
            e.thread_id = Some(thread.clone());
            e.started_at_ms.get_or_insert(now_ms);
            e.last_progress_at_ms = now_ms;
            e.notes.clear();
            return Observed::Bound;
        }
        let stopped = self.stopped_until(bot, &key, now_ms);
        let duplicate_of = self
            .active_index(bot, &key)
            .and_then(|i| self.entries[i].thread_id.clone());
        let tripped_fanout = self.count_fanout(bot, now_ms);
        let seq = self.next_seq();
        self.entries.push(WorkEntry {
            seq,
            work_key: key,
            bot_id: bot.clone(),
            thread_id: Some(thread.clone()),
            target_machine,
            origin: WorkOrigin::Bot,
            task: String::new(),
            notes: Vec::new(),
            state: WorkState::Running,
            requested_at_ms: now_ms,
            started_at_ms: Some(now_ms),
            last_progress_at_ms: now_ms,
            ended_at_ms: None,
            stall_alerted: false,
            stall_waited: false,
            silent_alerted: false,
            asks: BTreeMap::new(),
            asks_unread: false,
            waiting_usage_limit: false,
            run: None,
            last_card_seq: 0,
            report_checked_seq: 0,
            request_id: None,
            remote: None,
        });
        match stopped {
            Some(until_ms) => Observed::StoppedAgain { until_ms },
            None => Observed::New {
                duplicate_of,
                tripped_fanout,
            },
        }
    }

    /// The worker's current run ([WorkEntry::run]). Returns whether it changed. A new run starts
    /// its report search from scratch: the launcher lines searched for the run before may hold
    /// this run's report.
    pub fn set_run(&mut self, thread: &ThreadId, run: RunWatch) -> bool {
        let Some(i) = self.live_index(thread) else {
            return false;
        };
        let e = &mut self.entries[i];
        if e.run.as_ref() == Some(&run) {
            return false;
        }
        if e.run.as_ref().is_some_and(|r| r.run_id != run.run_id) {
            e.report_checked_seq = 0;
        }
        e.run = Some(run);
        true
    }

    /// A card version of a tracked worker: true when it is newer than the last one seen.
    pub fn note_card(&mut self, thread: &ThreadId, card_seq: u64) -> bool {
        let Some(i) = self.live_index(thread) else {
            return false;
        };
        let e = &mut self.entries[i];
        if card_seq <= e.last_card_seq {
            return false;
        }
        e.last_card_seq = card_seq;
        true
    }

    /// The supervisor saw every card up to `card_seq` at `now_ms`.
    pub fn advance_cursor(&mut self, card_seq: u64, now_ms: i64) -> bool {
        if self.card_cursor.is_some_and(|c| c >= card_seq) {
            return false;
        }
        self.card_cursor = Some(card_seq);
        self.card_cursor_at_ms = Some(now_ms);
        true
    }

    pub fn run_end_seen(&self, thread: &ThreadId, run_id: &str) -> bool {
        let key = format!("{thread}:{run_id}");
        self.ended_runs.iter().any(|k| k == &key)
    }

    pub fn remember_run_end(&mut self, thread: &ThreadId, run_id: &str) {
        if self.run_end_seen(thread, run_id) {
            return;
        }
        self.ended_runs.push(format!("{thread}:{run_id}"));
        let over = self.ended_runs.len().saturating_sub(RUN_ENDS_MAX);
        self.ended_runs.drain(..over);
    }

    /// A worker run that ended unseen (stream lag) or after another run of the same worker, and
    /// whose report is missing: its own ended entry (keyed by thread and run), so the
    /// silent-death grace applies to it until its report or its alert. `checked`: launcher log
    /// lines already searched for its report. A live entry that still names this run does not
    /// stop it: that entry moves on to the worker's next run.
    pub fn record_ended(
        &mut self,
        bot: &BotId,
        work_key: &str,
        thread: &ThreadId,
        run: RunWatch,
        ended_at_ms: i64,
        checked: u64,
    ) {
        if self.entries.iter().any(|e| {
            e.thread_id.as_ref() == Some(thread)
                && e.state == WorkState::Ended
                && e.run.as_ref().is_some_and(|r| r.run_id == run.run_id)
        }) {
            return;
        }
        let seq = self.next_seq();
        self.entries.push(WorkEntry {
            seq,
            work_key: normalize_work_key(work_key),
            bot_id: bot.clone(),
            thread_id: Some(thread.clone()),
            target_machine: None,
            origin: WorkOrigin::Bot,
            task: String::new(),
            notes: Vec::new(),
            state: WorkState::Ended,
            requested_at_ms: ended_at_ms,
            started_at_ms: run.started_at_ms,
            last_progress_at_ms: ended_at_ms,
            ended_at_ms: Some(ended_at_ms),
            stall_alerted: false,
            stall_waited: false,
            silent_alerted: false,
            asks: BTreeMap::new(),
            asks_unread: false,
            waiting_usage_limit: false,
            run: Some(run),
            last_card_seq: 0,
            report_checked_seq: checked,
            request_id: None,
            remote: None,
        });
    }

    pub fn set_report_checked(&mut self, thread: &ThreadId, seq: u64) {
        if let Some(i) = self.index_of(thread) {
            let e = &mut self.entries[i];
            e.report_checked_seq = e.report_checked_seq.max(seq);
        }
    }

    /// An ended entry (by its seq) was checked for its report: done when `reported`, else
    /// searched up to `scanned`.
    pub fn settle_ended(&mut self, seq: u64, reported: bool, scanned: u64) {
        if reported {
            self.entries
                .retain(|e| !(e.seq == seq && e.state == WorkState::Ended));
        } else if let Some(e) = self.entries.iter_mut().find(|e| e.seq == seq) {
            e.report_checked_seq = e.report_checked_seq.max(scanned);
        }
    }

    /// The worker made progress: resets its stall clock and its stall alert.
    pub fn progress(&mut self, thread: &ThreadId, now_ms: i64) -> bool {
        let Some(e) = self
            .entries
            .iter_mut()
            .find(|e| e.thread_id.as_ref() == Some(thread) && e.state == WorkState::Running)
        else {
            return false;
        };
        e.last_progress_at_ms = e.last_progress_at_ms.max(now_ms);
        e.stall_alerted = false;
        e.stall_waited = false;
        true
    }

    /// The person waits on the stalled run `run_id` of `thread` (`work_stall_wait`). False when
    /// no running entry of that thread is on that run.
    pub fn stall_wait(&mut self, thread: &ThreadId, run_id: &str) -> bool {
        let Some(e) = self.entries.iter_mut().find(|e| {
            e.thread_id.as_ref() == Some(thread)
                && e.state == WorkState::Running
                && e.run.as_ref().is_some_and(|r| r.run_id == run_id)
        }) else {
            return false;
        };
        if e.stall_alerted {
            e.stall_waited = true;
        }
        true
    }

    /// Set the worker's open asks to `open`: new ones start their clock at `now_ms`, closed
    /// ones are dropped. Returns whether anything changed.
    ///
    /// The stall clock stands still while any ask is open ([super::watchdog::scan]): the worker
    /// waits on a person, however long they take (Akeru's SilenceWatchdog). A closed ask is the
    /// person's answer, so it restarts the clock at `now_ms`: a worker answered after 20
    /// minutes is not reported stalled the moment it resumes.
    pub fn sync_asks(&mut self, thread: &ThreadId, open: &[String], now_ms: i64) -> bool {
        let Some(i) = self.live_index(thread) else {
            return false;
        };
        let e = &mut self.entries[i];
        let was_unread = std::mem::take(&mut e.asks_unread);
        let before = e.asks.len();
        e.asks.retain(|id, _| open.contains(id));
        // Asks that could not be read and are now gone were answered while unread.
        let answered = e.asks.len() != before || (was_unread && open.is_empty());
        if answered {
            e.last_progress_at_ms = e.last_progress_at_ms.max(now_ms);
            e.stall_alerted = false;
            e.stall_waited = false;
        }
        let mut changed = answered || was_unread;
        for id in open {
            if !e.asks.contains_key(id) {
                e.asks.insert(
                    id.clone(),
                    AskWatch {
                        opened_at_ms: now_ms,
                        alerted: false,
                    },
                );
                changed = true;
            }
        }
        changed
    }

    /// Mark whether the live worker entry is paused waiting for a usage-limit reset. Leaving the
    /// wait resets the stall clock so resumed work is not immediately flagged as stalled.
    pub fn set_waiting_usage_limit(
        &mut self,
        thread: &ThreadId,
        waiting: bool,
        now_ms: i64,
    ) -> bool {
        let Some(i) = self.live_index(thread) else {
            return false;
        };
        let e = &mut self.entries[i];
        if e.waiting_usage_limit == waiting {
            return false;
        }
        e.waiting_usage_limit = waiting;
        e.last_progress_at_ms = e.last_progress_at_ms.max(now_ms);
        e.stall_alerted = false;
        e.stall_waited = false;
        true
    }

    /// The worker's card shows open asks its fold could not give: hold its stall clock until a
    /// read settles them ([Self::sync_asks]). Returns whether anything changed.
    pub fn asks_unread(&mut self, thread: &ThreadId) -> bool {
        let Some(i) = self.live_index(thread) else {
            return false;
        };
        !std::mem::replace(&mut self.entries[i].asks_unread, true)
    }

    /// The worker's run ended. `reported` = its result reached the bot: the work is done and
    /// leaves the ledger. Otherwise it waits for the report ([Self::reported]) until the
    /// watchdog's silent-death grace runs out. Either way its lane is free.
    pub fn ended(&mut self, thread: &ThreadId, reported: bool, now_ms: i64) -> Option<Promotion> {
        let i = self.live_index(thread)?;
        let bot = self.entries[i].bot_id.clone();
        let held_lane = self.entries[i].state == WorkState::Running;
        if reported {
            self.entries.remove(i);
        } else {
            let e = &mut self.entries[i];
            e.state = WorkState::Ended;
            e.ended_at_ms.get_or_insert(now_ms);
            e.asks.clear();
            e.asks_unread = false;
            e.waiting_usage_limit = false;
        }
        if held_lane {
            self.promote(&bot, now_ms)
        } else {
            None
        }
    }

    /// The report of the worker's run `run_id` (None: a run the ledger never knew the id of)
    /// reached the bot: that run's ended entry is done; other runs still wait for theirs.
    pub fn reported(&mut self, thread: &ThreadId, run_id: Option<&str>) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| {
            !(e.thread_id.as_ref() == Some(thread)
                && e.state == WorkState::Ended
                && e.run.as_ref().map(|r| r.run_id.as_str()) == run_id)
        });
        self.entries.len() != before
    }

    /// The worker's thread is gone (deleted).
    pub fn removed(&mut self, thread: &ThreadId, now_ms: i64) -> Option<Promotion> {
        self.ended(thread, false, now_ms)
    }

    /// The person stopped work: its key is blocked for `config.stop_cooldown_ms`. With
    /// `thread`, only that worker's queued or running entry leaves the ledger (another worker
    /// on the same key stays tracked, and an earlier run of this worker that ended and still
    /// waits for its report keeps waiting: its silent-death watch is not the stopped run's);
    /// without, every piece of the key does. Each lane freed goes to the next queued piece.
    pub fn stop_by_person(
        &mut self,
        bot: &BotId,
        work_key: &str,
        thread: Option<&ThreadId>,
        now_ms: i64,
    ) -> Vec<Promotion> {
        let key = normalize_work_key(work_key);
        self.block(bot, &key, now_ms);
        let before = self.running(bot);
        self.entries.retain(|e| match thread {
            Some(t) => e.thread_id.as_ref() != Some(t) || e.state == WorkState::Ended,
            None => !(&e.bot_id == bot && e.work_key == key),
        });
        let freed = before.saturating_sub(self.running(bot));
        (0..freed)
            .map_while(|_| self.promote(bot, now_ms))
            .collect()
    }

    /// The person resumed work they stopped: the key is no longer blocked.
    pub fn resume(&mut self, bot: &BotId, work_key: &str) -> bool {
        let key = normalize_work_key(work_key);
        let before = self.stops.len();
        self.stops
            .retain(|s| !(&s.bot_id == bot && s.work_key == key));
        self.stops.len() != before
    }

    /// The person stopped work at `now_ms`: its key is blocked for `config.stop_cooldown_ms`
    /// (STOPPED_AGAIN), and nothing else changes: a worker that went on with a later run keeps
    /// its lane ([super::watchdog]). Returns until when.
    pub fn block(&mut self, bot: &BotId, work_key: &str, now_ms: i64) -> i64 {
        let key = normalize_work_key(work_key);
        let until_ms = now_ms + self.config.stop_cooldown_ms;
        self.stops
            .retain(|s| !(&s.bot_id == bot && s.work_key == key));
        self.stops.push(StopRecord {
            bot_id: bot.clone(),
            work_key: key,
            stopped_at_ms: now_ms,
            until_ms,
        });
        until_ms
    }

    /// Drop stop records that ran out.
    pub fn prune(&mut self, now_ms: i64) {
        self.stops.retain(|s| s.until_ms > now_ms);
    }

    /// Read the ledger; a missing file is an empty ledger.
    pub fn load(path: &Path) -> std::io::Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err),
        }
    }

    /// Write the ledger whole (a unique temp file, then rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension(format!("{}.tmp", crate::util::new_id("w")));
        std::fs::write(&tmp, bytes)
            .and_then(|()| std::fs::rename(&tmp, path))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&tmp);
            })
    }
}

// --- On the host -----------------------------------------------------------------------------

/// The ledger in memory ([super::BotState]), read from disk on first use.
#[derive(Debug, Default)]
pub struct Book {
    loaded: bool,
    /// Changed since the last write (progress clocks are written on the next tick).
    pub(crate) dirty: bool,
    pub(crate) ledger: WorkLedger,
    /// Workers whose start is under way in this process ([LaneHold]); not stored.
    pub(crate) starting: BTreeMap<ThreadId, u32>,
    /// Remote starts under way in this process, by request ([RemoteLaneHold]); not stored.
    pub(crate) remote_starting: BTreeMap<String, u32>,
}

pub fn path(host: &Host) -> PathBuf {
    host.options().data_dir.join(FILE)
}

/// Run `f` on the host's ledger (loaded on first use). A ledger file that cannot be read is
/// kept aside as `bot-work-ledger.json.bad` and the ledger starts empty.
fn book(host: &Host) -> std::sync::MutexGuard<'_, Book> {
    let mut book = host.inner.bot.state().work.lock().expect("work ledger");
    if !book.loaded {
        book.loaded = true;
        let file = path(host);
        match WorkLedger::load(&file) {
            Ok(ledger) => book.ledger = ledger,
            Err(err) => {
                tracing::warn!(%err, "bot work ledger unreadable, starting empty");
                let _ = std::fs::rename(&file, file.with_extension("json.bad"));
            }
        }
    }
    book
}

pub fn with<T>(host: &Host, f: impl FnOnce(&mut WorkLedger) -> T) -> T {
    f(&mut book(host).ledger)
}

/// Write the host's ledger now.
pub fn save(host: &Host) -> std::io::Result<()> {
    let file = path(host);
    let mut book = host.inner.bot.state().work.lock().expect("work ledger");
    if !book.loaded {
        return Ok(());
    }
    book.ledger.save(&file)?;
    book.dirty = false;
    Ok(())
}

/// Change the ledger and write it at once (decisions must survive a restart). All or nothing:
/// the change is made on a copy, and the copy replaces the ledger only once it is on disk, so a
/// failed write leaves no decision behind (no lane reserved for a request that got an error).
pub fn change<T>(host: &Host, f: impl FnOnce(&mut WorkLedger) -> T) -> std::io::Result<T> {
    let mut book = book(host);
    let mut next = book.ledger.clone();
    let out = f(&mut next);
    next.save(&path(host))?;
    book.ledger = next;
    book.dirty = false;
    Ok(out)
}

/// Host integration point for a bot's delegation (the bot's `task.create` / `thread.start`
/// path): decide a request against the host's ledger and keep the decision on disk. A
/// [Promotion] that a later stop, end or abandon makes is delivered to the bot by the watchdog.
pub fn admit(host: &Host, req: WorkRequest, now_ms: i64) -> std::io::Result<Admission> {
    change(host, |l| l.request(req, now_ms))
}

/// The worker for an admitted piece of work exists.
pub fn bind(
    host: &Host,
    bot: &BotId,
    work_key: &str,
    thread: &ThreadId,
    now_ms: i64,
) -> std::io::Result<bool> {
    change(host, |l| l.bind(bot, work_key, thread, now_ms))
}

/// An admitted piece of work could not start; the next queued one is promoted.
pub fn abandon(host: &Host, bot: &BotId, work_key: &str, now_ms: i64) -> std::io::Result<()> {
    change(host, |l| {
        if let Some(p) = l.abandon(bot, work_key, now_ms) {
            super::watchdog::enqueue_promotion(l, p, now_ms);
        }
    })
}

/// The person stopped a bot's work (24-hour STOPPED_AGAIN block).
pub fn stop(host: &Host, bot: &BotId, work_key: &str, now_ms: i64) -> std::io::Result<()> {
    change(host, |l| {
        for p in l.stop_by_person(bot, work_key, None, now_ms) {
            super::watchdog::enqueue_promotion(l, p, now_ms);
        }
    })
}

/// The person resumed work they stopped.
pub fn resume(host: &Host, bot: &BotId, work_key: &str) -> std::io::Result<bool> {
    change(host, |l| l.resume(bot, work_key))
}

/// [change] for a decision that must not be lost (a lane freed, a worker bound): when the file
/// cannot be written the decision stays in memory and the next tick writes it.
fn change_or_later<T>(host: &Host, f: impl FnOnce(&mut WorkLedger) -> T) -> T {
    let mut book = book(host);
    let out = f(&mut book.ledger);
    match book.ledger.save(&path(host)) {
        Ok(()) => book.dirty = false,
        Err(err) => {
            tracing::warn!(%err, "bot work ledger not written; the next tick writes it");
            book.dirty = true;
        }
    }
    out
}

/// Tests: hosts (by data dir) whose bot delegation goes through the ledger without the switch.
#[cfg(test)]
pub(crate) static ADMISSION_ON: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<PathBuf>>,
> = std::sync::LazyLock::new(Default::default);

/// Whether a bot's local child starts go through the ledger: only with the watchdog's switch
/// ([crate::core::HostOptions::bot_watchdog], `GOAT2_BOT_WATCHDOG`, on unless set to 0, false,
/// off or no), whose supervisor frees the lanes they hold.
pub(crate) fn admission_on(host: &Host) -> bool {
    host.options().bot_watchdog || admission_on_in_test(host)
}

#[cfg(test)]
fn admission_on_in_test(host: &Host) -> bool {
    ADMISSION_ON
        .lock()
        .expect("admission switch")
        .contains(&host.options().data_dir)
}

#[cfg(not(test))]
fn admission_on_in_test(_host: &Host) -> bool {
    false
}

/// A lane of the bot's ledger held by one local child start ([admit_child_start]). Dropped
/// before its worker exists (a refusal or an error before [LaneHold::bind]: nothing was made),
/// it frees the lane. Once bound the worker is marked as starting ([starting]: the supervisor
/// never releases it, [super::watchdog]) until the start settles:
/// - [LaneHold::started]: the worker accepted its task; the lane is its own.
/// - [LaneHold::failed], or dropped before [LaneHold::sending] (a call cancelled before its task
///   went): nothing reaches the worker from this start; the lane is freed.
/// - dropped after [LaneHold::sending] (cancelled while the task was under way, outcome unknown,
///   GOAT 1 `ChannelChildWork.ts` markUnknown): the task may be queued for the worker. The lane
///   stays held until the worker answered a later message (its queue drained,
///   [drain_then_settle]); then it is freed only if the worker accepted no input.
///
/// A lane is freed only while no other start of the same worker is under way. A replayed child
/// that already holds its lane gets a hold that is not `admitted`: it only marks its start.
pub(crate) struct LaneHold {
    host: Host,
    bot: BotId,
    request_id: String,
    child: Option<ThreadId>,
    admitted: bool,
    sending: bool,
    settled: bool,
}

impl Book {
    fn mark(&mut self, child: &ThreadId) {
        *self.starting.entry(child.clone()).or_default() += 1;
    }

    fn unmark(&mut self, child: &ThreadId) {
        if let Some(n) = self.starting.get_mut(child) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.starting.remove(child);
            }
        }
    }

    fn write(&mut self, host: &Host) {
        match self.ledger.save(&path(host)) {
            Ok(()) => self.dirty = false,
            Err(err) => {
                tracing::warn!(%err, "bot work ledger not written; the next tick writes it");
                self.dirty = true;
            }
        }
    }
}

/// Whether a start of `child` is under way in this process ([LaneHold]).
#[cfg(test)]
pub(crate) fn starting(host: &Host, child: &ThreadId) -> bool {
    book(host).starting.contains_key(child)
}

/// Settle one start of `child`, under the ledger's lock: an `admitted` lane is freed when no
/// other start of the worker is under way, its entry is still live with no run seen and
/// `free()` (read now, inside the lock) holds. The start's mark goes either way.
fn settle_start(host: &Host, child: &ThreadId, admitted: bool, free: impl FnOnce() -> bool) {
    let mut book = book(host);
    let alone = book.starting.get(child).copied().unwrap_or(0) <= 1;
    let unstarted = book
        .ledger
        .entry_for_thread(child)
        .is_some_and(|e| e.state == WorkState::Running && e.run.is_none());
    if admitted && alone && unstarted && free() {
        let now = super::watchdog::now_ms();
        if let Some(p) = book.ledger.ended(child, true, now) {
            super::watchdog::enqueue_promotion(&mut book.ledger, p, now);
        }
        book.write(host);
    }
    book.unmark(child);
}

/// A start dropped while its task was under way: once `child` answered a later message every
/// message queued before it was handled (an actor takes its messages in order). If the worker
/// then has no accepted input, its task never went and an admitted lane is freed; otherwise the
/// worker runs and its run's end frees the lane. Either way the start is settled.
fn drain_then_settle(host: &Host, child: ThreadId, admitted: bool) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        book(host).unmark(&child);
        return;
    };
    let host2 = host.clone();
    let task = runtime.spawn(async move {
        let _ = crate::core::commands::ask(&host2, &child, |tx| {
            crate::core::actor::Msg::CancelWatchWakes(Vec::new(), tx)
        })
        .await;
        settle_start(&host2, &child, admitted, || {
            host2
                .store()
                .fold(&child)
                .is_none_or(|f| f.counters.inputs == 0)
        });
    });
    host.track(&task);
}

impl LaneHold {
    /// The worker exists (made, not yet sent its task).
    pub(crate) fn bind(&mut self, child: &ThreadId) {
        let mut book = book(&self.host);
        book.mark(child);
        if self.admitted {
            let now = super::watchdog::now_ms();
            book.ledger
                .bind_request(&self.bot, &self.request_id, child, now);
            book.write(&self.host);
        }
        self.child = Some(child.clone());
    }

    /// The worker's task is about to be queued for it: from here a cancelled call leaves the
    /// outcome unknown.
    pub(crate) fn sending(&mut self) {
        self.sending = true;
    }

    /// The worker accepted its task: the lane is its own.
    pub(crate) fn started(mut self) {
        self.settled = true;
        if let Some(child) = &self.child {
            settle_start(&self.host, child, self.admitted, || false);
        }
    }

    /// The start failed for certain (the worker, if made, never got its task or refused it):
    /// an admitted lane goes to the next queued piece.
    pub(crate) fn failed(mut self) {
        self.settled = true;
        self.release();
    }

    fn release(&self) {
        match &self.child {
            Some(child) => settle_start(&self.host, child, self.admitted, || true),
            None if self.admitted => {
                let now = super::watchdog::now_ms();
                let (bot, request_id) = (&self.bot, self.request_id.as_str());
                change_or_later(&self.host, |l| {
                    if let Some(p) = l.abandon_request(bot, request_id, now) {
                        super::watchdog::enqueue_promotion(l, p, now);
                    }
                });
            }
            None => {}
        }
    }
}

impl Drop for LaneHold {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        match self.child.clone() {
            Some(child) if self.sending => {
                tracing::debug!(%child, "bot worker start cancelled while its task was under way; its lane waits for the worker's queue");
                drain_then_settle(&self.host, child, self.admitted);
            }
            _ => self.release(),
        }
    }
}

/// The bot whose thread `caller_thread` is and the durable key of its request, when its
/// delegation goes through the ledger (switch on, a live bot's thread).
fn ledger_caller(
    host: &Host,
    caller_thread: &ThreadId,
    client_request_id: Option<&str>,
) -> Option<(BotId, String)> {
    if !admission_on(host) {
        return None;
    }
    let bot =
        super::registry::bot_of_thread(host, caller_thread).filter(|b| b.archived_at.is_none())?;
    let request_id = client_request_id.map_or_else(
        || crate::util::new_id("req"),
        |key| format!("key:{caller_thread}:{key}"),
    );
    Some((bot.bot_id, request_id))
}

/// The ledger's decision for one delegation of `bot` (request `request_id`), on this machine
/// or on `remote_host`: `Ok(true)` holds a lane for it, `Ok(false)` (remote only) passes it
/// through without one (a keyed retry of work whose worker is known or whose result already
/// came: the peer answers it from its own record), `Err(answer)` starts nothing.
///
/// For remote work everything happens under one lock of the ledger: this call is counted as
/// under way ([Book::remote_starting]) before the decision reads which starts are under way, so
/// no other call can take over a start this one is about to use, and a call that ends without a
/// lane gives its count back in the same lock ([Book::give_up_remote]).
fn decide(
    host: &Host,
    bot: &BotId,
    request_id: &str,
    title: &str,
    task: &str,
    remote_host: Option<&str>,
) -> Result<bool, Box<crate::api::SurfaceResult>> {
    use crate::api::{ErrorCode, SurfaceResult};
    let req = WorkRequest {
        bot_id: bot.clone(),
        work_key: title.to_owned(),
        target_machine: remote_host.map(str::to_owned),
        task: task.to_owned(),
        origin: WorkOrigin::Bot,
        resume: false,
        request_id: Some(request_id.to_owned()),
        remote: remote_host.is_some(),
    };
    let now = super::watchdog::now_ms();
    let remote = remote_host.is_some();
    let (admission, existing_host) = {
        let mut book = book(host);
        if remote
            && (book.ledger.remote_request_bound(bot, request_id)
                || book.ledger.remote_request_settled(request_id))
        {
            return Ok(false);
        }
        if remote {
            book.mark_remote(request_id);
        }
        // Remote starts a call here still holds are never presumed lost
        // ([WorkLedger::request_with]).
        let flying: std::collections::BTreeSet<String> =
            book.remote_starting.keys().cloned().collect();
        let mut next = book.ledger.clone();
        let admission = next.request_with(req, now, |id| flying.contains(id));
        if let Err(err) = next.save(&path(host)) {
            if remote {
                book.give_up_remote(host, bot, request_id, now);
            }
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::Unavailable,
                "work_ledger_unavailable",
                format!("the bot work ledger could not be written; nothing started: {err}"),
                true,
            )));
        }
        book.ledger = next;
        book.dirty = false;
        if remote && !matches!(admission, Admission::Start { .. }) {
            book.give_up_remote(host, bot, request_id, now);
        }
        let existing_host = match &admission {
            Admission::JoinedNote {
                existing_thread_id: Some(t),
            } => book.ledger.remote_host_of(t),
            _ => None,
        };
        (admission, existing_host)
    };
    let key = normalize_work_key(title);
    let quoted = serde_json::to_string(&key).unwrap_or_default();
    let again = match remote_host {
        Some(machine) => format!(
            "call task.create again with title {quoted} and host {}",
            serde_json::to_string(machine).unwrap_or_default()
        ),
        None => format!("call task.create again with title {quoted}"),
    };
    let answer = match admission {
        Admission::Start { .. } => return Ok(true),
        Admission::Queued { position } => SurfaceResult::ok(serde_json::json!({
            "admission": "QUEUED",
            "workKey": key,
            "position": position,
            "next": format!(
                "Every lane of this bot is busy: nothing started and this work waits in its queue (position {position}). GOAT wakes this thread when a lane is free; then {again}."
            ),
        })),
        Admission::JoinedNote {
            existing_thread_id: Some(existing),
        } => match existing_host {
            Some(machine) => SurfaceResult::ok(serde_json::json!({
                "admission": "JOINED_NOTE",
                "workKey": key,
                "existingThreadId": existing,
                "host": machine,
                "next": format!(
                    "Thread {existing} on {} already runs this work: nothing new started. Send what this request adds to {existing} with thread.send (host {}).",
                    serde_json::to_string(&machine).unwrap_or_default(),
                    serde_json::to_string(&machine).unwrap_or_default()
                ),
            })),
            None => SurfaceResult::ok(serde_json::json!({
                "admission": "JOINED_NOTE",
                "workKey": key,
                "existingThreadId": existing,
                "next": format!(
                    "Thread {existing} already runs this work: nothing new started. Send what this request adds to {existing} with thread.send."
                ),
            })),
        },
        Admission::JoinedNote {
            existing_thread_id: None,
        } => SurfaceResult::ok(serde_json::json!({
            "admission": "JOINED_NOTE",
            "workKey": key,
            "next": "This work is already queued or starting: nothing new started. This request's text was added to it and goes with it when it starts.",
        })),
        Admission::StoppedAgain { until_ms } => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "stopped_again",
            format!(
                "STOPPED_AGAIN: the person stopped the work {quoted} less than a day ago; it stays stopped until {} unless the person resumes it. Nothing started.",
                super::watchdog::clock_text(until_ms)
            ),
            false,
        ),
        Admission::FanoutPaused { until_ms } => SurfaceResult::err(
            ErrorCode::ResourceExhausted,
            "fanout_paused",
            format!(
                "RUNAWAY_FANOUT: this bot started too much work too fast; automatic delegation is paused until {}. Nothing started. Finish or stop running work first, or ask the person.",
                super::watchdog::clock_text(until_ms)
            ),
            true,
        ),
    };
    Err(Box::new(answer))
}

/// The ledger's decision for a local child start (`task.create` / `thread.start`) from a bot's
/// own thread, keyed by the child's title (the key the supervisor tracks its worker under):
/// `Ok(Some(hold))` starts it with a lane held, `Ok(None)` leaves the ledger out (switch off,
/// not a bot's thread), `Err(answer)` starts nothing: queued (maxLanes FIFO), joined to the same
/// work (JOINED_NOTE), stopped by the person within a day (STOPPED_AGAIN), runaway fan-out
/// paused, or the ledger file could not be written (no decision kept). The request's durable
/// key is its `clientRequestId`, so a retry, also after a restart, gets the same decision.
pub(crate) fn admit_child_start(
    host: &Host,
    caller_thread: &ThreadId,
    title: &str,
    task: &str,
    client_request_id: Option<&str>,
) -> Result<Option<LaneHold>, Box<crate::api::SurfaceResult>> {
    let Some((bot, request_id)) = ledger_caller(host, caller_thread, client_request_id) else {
        return Ok(None);
    };
    decide(host, &bot, &request_id, title, task, None)?;
    Ok(Some(LaneHold {
        host: host.clone(),
        bot,
        request_id,
        child: None,
        admitted: true,
        sending: false,
        settled: false,
    }))
}

/// A lane of the bot's ledger held by one `task.create` on another machine
/// ([admit_remote_start]). Its worker never has a card here, so the lane is settled by the call
/// and then by the peer's reports:
/// - dropped or [RemoteLaneHold::failed] before [RemoteLaneHold::sending] (refused, unreachable,
///   cancelled before the launch frame left), or [RemoteLaneHold::failed] after it (the peer
///   refused: nothing started there): the lane is freed at once, unless an earlier frame of the
///   same request may have started the work, or another call of the same request still holds it
///   (calls of one request are counted while under way, [Book::remote_starting], and only the
///   last one frees the lane);
/// - [RemoteLaneHold::started]: the peer runs it; its result report frees the lane
///   ([remote_reported]);
/// - dropped after [RemoteLaneHold::sending] (the reply was lost, the outcome is unknown, as
///   GOAT 1 `ChannelChildWork.ts` markUnknown): the lane stays held; a report naming the frame
///   settles it, and a silence of `remote_silence_ms` frees it ([super::watchdog::scan]).
///
/// A keyed retry of a request whose remote worker is known, or whose result already came here
/// ([WorkLedger::remote_settled]), gets a hold that is not `admitted`: it changes nothing (the
/// peer answers the retry from its own record).
pub(crate) struct RemoteLaneHold {
    host: Host,
    bot: BotId,
    request_id: String,
    /// The correlation id of the frame this call sent (None: none left yet).
    sent: Option<String>,
    /// Holds (and counts in [Book::remote_starting]) a lane of the ledger.
    admitted: bool,
    settled: bool,
}

impl Book {
    fn mark_remote(&mut self, request_id: &str) {
        *self
            .remote_starting
            .entry(request_id.to_owned())
            .or_default() += 1;
    }

    /// Unmark one call of the request; returns whether it was the only one under way.
    fn unmark_remote(&mut self, request_id: &str) -> bool {
        let Some(n) = self.remote_starting.get_mut(request_id) else {
            return true;
        };
        let alone = *n <= 1;
        *n = n.saturating_sub(1);
        if *n == 0 {
            self.remote_starting.remove(request_id);
        }
        alone
    }

    /// A call of remote request `request_id` ends without using its lane (refused, no frame
    /// sent): its count goes, and when it was the last call under way a lane its request holds
    /// with nothing sent is freed ([WorkLedger::abandon_remote]).
    fn give_up_remote(&mut self, host: &Host, bot: &BotId, request_id: &str, now_ms: i64) {
        let alone = self.unmark_remote(request_id);
        let before = self.ledger.entries.len();
        if let Some(p) = self
            .ledger
            .abandon_remote(bot, request_id, None, alone, now_ms)
        {
            super::watchdog::enqueue_promotion(&mut self.ledger, p, now_ms);
        }
        if self.ledger.entries.len() != before {
            self.write(host);
        }
    }
}

impl RemoteLaneHold {
    /// The launch frame `correlation_id` is about to leave. It is written first, so a
    /// report that arrives before the reply, or after a restart, finds its work. When it cannot
    /// be written the frame must not leave (Err): nothing could settle what it starts.
    pub(crate) fn sending(&mut self, correlation_id: &str) -> Result<(), String> {
        if self.admitted {
            let (bot, request_id) = (&self.bot, self.request_id.as_str());
            change(&self.host, |l| {
                l.remote_sending(bot, request_id, correlation_id)
            })
            .map_err(|err| err.to_string())??;
        }
        self.sent = Some(correlation_id.to_owned());
        Ok(())
    }

    /// The peer started the work: worker `thread`, reports under `correlation_id` (on a replay
    /// of the request, the first frame's). The lane stays held until a report of it settles it
    /// or the silence bound frees it: an answer alone never proves the work ended.
    pub(crate) fn started(mut self, correlation_id: &str, thread: Option<&ThreadId>) {
        self.settled = true;
        if !self.admitted {
            return;
        }
        let now = super::watchdog::now_ms();
        let mut book = book(&self.host);
        book.unmark_remote(&self.request_id);
        let (bot, request_id) = (&self.bot, self.request_id.as_str());
        book.ledger
            .remote_started(bot, request_id, correlation_id, thread, now);
        book.write(&self.host);
    }

    /// Nothing started on the peer for this call (it refused the frame, or none left).
    pub(crate) fn failed(mut self) {
        self.settled = true;
        self.release();
    }

    fn release(&self) {
        if !self.admitted {
            return;
        }
        let now = super::watchdog::now_ms();
        let mut book = book(&self.host);
        let alone = book.unmark_remote(&self.request_id);
        let (bot, request_id) = (&self.bot, self.request_id.as_str());
        if let Some(p) =
            book.ledger
                .abandon_remote(bot, request_id, self.sent.as_deref(), alone, now)
        {
            super::watchdog::enqueue_promotion(&mut book.ledger, p, now);
        }
        book.write(&self.host);
    }
}

impl Drop for RemoteLaneHold {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        if self.sent.is_some() {
            if self.admitted {
                book(&self.host).unmark_remote(&self.request_id);
                tracing::debug!(bot = %self.bot, "remote bot work launched with no answer; its lane waits for the peer's report or the silence bound");
            }
            return;
        }
        self.release();
    }
}

/// The ledger's decision for a bot's `task.create` on another machine (`remote_host`), with
/// the answers of [admit_child_start]: `Ok(Some(hold))` sends it with a lane held
/// ([RemoteLaneHold]), `Ok(None)` leaves the ledger out, `Err(answer)` sends nothing.
pub(crate) fn admit_remote_start(
    host: &Host,
    caller_thread: &ThreadId,
    title: &str,
    task: &str,
    client_request_id: Option<&str>,
    remote_host: &str,
) -> Result<Option<RemoteLaneHold>, Box<crate::api::SurfaceResult>> {
    let Some((bot, request_id)) = ledger_caller(host, caller_thread, client_request_id) else {
        return Ok(None);
    };
    // Counted as under way and decided under one lock of the ledger ([decide]).
    let admitted = decide(host, &bot, &request_id, title, task, Some(remote_host))?;
    Ok(Some(RemoteLaneHold {
        host: host.clone(),
        bot,
        request_id,
        sent: None,
        admitted,
        settled: false,
    }))
}

/// Hook (a peer's report reached this host, its correlation and peer checked,
/// [crate::mcp::remote_dispatch]): settle the bot's remote work it names. A result
/// (`completed` / `failed`, the worker's own `origin.report` or the run-end report the peer
/// sends for it) frees the work's lane; progress and questions restart its silence clock.
pub(crate) fn remote_reported(
    host: &Host,
    correlation_id: &str,
    remote_thread: &ThreadId,
    status: crate::api::OriginReportStatus,
) {
    use crate::api::OriginReportStatus;
    let kind = match status {
        OriginReportStatus::Completed | OriginReportStatus::Failed => RemoteReport::Result,
        OriginReportStatus::NeedsInput => RemoteReport::NeedsInput,
        OriginReportStatus::Progress => RemoteReport::Progress,
    };
    let now = super::watchdog::now_ms();
    let mut book = book(host);
    match book
        .ledger
        .remote_report_as(correlation_id, remote_thread, kind, now)
    {
        None => {}
        // A sign of life: written with the next tick, as a card's progress is.
        Some(RemoteSettled::Alive) => book.dirty = true,
        Some(RemoteSettled::Done(promotion)) => {
            if let Some(p) = promotion {
                super::watchdog::enqueue_promotion(&mut book.ledger, p, now);
            }
            book.write(host);
        }
    }
}

/// A keyed retry that finds its child made but never sent its task (a crash or a cancelled call
/// between the steps, or a lane the supervisor released since): the child takes a lane before
/// its task goes. Same answers as [admit_child_start], keyed by the child's title. A child that
/// holds its lane already gets a hold that only marks its start ([starting]), so the
/// supervisor does not release that lane while the task is under way.
pub(crate) fn admit_replayed_child(
    host: &Host,
    caller_thread: &ThreadId,
    child: &goat2_contracts::ThreadCard,
    task: &str,
    client_request_id: Option<&str>,
) -> Result<Option<LaneHold>, Box<crate::api::SurfaceResult>> {
    if !admission_on(host) {
        return Ok(None);
    }
    let Some(bot) =
        super::registry::bot_of_thread(host, caller_thread).filter(|b| b.archived_at.is_none())
    else {
        return Ok(None);
    };
    // Checked and marked under one lock: the supervisor's release ([super::watchdog]) checks
    // the mark under the same lock, so it cannot free the lane in between.
    let held = {
        let mut book = book(host);
        let live = book.ledger.has_live(&child.id);
        if live {
            book.mark(&child.id);
        }
        live
    };
    if held {
        return Ok(Some(LaneHold {
            host: host.clone(),
            bot: bot.bot_id,
            request_id: String::new(),
            child: Some(child.id.clone()),
            admitted: false,
            sending: false,
            settled: false,
        }));
    }
    let hold = admit_child_start(host, caller_thread, &child.title, task, client_request_id)?;
    Ok(hold.map(|mut hold| {
        hold.bind(&child.id);
        hold
    }))
}

/// The supervisor's release of an admitted worker that never got its task: under one lock, the
/// worker must not be starting ([starting]), its entry must still be live with no run seen, and
/// `never_ran` (read from the store now, inside the lock) must hold. A start marks the worker
/// under the same lock before its task can go, so it cannot slip in between. Returns whether the
/// lane was freed.
pub(crate) fn release_if_never_started(
    host: &Host,
    thread: &ThreadId,
    now_ms: i64,
    never_ran: impl FnOnce() -> bool,
) -> bool {
    let mut book = book(host);
    let unstarted = book
        .ledger
        .entry_for_thread(thread)
        .is_some_and(|e| e.state == WorkState::Running && e.run.is_none());
    if book.starting.contains_key(thread) || !unstarted || !never_ran() {
        return false;
    }
    if let Some(p) = book.ledger.ended(thread, true, now_ms) {
        super::watchdog::enqueue_promotion(&mut book.ledger, p, now_ms);
    }
    book.write(host);
    true
}
