//! Host core: shared state, the write path (append + broadcast), and startup settlement.
//!
//! Every thread has an actor (`actor.rs`) that owns its mailbox and lane: one run at a time,
//! follow-up modes, engine process, timers. Shared state here is what crosses threads: the
//! store, the scheduler, MCP tokens, the per-thread runtime snapshot MCP callers read, child
//! waiters, live broadcast channels and bots.

pub mod actor;
pub mod card_forward;
pub(crate) mod child_preparation;
pub(crate) mod command_lock;
pub mod presence;
pub(crate) use goat2_host_ports::core::command_receipts;
#[cfg(test)]
pub(crate) mod bot_work_kind_tests;
pub mod commands;
#[cfg(test)]
mod context_screen_tests;
mod disk_reader;
pub use disk_reader::DiskReader;
mod card_overlay;
mod child_plan;
#[cfg(test)]
mod command_tail_tests;
mod disk_schedule;
pub mod external_mailbox;
#[cfg(test)]
mod external_mailbox_tests;
mod folder_status;
pub(crate) mod fork;
pub(crate) mod handoff;
mod host_adapters;
mod host_background;
mod host_lifecycle;
mod host_maintenance;
mod host_open;
mod host_options;
mod host_pressure;
mod host_publish;
mod host_runs;
mod host_services;
mod host_threads;
mod host_tokens;
pub mod inbox_feed;
pub mod instructions;
pub mod live_residency;
#[cfg(test)]
mod live_residency_tests;
pub(crate) mod mcp_lazy;
pub mod mcp_ops;
#[cfg(all(test, unix))]
mod mcp_telemetry_tests;
mod mcp_terminal;
#[cfg(all(test, unix))]
mod mcp_terminal_tests;
pub mod memory_withdraw;
#[cfg(test)]
mod memory_withdraw_tests;
pub mod phone_policy;
pub(crate) mod pr_sync;
pub(crate) mod pr_watch;
mod pressure_schedule;
pub mod production;
pub mod provider_wait;
mod providers_host;
pub(crate) mod queue_policy;
mod queued_start;
pub mod remote_mcp_tunnel;
#[cfg(test)]
mod remote_mcp_tunnel_tests;
pub mod repository_keys;
mod restart_recovery_helpers;
pub mod sched;
pub(crate) mod secret_ledger;
pub mod settle;
pub(crate) mod side_chat;
#[cfg(test)]
mod start_gate_tests;
mod stop_agents;
pub(crate) mod tool_images;
pub(crate) mod wait_promotion;
use card_overlay::project_card_pull_requests;
pub(crate) use child_plan::{
    check_child_plan_support, check_child_plan_support_now, child_interaction_mode,
};
pub(crate) use folder_status::folders_not_responding;
use host_adapters::{HostMemoryLabels, RegistryUsage, SignInValues};
use host_maintenance::read_os_group_rss_snapshot;
use host_options::platform_sandbox_probe;
pub use host_options::{HostOptions, SandboxProbeRunner, StartDispatchHook, StopRequestHook};
pub use queued_start::QueuedStart;
use queued_start::{load_held_queues, save_held_queues};

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Default concurrent busy-child cap per parent thread (GOAT 1 owner profile `maxLanes: 32`,
/// `packages/contracts/src/permissionProfiles.ts:67 @ 916b5ccc1b2`).
pub const DEFAULT_MAX_CHILDREN_PER_PARENT: usize = 32;

#[cfg(test)]
static FAIL_PUBLISHED_DELETE: OnceLock<Mutex<HashSet<ThreadId>>> = OnceLock::new();

// The Plan-mode helpers live in goat2-host-ports (PART_HOT Wave 2 W2-ports): the MCP router, the WebSocket
// router and core all refuse writes with them.
pub use goat2_host_ports::core::{
    interaction_mode_escalation_denied_error, is_plan_mode_card, is_plan_mode_selection,
    options_drop_plan_mode, plan_mode_options_of, plan_mode_read_only_error,
};

/// How long the host waits for all engine sessions together at shutdown before it kills the
/// process groups of those that did not stop (the desktop's and `goat2-host stop`'s waits cover it).
pub const ENGINE_SHUTDOWN_BUDGET: Duration = Duration::from_secs(3);
const MERGE_SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

/// Updates `cards_tx` keeps for a slow subscriber. A card relay the store dropped hands on the
/// store's whole channel (1024 cards, lane A `SUB_CAPACITY`) and its catch-up at once
/// ([card_forward]); twice that leaves subscribers room to read the burst without lagging.
const CARDS_TX_CAPACITY: usize = 2048;

/// An engine start admitted before shutdown (see `Inner::starting`).
struct StartInFlight {
    /// The engine's process group once the factory produced it.
    group: Option<i32>,
    task: Option<tokio::task::AbortHandle>,
}

/// An engine session retired without waiting on it ([Host::retire_engine_session]) whose
/// shutdown is still running.
struct RetiringEngine {
    /// Its withdrawal (if any) and shutdown, bounded, then the kill of its group if needed.
    task: tokio::task::JoinHandle<()>,
    group: Option<i32>,
    /// Set when host shutdown ends the engine first (see [StopWithdrawal::host_stopped]).
    host_stopped: Option<Arc<std::sync::atomic::AtomicBool>>,
}

/// P0-01.8: the memory withdrawal a stop waits for before it sends an engine's shutdown
/// (`Actor::withdrawal_before_stop`), shared by the actor's stop and the retirement of an
/// unresponsive session.
pub(crate) struct StopWithdrawal {
    /// Turns true once the withdrawal call has answered (or failed, or reached its bound) and
    /// its result is counted.
    pub(crate) ended: tokio::sync::watch::Receiver<bool>,
    /// Set when the stop gave up waiting: a failure of the call after that is the stop's doing
    /// and is not counted.
    pub(crate) host_stopped: Arc<std::sync::atomic::AtomicBool>,
    /// How long the stop waits: the call's own bound and a margin for a call task that never got
    /// to run.
    pub(crate) wait: Duration,
}

impl StopWithdrawal {
    /// Waits for the withdrawal's verdict within [Self::wait]; a wait that ends there marks the
    /// stop as the cause of any later failure.
    pub(crate) async fn wait(mut self) {
        if tokio::time::timeout(self.wait, self.ended.wait_for(|ended| *ended))
            .await
            .is_err()
        {
            self.host_stopped
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

use goat2_contracts::limits::{
    CHILD_WAKE_COALESCE_MS, COLLECT_WINDOW_MS, ENGINE_GROUP_MEMORY_LIMIT_BYTES,
    ENGINE_IDLE_STOP_SECS, ENGINE_MEMORY_SAMPLE_SECS, ENGINE_MEMORY_WARN_PERCENT,
    MAX_CONCURRENT_STARTS,
};
use goat2_contracts::{
    BotId, BotProfile, ChildResultStatus, ContentStreamKind, ItemId, LogEvent, NotifyKind,
    RequestId, RunId, ThreadCursor, ThreadId, ThreadKind, text::utf16_len,
};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::api::{CardUpdate, McpGrant, ReportOutcome, StreamingItem, ThreadLive};
use crate::engine::{EngineFactory, EngineSession};
use crate::stall::StallRecorder;
use crate::store::{Appended, StoreResult, ThreadStore};
use actor::Msg;
use sched::Scheduler;

/// What MCP callers and other threads may read about a thread without asking its actor.
#[derive(Debug, Clone, Default)]
pub struct Runtime {
    pub can_promote_to_steer: Option<bool>,
    pub kind: Option<ThreadKind>,
    pub parent: Option<ThreadId>,
    /// Bumped on every engine start or resume.
    pub process_generation: u64,
    pub session_alive: bool,
    pub active_run: Option<RunId>,
    /// Native turn when the engine has acknowledged it; MCP can also run during start.
    pub screen_turn_id: Option<String>,
    /// A stop or interrupt has reached the run. Cleared when the run ends or a new run is
    /// published; never cleared for the same run while it is stopping.
    pub stopping: bool,
    /// Engine-native subagents of this session still working (they outlive their turn and keep
    /// the engine; stopping the host ends them too).
    pub live_subagents: usize,
    /// A run is active or inputs are queued.
    pub busy: bool,
    /// `thread.report_result` for the active run.
    pub report: Option<(ReportOutcome, String)>,
    /// `user.send` kinds already sent in the active run.
    pub notified: HashSet<NotifyKind>,
    /// Final answer text of the active run so far.
    pub last_answer: String,
    /// The active run's scheduler slot, parked while the run waits on a child.
    pub run_slot: Option<Arc<sched::RunSlot>>,
    /// A write to the thread's log failed: no further write or run until the host restarts.
    /// In memory only (a restart clears it); served on the thread's card as `fenced`.
    pub fenced: Option<goat2_contracts::ThreadFence>,
    /// The active run waits on its model ([provider_wait]): in memory only, served on the
    /// thread's card as `providerWait`.
    pub provider_wait: Option<goat2_contracts::ProviderWait>,
    /// True when the latest run started solely from a non-terminal PR watch progress wake with no
    /// human steer (v1 `latestRunBackgroundWake`, `threadShellProjection.ts:528-543`). Served as
    /// wire-only `ThreadCard.backgroundWake`.
    pub latest_run_background_wake: bool,
    /// A queued start waits behind an active native turn (`startHold`): in memory only, served
    /// on the thread's card as `startHold`.
    pub start_hold: Option<goat2_contracts::RunStartHold>,
    /// Run currently awaiting `start_turn` / `start_continuation`, used to ignore lagging
    /// `StartHoldChanged(Some)` events after the start settles.
    pub start_hold_pending_run: Option<RunId>,
    /// Live engine session while `begin_run` awaits `start_turn` / `start_continuation`, so
    /// `stop_held_turn` and `stop_thread` reach the engine immediately without queueing behind
    /// the actor's inline start await.
    pub(crate) pending_start: Option<PendingStart>,
    /// Stops and cancels that found no start registered and went to the actor
    /// ([Host::stop_thread], [Host::cancel_task], [Host::stop_for_capability_change]): a start that
    /// registers while one is armed registers already stopped, so it never reaches the engine.
    pub(crate) stop_requests: Vec<StopRequest>,
    /// Out-of-band interrupts of a stopped start still on their way to the engine: they name no
    /// turn, so the thread's next start does not dispatch until they were delivered or abandoned.
    pub(crate) start_interrupts: StartInterruptFence,
    /// The session (process generation) whose next turn waits on [Runtime::start_interrupts],
    /// and when that wait runs past the stop grace.
    pub(crate) start_interrupts_overdue_at: Option<(u64, tokio::time::Instant)>,
    /// A waiter is armed to wake the actor when those interrupts settle or the wait is due.
    pub(crate) start_interrupts_waiter: bool,
    /// An interrupt/stop was requested for an active run (`runStop`): in memory only, served on
    /// the thread's card as `runStop`.
    pub run_stop: Option<goat2_contracts::RunStopState>,
    /// A start in flight on an engine that reports TurnStarted: its run is published for the
    /// agent's GOAT calls only once the engine says the turn GOAT started is running.
    pub start_gate: Option<StartGate>,
    /// Server-provided screen binding hints derived from trusted `context_records` in the active
    /// run (and merged from trusted steered inputs). Never populated from untrusted display text.
    pub screen_binding_hints: crate::screen::ScreenBindingHints,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StartDispatchPhase {
    /// Registered before pre-start awaits (e.g. memory recall); `session.start_turn` has not
    /// been called yet.
    Preparing,
    /// Actor has armed dispatch and is calling / awaiting `session.start_turn` or
    /// `session.start_continuation`.
    Dispatching,
    /// Stop arrived while still `Preparing`; actor must skip `session.start_turn` completely.
    CancelledBeforeStart,
    /// Stop arrived while `Dispatching`.
    StopRequested,
}

#[derive(Clone)]
pub(crate) struct PendingStart {
    pub(crate) run_id: RunId,
    pub(crate) session: Arc<dyn goat2_engine_api::EngineSession>,
    /// Set by any stop of this start (a person's Stop or task.cancel); [PendingStart::stop_cause]
    /// says which.
    pub(crate) stopped_by_person: Arc<std::sync::atomic::AtomicBool>,
    /// The first stop's cause, written before [PendingStart::stopped_by_person] is set.
    pub(crate) stop_cause: Arc<Mutex<Option<StartStopCause>>>,
    pub(crate) stop_notify: Arc<tokio::sync::Notify>,
    pub(crate) phase: StartDispatchPhase,
}

/// Why a start was stopped while `begin_run` waited on it, and what its run records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StartStopCause {
    /// A person's Stop: the run ends stopped by a person, and the queue is held.
    Person,
    /// An unmarked stop without hold (an agent's `thread.stop`, a peer's stop): stopped, by no
    /// one recorded.
    Stop,
    /// `task.cancel`: the run records the cancel's reason and origin, as a cancel of a running
    /// run does (`Msg::CancelTask`).
    Cancel {
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
    },
}

impl StartStopCause {
    /// `run.finished` `stoppedBy` of the stopped run.
    pub(crate) fn stopped_by(&self) -> Option<goat2_contracts::StoppedBy> {
        match self {
            Self::Person => Some(goat2_contracts::StoppedBy::Person),
            Self::Stop => None,
            Self::Cancel { stopped_by, .. } => stopped_by.clone(),
        }
    }

    /// Whether the queue is held once the engine accepted the stopped turn, as the same stop of a
    /// running run holds it: a person's Stop does, an unmarked stop does not, a cancel only with
    /// an origin (`Msg::CancelTask` holds for a typed cancel). A start the engine never accepted
    /// is always held: its inputs go back to the queue and must not start again at once.
    pub(crate) fn holds_once_accepted(&self) -> bool {
        match self {
            Self::Person => true,
            Self::Stop => false,
            Self::Cancel { stopped_by, .. } => stopped_by.is_some(),
        }
    }

    /// The reason a run the engine never took finishes with.
    pub(crate) fn unstarted_reason(&self) -> String {
        match self {
            Self::Person | Self::Stop => "stopped".to_owned(),
            Self::Cancel { reason, .. } => reason.clone().unwrap_or_else(|| "cancelled".to_owned()),
        }
    }

    /// The interruption (reason, stoppedBy) an accepted run records. An unmarked stop and a
    /// cancel without a reason record none, as `Msg::Stop` without hold and `Msg::CancelTask` on
    /// a running run do.
    pub(crate) fn interruption(
        &self,
    ) -> Option<(Option<String>, Option<goat2_contracts::StoppedBy>)> {
        match self {
            Self::Person => Some((None, Some(goat2_contracts::StoppedBy::Person))),
            Self::Stop => None,
            Self::Cancel {
                reason: Some(reason),
                stopped_by,
            } => Some((Some(reason.clone()), stopped_by.clone())),
            Self::Cancel { reason: None, .. } => None,
        }
    }
}

impl std::fmt::Debug for PendingStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingStart")
            .field("run_id", &self.run_id)
            .field("phase", &self.phase)
            .field(
                "stopped_by_person",
                &self
                    .stopped_by_person
                    .load(std::sync::atomic::Ordering::SeqCst),
            )
            .finish()
    }
}

/// A stop or cancel that found no start of its thread registered and asked the actor instead
/// ([Runtime::stop_requests]). While armed, a start that registers takes it and registers already
/// stopped with its cause, but only while the request's own actor message is still unanswered
/// (`answer`): once the actor answered (or dropped) that message, the request stops nothing, and
/// no other message can retire it. Its requester withdraws it once answered.
#[derive(Clone)]
pub(crate) struct StopRequest {
    pub(crate) token: u64,
    pub(crate) cause: StartStopCause,
    /// The Pool brain deadline of the call it came from: past it, the request stops nothing.
    pub(crate) deadline: Option<goat2_host_ports::brain_deadline::BrainDeadline>,
    pub(crate) armed: bool,
    /// Whether the request's own actor message was answered yet.
    pub(crate) answer: Arc<dyn StopAnswer>,
    /// The run whose start this request stopped at registration.
    pub(crate) stopped_run: Option<RunId>,
}

impl std::fmt::Debug for StopRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StopRequest")
            .field("token", &self.token)
            .field("cause", &self.cause)
            .field("deadline", &self.deadline)
            .field("armed", &self.armed)
            .field("answered", &self.answer.answered())
            .field("stopped_run", &self.stopped_run)
            .finish()
    }
}

