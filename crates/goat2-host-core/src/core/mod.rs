//! Host core: shared state, the write path (append + broadcast), and startup settlement.
//!
//! Every thread has an actor (`actor.rs`) that owns its mailbox and lane: one run at a time,
//! follow-up modes, engine process, timers. Shared state here is what crosses threads: the
//! store, the scheduler, MCP tokens, the per-thread runtime snapshot MCP callers read, child
//! waiters, live broadcast channels and bots.

pub mod actor;
pub mod card_forward;
pub(crate) mod child_preparation;
pub(crate) use goat2_host_ports::core::{command_lock, command_receipts};
pub mod commands;
pub mod presence;
pub use disk_reader::DiskReader;
use goat2_host_ports::core::{disk_reader, disk_schedule, pressure_schedule};
mod card_overlay;
mod child_plan;
#[cfg(test)]
mod command_tail_tests;
pub use goat2_host_mcp::external_mailbox;
mod facade_access;
pub use facade_access::WeakHost;
mod folder_status;
pub(crate) mod fork;
pub mod google_ai_transfer;
pub(crate) mod handoff;
pub mod host_adapters;
mod host_background;
pub mod host_bot;
pub mod host_files;
pub mod host_forge;
pub mod host_lifecycle;
mod host_maintenance;
pub mod host_mcp;
pub mod host_mesh;
pub mod workspace_relay;
pub mod workspace_taint;
pub use host_mesh::PenServiceTask;
mod host_open;
mod host_options;
mod host_pressure;
mod host_publish;
mod host_runs;
pub mod host_screen;
pub mod host_secrets;
mod host_services;
mod host_threads;
mod host_tokens;
#[cfg(test)]
mod idle_cost_tests;
#[cfg(test)]
mod idle_reclaim_tests;
pub mod inbox_feed;
pub mod instructions;
pub mod live_residency;
#[cfg(test)]
mod live_residency_tests;
pub(crate) mod mcp_lazy;
mod mcp_oauth_scope;
pub mod mcp_terminal;
pub mod memory_withdraw;
#[cfg(test)]
mod memory_withdraw_tests;
// Moved to goat2-host-ports (S6 remote phone, host-core lines ratchet); `core::phone_policy` keeps resolving.
pub use goat2_host_ports::phone_policy;
pub(crate) mod phone_wait_auth;
pub(crate) mod pr_sync;
pub mod pr_watch;
pub mod production;
pub use goat2_host_ports::core::provider_wait;
mod providers_host;
pub(crate) use goat2_host_ports::core::queue_policy;
mod queued_start;
pub mod session_fence;
pub use goat2_host_mcp::remote_mcp_tunnel;
pub mod peer_exec;
pub mod peer_tools;
pub use peer_tools::PeerToolSurface;
pub mod queue_ops;
pub mod repository_keys;
pub use goat2_host_ports::core::restart_recovery_helpers;
pub use goat2_host_ports::core::sched;
pub mod schedule_writes;
pub mod secret_ledger;
pub mod settle;
pub(crate) mod side_chat;
#[cfg(test)]
mod start_gate_tests;
mod stop_agents;
#[cfg(test)]
mod storage_reclaim_tests;
#[cfg(any(test, feature = "test-support"))]
pub mod test_hosts;
pub mod thread_list;
mod tool_access;
mod tool_output_files;
pub(crate) use goat2_host_ports::core::tool_images;
pub mod wait_promotion;
use card_overlay::project_card_pull_requests;
pub use child_plan::{
    check_child_plan_support, check_child_plan_support_now, child_interaction_mode,
};
pub(crate) use folder_status::folders_not_responding;
use goat2_host_ports::core::disk_reader::disk_rank;
use goat2_host_ports::core::queue_revision::QueueHoldStore;
use goat2_host_ports::core::start_stop::refuse;
pub use goat2_host_ports::core::start_stop::{GateState, StartGate, StartInterruptFence};
pub(crate) use goat2_host_ports::core::start_stop::{StartInterruptGuard, StartStopCause};
use goat2_host_ports::core::streaming_text::{STREAM_IDS, StreamingText};
use goat2_host_service::host_process::group_rss_snapshot as read_os_group_rss_snapshot;
use host_adapters::{HostMemoryLabels, RegistryUsage, SignInValues};
use host_options::platform_sandbox_probe;
pub use host_options::{
    HostOptions, ImageToolsPort, SandboxProbeRunner, StartDispatchHook, StopRequestHook,
};
pub use queued_start::QueuedStart;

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
pub struct StartInFlight {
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
    ENGINE_MEMORY_SAMPLE_SECS, ENGINE_MEMORY_WARN_PERCENT, MAX_CONCURRENT_STARTS,
};
use goat2_contracts::{
    BotId, BotProfile, ChildResultStatus, ContentStreamKind, ItemId, LogEvent, NotifyKind,
    RequestId, RunId, ThreadCursor, ThreadId, ThreadKind,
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
    /// How the live session was started, while the Vault fence is turned on.
    pub vault_fence: Option<Box<session_fence::StartedFence>>,
    pub active_run: Option<RunId>,
    /// The latest run that started, and the runtime mode its engine was given.
    pub run_mode: Option<(RunId, goat2_contracts::RuntimeMode)>,
    /// The provider sign-in the live session's latest turn went to (Google Workspace AI transfer).
    pub transfer_receiver: Option<google_ai_transfer::TransferReceiver>,
    /// A Workspace call was refused because the live session's sign-in is no longer the current one.
    /// The next turn starts a new session.
    pub transfer_session_stale: bool,
    /// Ids of inputs on their way whose child's words the host left out.
    pub withheld_inputs: HashSet<String>,
    /// Active run tainted by an agent-answered live engine request (`answered_by.is_some()`).
    pub agent_answered_run: Option<RunId>,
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
    /// Notified when `busy` ends, which writes no line to the log ([Host::idle_signal]).
    pub idle: Arc<tokio::sync::Notify>,
    /// `thread.report_result` for the active run.
    pub report: Option<(ReportOutcome, String)>,
    /// `user.send` kinds already sent in the active run.
    pub notified: HashSet<NotifyKind>,
    /// Final answer text of the active run so far.
    pub last_answer: String,
    /// Files the active run attached to its reply ([goat2_host_kit::reply_files]), already in the
    /// thread's blobs. Written under the run's fence, taken when the run ends.
    pub reply_files: goat2_host_kit::reply_files::ReplyFiles,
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
    /// A person's message started the latest run or was steered into it. Without one a bot works for
    /// itself (a schedule, a watchdog, a worker's report), and its live text stays off the chat.
    pub run_has_person: bool,
    /// A queued start waits behind an active native turn (`startHold`): in memory only, served
    /// on the thread's card as `startHold`.
    pub start_hold: Option<goat2_contracts::RunStartHold>,
    /// Run currently awaiting `start_turn` / `start_continuation`, used to ignore lagging
    /// `StartHoldChanged(Some)` events after the start settles.
    pub start_hold_pending_run: Option<RunId>,
    /// Live engine session while `begin_run` awaits `start_turn` / `start_continuation`, so
    /// `stop_held_turn` and `stop_thread` reach the engine immediately without queueing behind
    /// the actor's inline start await.
    pub pending_start: Option<PendingStart>,
    /// Stops and cancels that found no start registered and went to the actor
    /// ([Host::stop_thread], [Host::cancel_task], [Host::stop_for_capability_change]): a start that
    /// registers while one is armed registers already stopped, so it never reaches the engine.
    pub stop_requests: Vec<StopRequest>,
    /// Out-of-band interrupts of a stopped start still on their way to the engine: they name no
    /// turn, so the thread's next start does not dispatch until they were delivered or abandoned.
    pub start_interrupts: StartInterruptFence,
    /// The session (process generation) whose next turn waits on [Runtime::start_interrupts],
    /// and when that wait runs past the stop grace.
    pub start_interrupts_overdue_at: Option<(u64, tokio::time::Instant)>,
    /// A waiter is armed to wake the actor when those interrupts settle or the wait is due.
    pub start_interrupts_waiter: bool,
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
pub struct PendingStart {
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
pub struct StopRequest {
    pub(crate) token: u64,
    pub(crate) cause: StartStopCause,
    /// Only a start of its run takes the request. Another one overtakes it.
    pub(crate) fence: Option<actor::StopFence>,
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

/// Child-thread wait queues, wait-mode ownership, promoted waits, reservations and registration
/// serialization (grouped out of `Inner`, PART_HOT_W4 §2).
#[derive(Default)]
pub(crate) struct ChildWaitState {
    waiters: Mutex<HashMap<ThreadId, Vec<Waiter>>>,
    /// Children started with `mode: wait` by a run, kept until the run ends: Stop or interrupt
    /// of that run stops them even after the wait call timed out (v1 task mode).
    wait_mode: Mutex<HashMap<RunId, HashSet<ThreadId>>>,
    /// The caller's own children whose wait a person's follow-up promoted to the background, per
    /// parent run.
    pub(crate) promoted_waits: Mutex<HashMap<RunId, HashSet<ThreadId>>>,
    pub(crate) inflight_waits: Mutex<wait_promotion::WaitPromotionHub>,
    /// Child slots reserved by in-flight starts, per parent (atomic cap check).
    child_reservations: Mutex<HashMap<ThreadId, usize>>,
    /// Serializes follow-up child.started read-check-append across MCP and direct human sends.
    child_registrations: Mutex<()>,
}

/// Engine start admission, retirement and shutdown fence state (grouped out of `Inner`,
/// PART_HOT_W4 §2).
#[derive(Default)]
pub(crate) struct EngineLifecycleState {
    /// Set (under the `sessions` lock) when the host shuts down: an engine that finishes starting
    /// after that is shut down instead of registered.
    pub(crate) shutting_down: std::sync::atomic::AtomicBool,
    /// Engine starts admitted before shutdown that are not registered or discarded yet (also
    /// those still waiting for a start slot), by start id. Changed under the `sessions` lock
    /// together with `shutting_down`.
    starting: Mutex<HashMap<u64, StartInFlight>>,
    start_seq: std::sync::atomic::AtomicU64,
    starts_settled: tokio::sync::Notify,
    /// Engine sessions retired without waiting on them ([Host::retire_engine_session]) whose
    /// shutdown has not ended yet, by retirement id.
    retiring_engines: Arc<Mutex<HashMap<u64, RetiringEngine>>>,
    retire_seq: std::sync::atomic::AtomicU64,
}

pub struct Inner {
    doorbell: OnceLock<crate::push::doorbell::Doorbell>,
    pub(crate) opts: HostOptions,
    /// Read-state re-sends (mark_read) of this process, one entry per thread with the newest cardSeq
    /// at its latest mark ([Host::read_refreshed_since]). Never evicted, so a subscriber away for any
    /// number of marks gets them all when it resumes; it holds at most one entry per thread.
    read_refreshes: Mutex<HashMap<ThreadId, u64>>,
    pub(crate) store: Arc<dyn ThreadStore>,
    /// The approval gates' per-thread view of the log (gate_log.rs): a gated call reads only the
    /// lines written since the previous one.
    pub(crate) gate_logs: crate::gate_log::GateLogs,
    /// Title jobs and next-prompt suggestions (thread_actions/title.rs, prompt_suggestions.rs).
    pub(crate) text_jobs: goat2_host_kit::background_text::BackgroundText,
    pub(crate) sched: Arc<Scheduler>,
    /// Disk and resource pressure (core/host_pressure.rs); its locks are private to that module.
    pressure: host_pressure::PressureState,
    /// Pen links, remote card links, remote dispatch, the control plane, fleet counters and live
    /// heads, SSH, identity and tailnet probes, code joins, phones and the LAN switch
    /// (core/host_mesh.rs); its locks are private to that module.
    pub(crate) mesh: host_mesh::MeshState,
    /// Fleet-wide auto-updater coordinator (`fleet_update_check`, `fleet_update_apply`, `opencodex_sync`).
    fleet_updater: Mutex<Arc<crate::service::fleet_updater::FleetUpdater>>,
    /// Automatic runtime and server updates for this machine (S2/S3); set when the production
    /// server starts its loop, or on first read of its state.
    pub(crate) auto_update: OnceLock<Arc<crate::service::auto_update::AutoUpdateRunner>>,
    /// The automatic-update loop, aborted at shutdown.
    pub(crate) auto_update_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    pub(crate) stall: StallRecorder,
    pub(crate) cards_tx: broadcast::Sender<CardUpdate>,
    /// Relays the store's cards to `cards_tx` in cardSeq order ([card_forward]).
    card_forward: card_forward::CardForward,
    live: Mutex<HashMap<ThreadId, LiveThread>>,
    actors: Mutex<HashMap<ThreadId, mpsc::UnboundedSender<Msg>>>,
    pub(crate) runtime: Mutex<HashMap<ThreadId, Runtime>>,
    /// MCP grants, Code Mode probes, reply inboxes and mailboxes, cell recovery, MCP servers,
    /// telemetry and the keyed-record store (core/host_mcp.rs); its locks are private to that
    /// module.
    pub(crate) mcp: host_mcp::McpState,
    /// Screen cells, browser tabs, devices, the agent cursor and the computer-use emergency stop
    /// (core/host_screen.rs); its locks are private to that module.
    pub(crate) screen: host_screen::ScreenState,
    pub(crate) child_waits: ChildWaitState,
    /// Per-thread run fence: a run ends and MCP writes for that run commit under this lock, so
    /// a write either lands inside its run or is refused.
    fences: Mutex<HashMap<ThreadId, Arc<tokio::sync::Mutex<()>>>>,
    pub(crate) sessions: Mutex<HashMap<ThreadId, LiveSession>>,
    pub(crate) engine_lifecycle: EngineLifecycleState,
    /// Bot profiles and runtime state, the inbox feed, the bot reconciliation pass lock, the Slack
    /// runtime and scheduled tasks (core/host_bot.rs); its locks are private to that module.
    pub(crate) bot: host_bot::BotState,
    pub(crate) dedupe: Mutex<commands::DedupeCache>,
    /// Threads whose queued messages are held by a Stop (persisted to `<dataDir>/held-queues.json`
    /// so queued work does not auto-execute across a host restart).
    held_queues: Mutex<QueueHoldStore>,
    /// Commands that run without the command lock and have not answered yet, by
    /// clientRequestId: a repeat waits for the running one's reply.
    pub(crate) in_flight: Mutex<HashMap<String, commands::InFlight>>,
    pub(crate) fork_cleanup_claims: Mutex<HashMap<String, tokio::sync::watch::Receiver<bool>>>,
    pub(crate) command_lock: command_lock::CommandLock,
    pub(crate) change_fences: Mutex<HashMap<ThreadId, std::sync::Weak<tokio::sync::Mutex<()>>>>,
    /// Repository keys, storage cleanup, worktree snapshots and workspace preparation, checkpoints,
    /// the forge coordinator, the pull request watch and sync state, and projects
    /// (core/host_forge.rs); its locks are private to that module.
    pub(crate) forge: host_forge::ForgeState,
    /// Artifacts, terminals, thread files, attachment uploads and recorded html.render pages
    /// (core/host_files.rs); its lock is private to that module.
    pub(crate) files: host_files::FilesState,
    /// Sign-in links of open `signin` requests, by request. Memory only (see [SigninLink]).
    /// With the order each link was set in (a refreshed link counts as new).
    signin_links: Mutex<SigninLinks>,
    /// Provider instances, probes and the `providers` list (docs/part2/provider-wire.md).
    pub(crate) providers: Arc<crate::providers::Providers>,
    /// <dataDir>/settings.json (subscribe_settings / update_settings).
    pub(crate) settings: Arc<crate::settings::SettingsStore>,
    /// <dataDir>/settings/{client,keybindings}.json (appearance theme, machine color, keybindings).
    pub(crate) appearance: Arc<crate::appearance::AppearanceStore>,
    /// Host-managed global skills directory (`<dataDir>/skills`, W4-3).
    pub(crate) skills: crate::skills::GlobalSkills,
    /// ACP registry agents: catalog, URL sign-ins waiting for consent, per-agent factories.
    acp_registry: OnceLock<crate::engine::acp::RegistrySource>,
    /// The thread search index (`search.sqlite`, lane P5-S); set once at start.
    pub(crate) search: OnceLock<Arc<crate::search::SearchIndex>>,
    /// Secrets, client tokens, approval values and memory (core/host_secrets.rs); its locks are
    /// private to that module.
    pub(crate) secrets: host_secrets::SecretsState,
    /// Non-blocking incremental Usage Ledger service.
    usage_ledger: Arc<crate::providers::usage_ledger::UsageLedgerService>,
    /// Host health, structured `host.jsonl` diagnostics ring, stray process monitor, and storage
    /// consent guard (CORE-P6-H1).
    diagnostics: Option<crate::diagnostics::HostDiagnostics>,
    engine_groups_hook: Mutex<EngineGroupsNotifier>,
    /// Actor and background tasks, aborted on shutdown so the host (and the store lock) drops.
    /// Finished ones are dropped as new ones are tracked ([host_threads::TrackedTasks]).
    tasks: Mutex<host_threads::TrackedTasks>,
    /// Merge commands must finish their blocking receipt operations before shutdown returns.
    merge_tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    shutdown_lock: tokio::sync::Mutex<()>,
    #[cfg(any(test, feature = "test-support"))]
    merge_shutdown: tokio::sync::Notify,
    /// Per-thread lock held from a log write until its lines and card are broadcast, so live
    /// subscribers (whose cursor skips anything at or below the last seq they sent) see one
    /// thread's lines in seq order whichever task wrote them (actor, commands, auto-settle).
    publish_order: host_publish::PublicationOrder,
    /// Serializes person-only Dev-to-Nightly/Release import and offer-dismiss writes.
    pub(crate) dev_import_lock: Mutex<()>,
}

/// Called with (snapshot seq, live engine process groups). The seq is assigned under the same
/// lock the groups are read under, so a higher seq is always a later snapshot.
type EngineGroupsHook = Box<dyn Fn(u64, Vec<i32>) + Send + Sync>;

struct EngineGroupsNotifier {
    hook: Option<EngineGroupsHook>,
    seq: u64,
    /// Wakes the memory sampler, which parks while no engine session is registered (P4-B).
    wake: Arc<tokio::sync::Notify>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.forge.project_clones().shutdown();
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
        self.host.inner.secrets.end_answer(&self.key);
        self.host.notify_secret_request(&self.key.0);
    }
}

/// A reserved child slot; see [Host::reserve_child].
pub struct ChildReservation {
    host: Host,
    parent: ThreadId,
}

impl Drop for ChildReservation {
    fn drop(&mut self) {
        let mut reserved = self
            .host
            .inner
            .child_waits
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
mod shutdown_tests;
/// The tool outputs of a batch as they came, and the approval-value registrations they were
/// redacted against ([Host::seal_tool_outputs]).
pub struct SealedToolOutputs {
    generation: u64,
    originals: Vec<(usize, ToolOutput)>,
}

/// A command's, dynamic tool's, or file change's output/patch as the engine gave it.
pub enum ToolOutput {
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
mod genui_validation_tests;
#[cfg(test)]
mod pen_shutdown_tests;
#[cfg(test)]
mod publish_off_worker_tests;
#[cfg(test)]
mod tool_output_seal_tests;