/// The answer state of a stop request's own actor message ([StopRequest::answer]).
pub(crate) trait StopAnswer: Send + Sync {
    /// The actor answered the message, or dropped it unanswered.
    fn answered(&self) -> bool;
}

/// Counts out-of-band interrupts still on their way to the engine, per engine session (process
/// generation) of a thread ([Runtime::start_interrupts]); each [StartInterruptGuard] counts one
/// until dropped. Such an interrupt names no turn and reaches only its own session.
#[derive(Clone, Default)]
pub(crate) struct StartInterruptFence(Arc<StartInterruptFenceState>);

#[derive(Default)]
struct StartInterruptFenceState {
    outstanding: Mutex<HashMap<u64, usize>>,
    settled: tokio::sync::Notify,
}

impl StartInterruptFence {
    /// Counts one interrupt to session `process_generation` until the returned guard is dropped
    /// (delivered or abandoned).
    pub(crate) fn arm(&self, process_generation: u64) -> StartInterruptGuard {
        *self
            .0
            .outstanding
            .lock()
            .expect("start interrupts")
            .entry(process_generation)
            .or_default() += 1;
        StartInterruptGuard {
            fence: self.clone(),
            process_generation,
        }
    }

    pub(crate) fn outstanding(&self, process_generation: u64) -> usize {
        self.0
            .outstanding
            .lock()
            .expect("start interrupts")
            .get(&process_generation)
            .copied()
            .unwrap_or(0)
    }

    /// Waits until no interrupt to session process_generation is outstanding.
    pub(crate) async fn settled(&self, process_generation: u64) {
        loop {
            let notified = self.0.settled.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.outstanding(process_generation) == 0 {
                return;
            }
            notified.await;
        }
    }
}

impl std::fmt::Debug for StartInterruptFence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let outstanding = self
            .0
            .outstanding
            .lock()
            .map(|map| map.clone())
            .unwrap_or_default();
        f.debug_struct("StartInterruptFence")
            .field("outstanding", &outstanding)
            .finish()
    }
}

/// [Host::start_interrupts_state].
pub(crate) enum StartInterrupts {
    Clear,
    /// Within the stop grace: wait (recheck at its end).
    Waiting {
        fence: StartInterruptFence,
        recheck_at: tokio::time::Instant,
    },
    /// Past the stop grace.
    Overdue {
        fence: StartInterruptFence,
        recheck_at: tokio::time::Instant,
    },
}

/// One outstanding out-of-band interrupt ([StartInterruptFence::arm]).
pub(crate) struct StartInterruptGuard {
    fence: StartInterruptFence,
    process_generation: u64,
}

impl Drop for StartInterruptGuard {
    fn drop(&mut self) {
        let state = &self.fence.0;
        if let Ok(mut outstanding) = state.outstanding.lock()
            && let Some(count) = outstanding.get_mut(&self.process_generation)
        {
            *count -= 1;
            if *count == 0 {
                outstanding.remove(&self.process_generation);
            }
        }
        state.settled.notify_waiters();
    }
}

/// The binding of a starting run to the agent's GOAT calls, for engines whose
/// EngineSession::reports_turn_started is true (E-RACE, owner waiver 2026-11-29). Until the
/// engine's TurnStarted names this run, a call is held (bounded) instead of being counted for
/// it: during Codex's start guard an older turn GOAT stopped can still call GOAT with the same
/// engine-process token.
#[derive(Debug, Clone)]
pub struct StartGate {
    pub run_id: RunId,
    pub process_generation: u64,
    pub slot: Arc<sched::RunSlot>,
    pub state: Arc<tokio::sync::watch::Sender<GateState>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateState {
    /// The start is in flight and the engine has not said the turn runs.
    Waiting,
    /// TurnStarted named this run: it is the active run.
    Bound,
    /// The start ended without the turn running (declined, refused, unknown, finished first).
    Refused,
}

impl StartGate {
    pub fn current(&self) -> GateState {
        *self.state.borrow()
    }
}

/// Waiting becomes Refused; a bound gate stays bound. True when it changed.
fn refuse(state: &mut GateState) -> bool {
    if *state == GateState::Waiting {
        *state = GateState::Refused;
        true
    } else {
        false
    }
}

pub use goat2_host_engines::SigninLink;

/// Last sequence number given out, and each open link with the number it was set with.
type SigninLinks = (u64, HashMap<RequestId, (u64, SigninLink)>);

/// A finished child run, as delivered to waiters and the parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildOutcome {
    pub child_thread_id: ThreadId,
    pub child_run_id: Option<RunId>,
    pub status: ChildResultStatus,
    pub summary: String,
    pub cursor: ThreadCursor,
}

/// A parent run blocked on a child (`thread.start {mode: wait}` or `thread.wait`).
pub struct Waiter {
    caller_thread: ThreadId,
    pub parent_run: RunId,
    pub tx: oneshot::Sender<ChildOutcome>,
    detached: Arc<std::sync::atomic::AtomicBool>,
    deliver_if_detached: bool,
}

/// A running engine process: (process generation, session).
pub type LiveSession = (u64, Arc<dyn EngineSession>);

struct LiveThread {
    tx: broadcast::Sender<ThreadLive>,
    streaming: Vec<StreamingText>,
    running_items: HashMap<ItemId, Arc<goat2_contracts::TurnItem>>,
    /// Items of the current run whose stream ended ([Host::stream_done]): a late delta for one
    /// (a driver's trailing delta after the item completed) is dropped, never starting a new
    /// stream after the item.completed. Cleared with the streams at the run's end
    /// ([Host::stream_clear]); deltas of an ended run are dropped by the actor (turn check).
    ended: std::collections::HashSet<ItemId>,
    /// Its latest watch or creation ([live_residency::next_use]): idle entries over the budget
    /// go least recently used first.
    last_use: u64,
}

/// Text of an unfinished item, with where its item began: the log head and the time of its first
/// delta (a side chat places it among the parent's messages, side_chat.rs).
///
/// A stream is live while it is in its thread's [LiveThread::streaming]. It leaves that list
/// BEFORE the line that ends it is appended (stream_done before the item's item.completed,
/// stream_clear before the run's cut items and run.finished, actor.rs), so a subscriber that
/// finds it live ([Host::live_streams]) and sends its text sends it before that line. Command and
/// file-change output streams are never persisted (no item.completed is written for them); they
/// only leave the live list at the run's end.
#[derive(Clone)]
struct StreamingText {
    item_id: ItemId,
    /// Host-unique ([STREAM_IDS]): what a subscriber asks [Host::live_streams] about.
    stream: u64,
    kind: ContentStreamKind,
    /// The stream from `base` on: all of it, except a `command_output` item keeps its last
    /// [goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16] units (v1 CommandOutputHub.ts).
    text: String,
    /// UTF-16 units of the whole stream so far: the next append's offset.
    units: u64,
    /// UTF-16 units dropped before `text`.
    base: u64,
    /// When it was last written, for the live command limit (least recently written loses its
    /// tail).
    written: u64,
    after_seq: u64,
    at: String,
}

/// Orders streaming writes host-wide ([StreamingText::written]).
static STREAM_WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Stream ids, host-wide and never reused while the host runs ([StreamingText::stream]).
static STREAM_IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl StreamingText {
    /// Append `text` and keep a `command_output` item to its tail; returns the offset it went at.
    fn push(&mut self, text: &str) -> u64 {
        let offset = self.units;
        self.text.push_str(text);
        self.units += utf16_len(text);
        self.written = STREAM_WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.kind == ContentStreamKind::CommandOutput {
            let max = goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16 as u64;
            if self.units - self.base > max + crate::util::command_tail_slack() {
                self.base +=
                    crate::util::keep_utf16_tail(&mut self.text, self.units - self.base, max);
            }
        }
        offset
    }

    /// What a snapshot sends: at most the limit's tail, with its base.
    fn sendable(&self) -> (u64, &str) {
        if self.kind != ContentStreamKind::CommandOutput {
            return (self.base, &self.text);
        }
        let max = goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16 as u64;
        let (cut, dropped) = crate::util::utf16_tail(&self.text, self.units - self.base, max);
        (self.base + dropped, &self.text[cut..])
    }

    fn holds_command_tail(&self) -> bool {
        self.kind == ContentStreamKind::CommandOutput && !self.text.is_empty()
    }
}

/// At most [goat2_contracts::limits::COMMAND_OUTPUT_LIVE_MAX] streaming `command_output` items
/// keep a tail host-wide: past it the least recently written one drops its text (its length and
/// base stay, so later appends keep their offsets and a snapshot starts at its end).
fn bound_command_tails(live: &mut HashMap<ThreadId, LiveThread>) {
    loop {
        let tails = live
            .values()
            .flat_map(|t| t.streaming.iter())
            .filter(|s| s.holds_command_tail())
            .count();
        if tails <= goat2_contracts::limits::COMMAND_OUTPUT_LIVE_MAX {
            return;
        }
        let Some(oldest) = live
            .values_mut()
            .flat_map(|t| t.streaming.iter_mut())
            .filter(|s| s.holds_command_tail())
            .min_by_key(|s| s.written)
        else {
            return;
        };
        oldest.text.clear();
        oldest.base = oldest.units;
    }
}

fn disk_rank(
    value: (u64, u64),
    settings: &crate::pressure::Settings,
) -> (crate::pressure::Level, u64) {
    let sample = crate::pressure::Sample {
        disk_available_bytes: Some(value.0),
        disk_total_bytes: Some(value.1),
        ..Default::default()
    };
    (
        crate::pressure::classify(&sample, settings, 1.0).0,
        u64::MAX
            - ((value.0 as u128 * u64::MAX as u128 / value.1 as u128).min(u64::MAX as u128) as u64),
    )
}

struct DiskOverflow {
    key: goat2_fleet::probe::DiskVolumeKey,
    path: PathBuf,
    aliases: Vec<PathBuf>,
    since: std::time::SystemTime,
    sequence: Option<u64>,
    _hold: Option<sched::AdmissionHold>,
}

pub struct Inner {
    doorbell: OnceLock<crate::push::doorbell::Doorbell>,
    pub opts: HostOptions,
    /// Read-state re-sends (mark_read) of this process, one entry per thread with the newest cardSeq
    /// at its latest mark ([Host::read_refreshed_since]). Never evicted, so a subscriber away for any
    /// number of marks gets them all when it resumes; it holds at most one entry per thread.
    read_refreshes: Mutex<HashMap<ThreadId, u64>>,
    /// The repository key of each card folder, served on every card ([repository_keys]).
    pub(crate) repository_keys: repository_keys::RepositoryKeys,
    /// The latest storage cleanup report (P5-W, C5-37; worktree/storage.rs).
    pub storage_cleanup: crate::worktree::storage::StorageCleanup,
    /// The worktree snapshot ledger (worktree/snapshot.rs): one per host, so its lock covers every
    /// writer of `<data dir>/worktree-snapshots.json`.
    pub worktree_snapshots: crate::worktree::snapshot::SnapshotStore,
    pub store: Arc<dyn ThreadStore>,
    /// The private local artifact store when `artifacts_store_enabled` is on and it opened
    /// ([crate::artifacts]).
    pub(crate) artifacts: Option<goat2_host_store::artifacts::ArtifactStore>,
    /// Rendered artifact frames and their storage bridge (GOAT Artifacts P1-C), while the store is
    /// open.
    pub(crate) artifact_render:
        Option<Arc<goat2_host_assets::artifact_render::ArtifactRenderService>>,
    /// Committed artifact changes for `subscribe_artifacts` (GOAT Artifacts P1-B).
    pub(crate) artifact_updates: tokio::sync::broadcast::Sender<crate::api::ArtifactUpdate>,
    /// Serializes each artifact write with its publication, so subscribers see changes in commit
    /// order ([crate::mcp::artifacts]).
    pub(crate) artifact_write_order: std::sync::Mutex<()>,
    /// The approval gates' per-thread view of the log (gate_log.rs): a gated call reads only the
    /// lines written since the previous one.
    pub gate_logs: crate::gate_log::GateLogs,
    /// Title generations at once (thread_actions/title.rs): one, apart from the run start slots
    /// so a slow title never holds up a thread's start.
    pub title_jobs: Arc<tokio::sync::Semaphore>,
    /// Threads with a title job running (thread_actions/title.rs): a pending request whose job is
    /// gone (its completion could not be saved) is settled by the next request.
    pub title_running: Mutex<std::collections::HashSet<ThreadId>>,
    pub sched: Arc<Scheduler>,
    pub pressure: Arc<crate::pressure::Monitor>,
    pressure_now: tokio::sync::watch::Sender<crate::pressure::Snapshot>,
    /// The last machine reading and this machine's name and id, for the fleet feed (lane R-E).
    fleet_reading: Mutex<Option<goat2_fleet::Reading>>,
    disk_reader: disk_reader::DiskService,
    disk_volumes: Mutex<HashMap<goat2_fleet::probe::DiskVolumeKey, (PathBuf, u64, u64)>>,
    disk_aliases: Mutex<HashMap<PathBuf, goat2_fleet::probe::DiskVolumeKey>>,
    disk_versions: Mutex<HashMap<goat2_fleet::probe::DiskVolumeKey, u64>>,
    disk_retired: Mutex<HashMap<goat2_fleet::probe::DiskVolumeKey, u64>>,
    disk_overflow: Mutex<Option<DiskOverflow>>,
    disk_refresh: tokio::sync::Notify,
    pressure_refresh: Arc<tokio::sync::Notify>,
    disk_sequence_floor: std::sync::atomic::AtomicU64,
    resource_sampled: std::sync::atomic::AtomicBool,
    pressure_feed: Mutex<()>,
    /// This machine's work counters for the fleet feed (lane C's FleetMachineWork, R-C3): kept from card changes,
    /// one thread at a time. None until seeded from the stored cards (the feed then sends no counts).
    fleet_work: Mutex<Option<goat2_fleet::work::WorkCounter>>,
    /// This machine's live heads (Plane ①, FLEET-WIRE-2): its running and needs-you threads as compact heads, kept by
    /// the same card task as [Self::fleet_work] and announced on `/mesh/host_status`. None until seeded.
    live_heads: Mutex<Option<goat2_mesh::live_heads::LiveHeadTracker>>,
    /// This machine for the fleet feed: its MachineRef, or why the feed is off (device id unreadable).
    machine: OnceLock<Result<goat2_contracts::MachineRef, String>>,
    /// Remote machines' card links (R-D); unset = this host holds no remote cards.
    pub remote_links: OnceLock<Arc<crate::remote_links::RemoteLinks>>,
    /// This host's Pen service goat2 (R-D S14): stopped on shutdown.
    pub pen_service: OnceLock<tokio::task::JoinHandle<()>>,
    /// This host's embedded Raft control plane (`goat2-control`): stopped on shutdown.
    pub control_plane: OnceLock<Arc<crate::control_plane::ControlPlaneHandle>>,
    /// The test-only overflow trigger (set only under the mesh test switch).
    pub overflow_trigger: OnceLock<Arc<crate::ws::OverflowTrigger>>,
    /// The current Pen service run's member links (R-D S16): set while a run is in a mesh.
    pub pen_links: Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>>,
    /// Active UI/phone `subscribe_fleet*` observer count for Client-Gated Star.
    pub fleet_observers: Arc<std::sync::atomic::AtomicUsize>,
    /// Remote thread dispatch over Pen 2 (`/mesh/rpc`), scope bindings, and origin report routing.
    pub remote_dispatch: Arc<crate::mcp::remote_dispatch::RemoteDispatchService>,
    /// Remote update coordinator (canonical deduplication, auth checks, atomic rollback).
    pub remote_update: Arc<crate::remote_update::RemoteUpdateCoordinator>,
    /// Pluggable transport executor for remote update mutations (defaults to fail-closed unconfigured).
    pub remote_update_executor: Mutex<Arc<dyn crate::remote_update_dispatch::RemoteUpdateExecutor>>,
    /// Pluggable SSH transport for `ssh_host_prepare` / `ssh.host_prepare`.
    pub ssh_transport: Mutex<Arc<dyn crate::ssh::host_prepare::SshTransport>>,
    /// Add a machine over SSH (\`ssh_hosts_list\`, \`ssh_connect\`, \`ssh_forget\`): made on first use; holds the
    /// pending host-key reviews.
    pub ssh_connector: OnceLock<Arc<crate::ssh::connect::SshConnector>>,
    /// Tailscale and OS reads behind `identity_read` (tests install fakes; first call wins).
    pub identity_probes: OnceLock<Arc<dyn crate::identity::IdentityProbes>>,
    /// Whether GOAT 2 answers at a tailnet address, behind `tailnet_peers_list` (tests install fakes; first call wins).
    pub goat_probe: OnceLock<Arc<dyn crate::tailnet::GoatProbe>>,
    /// Code joins on both sides (code_join_start / finish / answer, host_status.codeJoins).
    pub code_joins: Arc<crate::code_join::CodeJoins>,
    /// Fleet-wide auto-updater coordinator (`fleet_update_check`, `fleet_update_apply`, `opencodex_sync`).
    pub fleet_updater: Mutex<Arc<crate::service::fleet_updater::FleetUpdater>>,
    /// This machine's paired phones (R-D phones slice 3b): set by the server from the data folder.
    pub phones: OnceLock<Arc<crate::phones::Phones>>,
    /// Automatic runtime and server updates for this machine (S2/S3); set when the production
    /// server starts its loop, or on first read of its state.
    pub auto_update: OnceLock<Arc<crate::service::auto_update::AutoUpdateRunner>>,
    /// The automatic-update loop, aborted at shutdown.
    pub auto_update_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Identity alerts (refused mesh hellos), host memory only (R-D S16).
    pub identity_alerts: Arc<crate::pen_links::IdentityAlerts>,
    pub stall: StallRecorder,
    pub mcp_url: OnceLock<String>,
    pub cards_tx: broadcast::Sender<CardUpdate>,
    /// Relays the store's cards to `cards_tx` in cardSeq order ([card_forward]).
    pub card_forward: card_forward::CardForward,
    live: Mutex<HashMap<ThreadId, LiveThread>>,
    actors: Mutex<HashMap<ThreadId, mpsc::UnboundedSender<Msg>>>,
    pub runtime: Mutex<HashMap<ThreadId, Runtime>>,
    /// The workspace strategy each thread was started with (P5-W), for its preparation task.
    /// Memory only: a card left `preparing` without an entry was interrupted by a host stop.
    pub workspace_strategies: Mutex<HashMap<ThreadId, goat2_contracts::WorkspaceStrategy>>,
    /// What a start adds to its strategy that the contract does not carry (a fork's pinned
    /// snapshot of uncommitted changes). Memory only, like [Self::workspace_strategies].
    pub workspace_extras: Mutex<HashMap<ThreadId, crate::worktree::prepare::PrepareExtras>>,
    /// Running workspace preparation tasks (P5-W); shutdown aborts and awaits them, so no git
    /// or setup process outlives the host. An aborted preparation is settled at the next start.
    pub preparations: Mutex<HashMap<ThreadId, tokio::task::JoinHandle<()>>>,
    pub tokens: Mutex<HashMap<String, McpGrant>>,
    pub client_tokens: crate::auth::ClientTokenStore,
    /// Opt-in Remote MCP Connect (`mcp.trygoat.ai`) controller and outbound WS bridge.
    pub remote_mcp: Arc<remote_mcp_tunnel::RemoteMcpController>,
    pub screen: Arc<crate::screen::supervisor::Supervisor>,
    /// Host-authoritative cell replay journals for Universal Code Mode (`goat_run`).
    pub cell_journals: Arc<crate::screen::journal::CellJournalStore>,
    /// Persistent per-origin browser site notes (`site_notes.sqlite`) for `tab.note`.
    pub site_notes: Arc<crate::screen::site_notes::SiteNotesStore>,
    /// Ephemeral redacted code-cell script blobs (never persisted to `goat.jsonl`).
    pub ephemeral_scripts: Arc<crate::screen::journal::EphemeralScriptStore>,
    /// 2-layer capability probe & frozen `tools/list` decisions per `(thread_id, process_generation)`.
    pub code_mode_probes: Arc<crate::mcp::code_mode::CodeModeProbeStore>,
    /// Machine-level fail-closed OS sandbox probe state (`goat2-screen-cell`).
    pub sandbox_probe: Arc<crate::screen::win_sandbox::SandboxProbeState>,
    /// Per-turn shared `goat.task` counters enforcing `CODE_TASKS_PER_TURN_MAX` (8).
    pub turn_code_task_counts: Mutex<HashMap<ThreadId, Arc<std::sync::atomic::AtomicU32>>>,
    /// The desktop tab relay (P3-S slice 2a): its credential goes only to host.json.
    pub screen_relay: Arc<crate::screen::relay::TabRelay>,
    /// Unified tab port: desktop relay when attached, headless `@goat2/browser-helper` fallback otherwise.
    pub tab_port: Arc<crate::screen::browser_helper::FallbackTabPort>,
    /// Live GOAT browser preview frames hub (`subscribe_preview_frames` with `surface: "browser"`).
    pub browser_preview_frames: Arc<crate::screen::live_frames::BrowserLiveFramesHub>,
    pub approval_values: Arc<crate::secrets::approval_values::ApprovalValues>,
    pub waiters: Mutex<HashMap<ThreadId, Vec<Waiter>>>,
    /// Children started with `mode: wait` by a run, kept until the run ends: Stop or interrupt
    /// of that run stops them even after the wait call timed out (v1 task mode).
    pub wait_mode: Mutex<HashMap<RunId, HashSet<ThreadId>>>,
    /// The caller's own children whose wait a person's follow-up promoted to the background, per
    /// parent run. The wait call returned, but the child is still that run's work (the person
    /// never chose to keep it running): Stop of the run (the Stop button, a parent's thread.stop)
    /// or a failed run stops it like a wait-mode child (owner 2026-12-06). A person's interrupting
    /// message and a normal run end forget it, and the child runs on in the background.
    pub(crate) promoted_waits: Mutex<HashMap<RunId, HashSet<ThreadId>>>,
    pub(crate) inflight_waits: Mutex<wait_promotion::WaitPromotionHub>,
    /// Child slots reserved by in-flight starts, per parent (atomic cap check).
    pub child_reservations: Mutex<HashMap<ThreadId, usize>>,
    /// Serializes follow-up child.started read-check-append across MCP and direct human sends.
    pub child_registrations: Mutex<()>,
    /// Per-thread run fence: a run ends and MCP writes for that run commit under this lock, so
    /// a write either lands inside its run or is refused.
    fences: Mutex<HashMap<ThreadId, Arc<tokio::sync::Mutex<()>>>>,
    pub sessions: Mutex<HashMap<ThreadId, LiveSession>>,
    /// P0-01.8: live sessions whose memory withdrawal is pending or failed ([memory_withdraw]).
    pub memory_withdrawals: memory_withdraw::MemoryWithdrawals,
    /// Set (under the `sessions` lock) when the host shuts down: an engine that finishes starting
    /// after that is shut down instead of registered.
    pub shutting_down: std::sync::atomic::AtomicBool,
    worktree_adoption_started: std::sync::atomic::AtomicBool,
    /// Engine starts admitted before shutdown that are not registered or discarded yet (also
    /// those still waiting for a start slot), by start id. Changed under the `sessions` lock
    /// together with `shutting_down`: shutdown waits for them within its budget and kills the
    /// process group of any that did not end.
    starting: Mutex<HashMap<u64, StartInFlight>>,
    start_seq: std::sync::atomic::AtomicU64,
    starts_settled: tokio::sync::Notify,
    /// Engine sessions retired without waiting on them ([Host::retire_engine_session]) whose
    /// shutdown has not ended yet, by retirement id. They are no longer in `sessions`; host
    /// shutdown takes them with the live sessions, waits for them within its engine budget and
    /// kills the process group of any that did not end before it stops their tasks.
    retiring_engines: Arc<Mutex<HashMap<u64, RetiringEngine>>>,
    retire_seq: std::sync::atomic::AtomicU64,
    pub bots: Mutex<Vec<BotProfile>>,
    pub bot: crate::bot::BotState,
    /// The open decision items every `subscribe_inbox` reads ([inbox_feed]).
    pub inbox_feed: inbox_feed::InboxFeed,
    pub dedupe: Mutex<commands::DedupeCache>,
    /// Threads whose queued messages are held by a Stop (persisted to `<dataDir>/held-queues.json`
    /// so queued work does not auto-execute across a host restart).
    held_queues: Mutex<HashSet<ThreadId>>,
    /// Commands that run without the command lock and have not answered yet, by
    /// clientRequestId: a repeat waits for the running one's reply.
    pub(crate) in_flight: Mutex<HashMap<String, commands::InFlight>>,
    pub(crate) fork_cleanup_claims: Mutex<HashMap<String, tokio::sync::watch::Receiver<bool>>>,
    pub(crate) command_lock: command_lock::CommandLock,
    /// One bot reconciliation pass at a time (see [crate::bot::models]).
    pub(crate) bot_reconcile_lock: tokio::sync::Mutex<()>,
    pub(crate) change_fences: Mutex<HashMap<ThreadId, std::sync::Weak<tokio::sync::Mutex<()>>>>,
    pub memory_warned: Mutex<HashSet<(ThreadId, u64)>>,
    /// Terminals in herdr-core (lane P3-T); connects on first use.
    pub terminals: Arc<crate::terminal::TerminalService>,
    /// Simulator/emulator device service and serve-sim proxy hub.
    pub devices: Arc<crate::device::DeviceService>,
    /// Process-local HMAC-SHA256 secret signing MCP `terminal.*` handles and cursors (v1
    /// `AgentTerminalTokens.ts`); never persisted or logged.
    pub(crate) terminal_token_secret: [u8; 32],
    /// The agent cursor (lane P3-K): phases owned by the host, coalesced to the `agent_cursor`
    /// frame of each thread's subscribers.
    pub cursor: Arc<crate::cursor::CursorHub>,
    pub cursor_phases: crate::cursor::ScreenCursorPhases,
    /// Turn checkpoints and the Changes tab's diffs (lane P3-D).
    pub checkpoints: Arc<crate::checkpoint::CheckpointService>,
    /// Forge, PR, and local Git actions coordinator (lane P3-G).
    pub forge: Arc<crate::forge::host::ForgeHost>,
    pub(crate) pr_watch_lock: tokio::sync::Mutex<()>,
    pub(crate) pr_sync_policy: Mutex<pr_sync::SweepPolicy>,
    pub(crate) pr_watch_cache: Mutex<HashMap<ThreadId, Vec<pr_watch::WatchCardState>>>,
    /// What the pull request watch sweeps last read, kept in memory (pr_watch/reads.rs).
    pub(crate) pr_watch_reads: Mutex<pr_watch::ReadState>,
    /// Threads whose pending pull request watch updates are being sent (one send at a time), and
    /// whether another send was asked for meanwhile (the running one then goes again).
    pub(crate) pr_watch_flushing: Mutex<HashMap<ThreadId, bool>>,
    /// Files a thread keeps for its frames and the URLs that serve them (P3-R).
    pub assets: Arc<crate::assets::AssetService>,
    /// Attachment uploads (C5-36): upload records, the PUT and send_input's resolution.
    pub uploads: Arc<crate::assets::uploads::AttachmentUploads>,
    /// Outside MCP clients' reply inboxes (lane goat2_mcp_reply_delivery S3), on the clock started at
    /// [Inner::reply_inbox_clock]; its delivery ids carry an epoch chosen at each start.
    pub(crate) reply_inbox: Mutex<crate::api::ReplyInbox>,
    pub(crate) reply_inbox_clock: Instant,
    /// Durable per-session external MCP bidirectional mailboxes (`<data_dir>/external_mailboxes.sqlite`).
    pub(crate) external_mailboxes: Arc<external_mailbox::ExternalMailboxStore>,
    /// html.render references kept per thread so a row whose engine lost the result still gets
    /// its page (html_render/recover.rs; v1 recordHtmlRender / takeHtmlRender).
    pub html_renders: crate::html_render::recover::Recorded,
    /// Live hydration and FIFO recovery for `goat_run` and `goat_screen_run` timeline rows.
    pub cell_recovery: crate::mcp::cell_recover::CellRecovery,
    /// Sign-in links of open `signin` requests, by request. Memory only (see [SigninLink]).
    /// With the order each link was set in (a refreshed link counts as new).
    signin_links: Mutex<SigninLinks>,
    /// Provider instances, probes and the `providers` list (docs/part2/provider-wire.md).
    pub providers: Arc<crate::providers::Providers>,
    /// Projects in `<dataDir>/projects.json` (lane P5-P), or why the file could not be opened (it is
    /// then never written; the `projects` feed answers with the reason).
    pub projects: Result<Arc<crate::projects::Projects>, String>,
    pub(crate) project_clones: Arc<crate::projects::ProjectCloneTracker>,
    /// Project lifecycle scripts (`runOnSettle` dedupe + `runAsCheck` observed check ledger, lane P5-P).
    pub project_scripts: Arc<crate::projects::ProjectScripts>,
    /// <dataDir>/settings.json (subscribe_settings / update_settings).
    pub settings: Arc<crate::settings::SettingsStore>,
    /// Connections on this network (docs/design/pen-lan-off.md): the Pen service applies it, host_status shows it.
    pub lan: Arc<goat2_host_kit::lan_switch::LanSwitch>,
    /// Live host-wide computer-use emergency stop control state broadcast to UI connections.
    pub computer_use_state: tokio::sync::watch::Sender<goat2_contracts::ComputerUseControlState>,
    /// Serializes async emergency-stop and resume transitions across app/phone/device/browser layers.
    pub(crate) computer_use_control_lock: tokio::sync::Mutex<()>,
    /// Monotonic transition clock guarding `computer_use_state` publishes.
    pub(crate) computer_use_stop_clock: Arc<Mutex<EmergencyStopClock>>,
    /// <dataDir>/settings/{client,keybindings}.json (appearance theme, machine color, keybindings).
    pub appearance: Arc<crate::appearance::AppearanceStore>,
    /// Host-managed global skills directory (`<dataDir>/skills`, W4-3).
    pub skills: crate::skills::GlobalSkills,
    /// External MCP server secret store (`<dataDir>/secrets`, W4-3), or why opening it failed.
    pub mcp_servers: Result<Arc<crate::mcp_servers::McpServerStore>, String>,
    /// Password-manager reference reader for external MCP server `SecretReference` slots and
    /// `AnswerSecretRequest` reference answers (`OnePasswordReader` by default, or test override).
    pub secret_reader: Arc<dyn crate::secrets::ReferenceReader>,
    /// Host-owned OS passkey backend (`default_passkey_backend()` by default, or test override).
    pub passkey_backend: Arc<dyn crate::secrets::PasskeyBackend>,
    /// Clock used by [Self::secret_requests] and secret request expiry checks.
    pub secret_clock: crate::secrets::Clock,
    /// Host-owned secure-input service (`<dataDir>/secrets`, Blocker S6 / docs/structure/71 I-3),
    /// initialized right after `Inner` is wrapped in `Arc` so its ledger holds only `Weak<Inner>`.
    pub secret_requests: OnceLock<Result<Arc<crate::secrets::SecretRequests>, String>>,
    /// Broadcast wakeup for waiting `handoff.create` callers (`Some(thread_id)` on resolution or
    /// run end; `None` on host shutdown).
    pub secret_events: broadcast::Sender<Option<ThreadId>>,
    /// Slack channel runtime (S4a, `crate::channels::slack_runtime`), opened at host start; None
    /// before start or when its state could not open.
    pub(crate) slack: Mutex<Option<Arc<crate::channels::slack_runtime::SlackRuntime>>>,
    /// In-flight `AnswerSecretRequest` counts by `(thread_id, request_id)` so a waiting
    /// `handoff.create` never reads `saved_ref` before `SecretRequests::answer` clears
    /// `unconfirmed`.
    secret_answers_in_flight: Mutex<HashMap<(ThreadId, RequestId), usize>>,
    /// ACP registry agents: catalog, URL sign-ins waiting for consent, per-agent factories.
    pub acp_registry: OnceLock<crate::engine::acp::RegistrySource>,
    /// The thread search index (`search.sqlite`, lane P5-S); set once at start.
    pub search: OnceLock<Arc<crate::search::SearchIndex>>,
    /// Markdown-first memory store & Pen 2 memory sync service (Lane MS-H).
    pub memory: Arc<crate::memory::MemoryService>,
    /// Non-blocking incremental Usage Ledger service.
    pub usage_ledger: Arc<crate::providers::usage_ledger::UsageLedgerService>,
    /// Persistent scheduled tasks (interval, fixed_time, webhook) and background ticker.
    pub scheduled_tasks: Arc<crate::scheduled_tasks::ScheduledTaskService>,
    /// Host health, structured `host.jsonl` diagnostics ring, stray process monitor, and storage
    /// consent guard (CORE-P6-H1).
    pub diagnostics: Option<crate::diagnostics::HostDiagnostics>,
    /// Per-server MCP telemetry (PERF-P0-09): sessions' servers, tool calls, and on request the
    /// servers' processes. Read-only; shown in the diagnostics snapshot.
    pub mcp_telemetry: Arc<crate::diagnostics::McpTelemetry>,
    engine_groups_hook: Mutex<EngineGroupsNotifier>,
    /// Actor and background tasks, aborted on shutdown so the host (and the store lock) drops.
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
    /// Merge commands must finish their blocking receipt operations before shutdown returns.
    merge_tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    shutdown_lock: tokio::sync::Mutex<()>,
    #[cfg(test)]
    merge_shutdown: tokio::sync::Notify,
    #[cfg(test)]
    pub(crate) adoption_done: Arc<tokio::sync::Notify>,
    /// Per-thread lock held from a log write until its lines and card are broadcast, so live
    /// subscribers (whose cursor skips anything at or below the last seq they sent) see one
    /// thread's lines in seq order whichever task wrote them (actor, commands, auto-settle).
    publish_order: Mutex<HashMap<ThreadId, Arc<Mutex<()>>>>,
    /// The keyed-record store (`<dataDir>/mcp-keys/`), opened on first use and shared by the
    /// MCP router and the host's commands.
    keys: Mutex<Option<crate::mcp::keys::KeysHandle>>,
    /// The last reason the keys store was refused, so the host reports each reason once.
    keys_refusal: Mutex<Option<String>>,
    /// Serializes person-only Dev-to-Nightly/Release import and offer-dismiss writes.
    pub(crate) dev_import_lock: Mutex<()>,
}

/// Monotonic transition clock guarding `computer_use_state` publishes so a concurrent or stale
/// resume/stop snapshot can never erase a newer emergency stop (including physical Esc).
#[derive(Default)]
pub(crate) struct EmergencyStopClock {
    pub(crate) stop_epoch: u64,
    pub(crate) active_stops: usize,
    pub(crate) resume_in_progress: bool,
    pub(crate) latest_stop_state: Option<goat2_contracts::ComputerUseControlState>,
}

/// Called with (snapshot seq, live engine process groups). The seq is assigned under the same
/// lock the groups are read under, so a higher seq is always a later snapshot.
type EngineGroupsHook = Box<dyn Fn(u64, Vec<i32>) + Send + Sync>;

struct EngineGroupsNotifier {
    hook: Option<EngineGroupsHook>,
    seq: u64,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.project_clones.shutdown();
    }
}

/// The host. Cheap to clone.
#[derive(Clone)]
pub struct Host {
    pub inner: Arc<Inner>,
}

/// Tracks an in-flight `AnswerSecretRequest` execution and wakes waiting `handoff.create` callers
/// once the answer has finished confirming (or failed/dropped).
pub(crate) struct SecretAnswerGuard {
    host: Host,
    key: (ThreadId, RequestId),
}

impl Drop for SecretAnswerGuard {
    fn drop(&mut self) {
        let mut in_flight = self
            .host
            .inner
            .secret_answers_in_flight
            .lock()
            .expect("secret answers in flight");
        if let Some(count) = in_flight.get_mut(&self.key) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                in_flight.remove(&self.key);
            }
        }
        drop(in_flight);
        self.host.notify_secret_request(&self.key.0);
    }
}

/// A reserved child slot; see [Host::reserve_child].
pub(crate) struct ChildReservation {
    host: Host,
    parent: ThreadId,
}

impl Drop for ChildReservation {
    fn drop(&mut self) {
        let mut reserved = self
            .host
            .inner
            .child_reservations
            .lock()
            .expect("reservations");
        if let Some(n) = reserved.get_mut(&self.parent) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                reserved.remove(&self.parent);
            }
        }
    }
}

fn new_live() -> LiveThread {
    LiveThread {
        tx: broadcast::channel(live_residency::LIVE_RING_CAPACITY).0,
        streaming: Vec::new(),
        running_items: HashMap::new(),
        ended: std::collections::HashSet::new(),
        last_use: live_residency::next_use(),
    }
}

#[cfg(test)]
mod phone_invite_tests;
#[cfg(test)]
mod snapshot_reads_tests;
#[cfg(test)]
mod thread_start_replay_tests;

#[cfg(test)]
mod shutdown_tests;
/// The tool outputs of a batch as they came, and the approval-value registrations they were
/// redacted against ([Host::seal_tool_outputs]).
struct SealedToolOutputs {
    generation: u64,
    originals: Vec<(usize, ToolOutput)>,
}

/// A command's, dynamic tool's, or file change's output/patch as the engine gave it.
enum ToolOutput {
    Command(String),
    Dynamic(serde_json::Value),
    FileChangePatch(String),
}

impl ToolOutput {
    fn restore(self, body: &mut goat2_contracts::TurnItemBody) {
        use goat2_contracts::TurnItemBody;
        match (self, body) {
            (Self::Command(original), TurnItemBody::CommandExecution { output, .. }) => {
                *output = Some(original)
            }
            (Self::Dynamic(original), TurnItemBody::DynamicTool { output, .. }) => {
                *output = Some(original)
            }
            (Self::FileChangePatch(original), TurnItemBody::FileChange { patch, .. }) => {
                *patch = Some(original)
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tool_output_seal_tests;

/// R2 P1: a keys store that is no longer private is refused, and the host says so once in its
/// diagnostics log with what the person can do (Windows: the permissions are what is checked).
#[cfg(all(test, windows))]
mod keys_status_tests;

#[cfg(test)]
mod disk_integration_tests;

#[cfg(test)]
mod host_tokens_tests;
