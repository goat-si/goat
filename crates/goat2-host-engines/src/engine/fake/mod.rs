//! Scripted engine for tests and for UI work without Codex (`GOAT2_ENGINE=fake`).
//!
//! By default every turn streams `fake reply: <input text>` and finishes `Done` after
//! [FakeScript::turn_ms]. Tests switch `auto_finish` off and drive events with
//! [FakeEngine::emit], queue specific turn/steer answers, and read the recorded calls.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use goat2_contracts::{
    AssistantMessagePhase, EngineDriver, EngineItemLocator, EngineRef, ItemId, MessageId, ThreadId,
    TurnItem, TurnItemBody, TurnItemStatus,
};
use tokio::sync::mpsc;

use super::{
    EngineError, EngineEvent, EngineInput, ProgramStatus, RunningProgram, SendGate, SteerResult,
    TurnStartResult,
};
use crate::util::{new_id, now_rfc3339};

mod control;
mod factory;
mod session;

/// Knobs shared by every fake session.
#[derive(Debug, Clone)]
pub struct FakeScript {
    /// Finish every turn by itself after `turn_ms`.
    pub auto_finish: bool,
    pub turn_ms: u64,
    /// Time a process start takes.
    pub start_ms: u64,
    /// Fail every process start with this reason.
    pub fail_start: Option<String>,
    /// Time `start_turn` takes to answer, whatever the answer (an agent can call GOAT's MCP in
    /// that window; an accepted turn has already started).
    pub turn_start_ms: u64,
    /// Delay before an accepted turn's TurnStarted (0 = at once, before the answer).
    pub turn_started_ms: u64,
    /// Send no TurnStarted (a turn that ends before it ever ran).
    pub skip_turn_started: bool,
    /// What EngineSession::reports_turn_started answers (false: an engine without TurnStarted,
    /// whose runs the host publishes when it starts the turn).
    pub reports_turn_started: bool,
}

impl Default for FakeScript {
    fn default() -> Self {
        Self {
            auto_finish: true,
            turn_ms: 50,
            start_ms: 0,
            fail_start: None,
            turn_start_ms: 0,
            turn_started_ms: 0,
            skip_turn_started: false,
            reports_turn_started: true,
        }
    }
}

/// A call the host made, for assertions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeCall {
    GoalRecorded {
        thread_id: ThreadId,
        goal: Option<goat2_contracts::ProviderGoal>,
        recorded: bool,
    },
    Start {
        thread_id: ThreadId,
        resume: Option<String>,
        process_generation: u64,
        mcp_token: String,
    },
    Turn {
        thread_id: ThreadId,
        turn_id: String,
        input_ids: Vec<String>,
        texts: Vec<String>,
        model: String,
    },
    Steer {
        thread_id: ThreadId,
        turn_id: String,
        input_ids: Vec<String>,
        texts: Vec<String>,
    },
    Interrupt {
        thread_id: ThreadId,
        turn_id: String,
    },
    StopHeldTurn {
        thread_id: ThreadId,
        native_turn_id: String,
    },
    /// Settings handed to a session between turns ([FakeEngine::set_takes_settings]).
    SetConfig {
        thread_id: ThreadId,
        runtime_mode: goat2_contracts::RuntimeMode,
    },
    GoalControl {
        thread_id: ThreadId,
        action: goat2_contracts::GoalControlAction,
        run_id: Option<goat2_contracts::RunId>,
    },
    Answer {
        thread_id: ThreadId,
        key: String,
        outcome: goat2_contracts::RequestOutcome,
    },
    Continuation {
        thread_id: ThreadId,
        key: String,
        turn_id: Option<String>,
        input_ids: Vec<String>,
    },
    Shutdown {
        thread_id: ThreadId,
    },
    /// `EngineSession::shutdown_for_idle_reclaim`; a `Shutdown` follows.
    IdleReclaimShutdown {
        thread_id: ThreadId,
    },
    /// `EngineSession::force_shutdown` (`thread.force_stop`); a `Shutdown` follows.
    ForceShutdown {
        thread_id: ThreadId,
        reason: String,
    },
    /// EngineFactory::generate_text (a title job).
    GenerateText {
        thread_id: Option<ThreadId>,
        model: String,
        reasoning_effort: Option<String>,
        prompt: String,
    },
}

#[derive(Default)]
struct Shared {
    /// Sessions the host asked to remove, in order.
    removed_sessions: Vec<super::SessionRemoval>,
    /// What generate_text answers (None: Unsupported, Some(Err): a driver error) and how long
    /// it takes.
    text_answer: Option<Result<serde_json::Value, EngineError>>,
    text_delay: Duration,
    /// While set, generate_text waits for a permit before answering ([FakeEngine::hold_text]).
    text_hold: Option<Arc<tokio::sync::Semaphore>>,
    /// generate_text panics (a driver bug).
    text_panic: bool,
    script: FakeScript,
    fork_capabilities: Option<goat2_contracts::ProviderCapabilities>,
    fork_result: Option<Result<EngineRef, EngineError>>,
    fork_specs: Vec<super::NativeForkSpec>,
    fork_hold: Option<tokio::sync::watch::Receiver<bool>>,
    /// While set and not yet opened, start_turn waits before it answers
    /// ([FakeEngine::hold_all_turn_starts]).
    all_turn_start_hold: Option<tokio::sync::watch::Receiver<bool>>,
    /// start_turn calls waiting on that hold now.
    turn_starts_held_by_all: usize,
    /// While set and not yet opened, every interrupt call waits before it does anything
    /// ([FakeEngine::hold_interrupt_calls]): a driver that has not answered the interrupt.
    interrupt_call_hold: Option<tokio::sync::watch::Receiver<bool>>,
    /// interrupt calls waiting on that hold now.
    interrupt_calls_held: usize,
    /// When set, an interrupt that names no turn cancels the start its session is holding right
    /// then, as Codex's driver applies an empty-id stop to its current dispatch
    /// ([FakeEngine::empty_interrupts_cancel_held_starts]). It reaches only its own session (an
    /// engine process): a newer session of the thread is another process.
    empty_interrupt_cancels_start: bool,
    /// Wakes held starts when an empty-id interrupt reaches any session.
    empty_interrupt_notify: Arc<tokio::sync::Notify>,
    /// Held starts an empty-id interrupt cancelled so far.
    starts_cancelled_by_empty_interrupts: usize,
    /// While set and not yet opened, an ungated start_turn waits before its gate
    /// ([FakeEngine::hold_ungated_turns]).
    ungated_turn_hold: Option<tokio::sync::watch::Receiver<bool>>,
    /// Ungated start_turn calls waiting on that hold now.
    ungated_turns_held: usize,
    /// An ungated start_turn goes through the gate its session was started with, as ACP does
    /// for a first prompt that carries the session's preamble
    /// ([FakeEngine::ungated_turns_use_the_session_gate]).
    ungated_turns_use_session_gate: bool,
    /// The next gated start_turn calls answer as if their gate refused them (the turn's own
    /// memory was withdrawn; [FakeEngine::refuse_next_gated_turn]).
    refuse_gated_turns: usize,
    /// Starts and turns a [SendGate] refused (nothing recorded for them).
    refused_sends: usize,
    calls: Vec<FakeCall>,
    turn_attempts: Vec<(ThreadId, Vec<String>)>,
    /// The attachments of every input start_turn and steer were handed, in order.
    input_attachments: Vec<(ThreadId, Vec<goat2_contracts::ChatAttachment>)>,
    input_kinds: Vec<(ThreadId, goat2_engine_api::EngineInputKind)>,
    turn_results: HashMap<ThreadId, VecDeque<TurnStartResult>>,
    /// Answers for the next turn starts of any thread with nothing queued for itself.
    next_turn_results: VecDeque<TurnStartResult>,
    steer_results: HashMap<ThreadId, VecDeque<SteerResult>>,
    steer_hold: Option<tokio::sync::watch::Receiver<bool>>,
    /// When set, start_continuation answers Declined (the engine no longer holds the key).
    decline_continuations: bool,
    /// The driver the fake reports in its EngineRef (default Codex).
    driver: Option<EngineDriver>,
    /// When set, start_continuation answers Unknown (no answer from the engine).
    unknown_continuations: bool,
    /// B-13: whether the fake serves cache keepwarm and expiry compaction, and how many of each
    /// it answered ([FakeEngine::set_cache_keepwarm]).
    cache_keepwarm: bool,
    cache_requests: (usize, usize),
    /// How long start_continuation takes before it answers.
    continuation_delay: Duration,
    /// When set, interrupt is recorded but the engine does not answer until
    /// [FakeEngine::release_interrupts] (a Stop the engine has not acknowledged yet).
    hold_interrupts: bool,
    /// When set, every process start waits until [FakeEngine::hold_starts] clears it.
    hold_starts: bool,
    /// Threads whose start_turn and start_continuation wait until [FakeEngine::hold_turn_starts]
    /// releases them.
    held_turn_starts: std::collections::HashSet<ThreadId>,
    /// start_turn / start_continuation calls waiting in that hold now, per thread.
    turn_starts_waiting: HashMap<ThreadId, usize>,
    /// Threads whose TurnStarted is held ([FakeEngine::hold_turn_started]), with the events held
    /// so far, in order.
    held_turn_started: HashMap<ThreadId, Vec<(mpsc::UnboundedSender<EngineEvent>, EngineEvent)>>,
    /// What read_item answers per (turn id, item id); unset = Unsupported, as most engines.
    read_items: HashMap<(String, String), TurnItem>,
    /// What read_subagent_detail answers, by item id (G25 2C).
    subagent_details: HashMap<String, goat2_engine_api::SubagentDetail>,
    held_interrupts: Vec<(ThreadId, String)>,
    senders: HashMap<ThreadId, mpsc::UnboundedSender<EngineEvent>>,
    active_turn: HashMap<ThreadId, String>,
    /// The newest [EngineSession::set_goat_turn](crate::engine::EngineSession::set_goat_turn) of each thread.
    goat_turns: HashMap<ThreadId, String>,
    /// [HOST_MCP_URL_ENV](goat2_engine_api::HOST_MCP_URL_ENV) of each thread's session.
    host_mcp_urls: HashMap<ThreadId, String>,
    persistent_turn: HashMap<ThreadId, String>,
    rss: HashMap<ThreadId, u64>,
    pgids: HashMap<ThreadId, i32>,
    /// What a thread's live session reports from program_status / running_program (defaults
    /// Unknown / None). A new process start clears both: it runs the current program.
    program_status: HashMap<ThreadId, ProgramStatus>,
    running_program: HashMap<ThreadId, RunningProgram>,
    /// Threads whose session shutdown never finishes (an engine that ignores the stop).
    hang_shutdown: std::collections::HashSet<ThreadId>,
    /// Hanging shutdowns ([FakeEngine::hang_shutdown]) whose caller gave up on them, per thread,
    /// and the notify that wakes [FakeEngine::shutdown_abandoned] and
    /// [FakeEngine::shutdown_hanging].
    abandoned_shutdowns: HashMap<ThreadId, usize>,
    abandoned_shutdown_notify: Arc<tokio::sync::Notify>,
    /// Hanging shutdowns that began, per thread.
    hanging_shutdowns: HashMap<ThreadId, usize>,
    /// Optional OS children used to exercise process ownership in integration tests.
    shutdown_children: HashMap<ThreadId, tokio::process::Child>,
    /// Threads whose current session reports `is_exited() == true` (simulating a session that
    /// began recycling before `EngineEvent::Exited` reached the actor). Cleared on fresh start.
    exited_sessions: std::collections::HashSet<ThreadId>,
    /// Threads whose sessions answer `is_resumable() == false` (default: every session resumes).
    not_resumable: std::collections::HashSet<ThreadId>,
    /// Threads whose sessions report process-bound background work still running.
    background_work: std::collections::HashSet<ThreadId>,
    /// Threads whose sessions answer keep_detached with an error.
    ends_detached: std::collections::HashSet<ThreadId>,
    /// How often each thread's sessions were asked is_resumable (the host's idle checks).
    resumable_queries: HashMap<ThreadId, usize>,
    /// When set, answer_request fails with an error naming the key (as the Codex driver does).
    fail_answers: bool,
    /// What [EngineFactory::probe](crate::engine::EngineFactory::probe) answers; `None` =
    /// Unsupported (the trait default).
    probe: Option<Result<goat2_contracts::ProviderProbeResult, EngineError>>,
    supports_plan_mode: bool,
    /// How long a probe takes.
    probe_delay: Duration,
    /// When set, a session's native skill list never answers (a stalled discovery).
    stall_native_skills: bool,
    /// What a session's native skill list answers ([FakeEngine::set_native_skills]).
    native_skills: Option<Arc<goat2_engine_api::NativeSkillSnapshot>>,
    /// How often a session was asked for it.
    native_skill_reads: usize,
    /// While set and not yet opened, probes wait for [ProbeHold::release] after their delay
    /// ([FakeEngine::hold_probes]).
    probe_hold: Option<tokio::sync::watch::Receiver<bool>>,
    checked_program: Option<std::path::PathBuf>,
    /// While set, auth_logout waits for its [ProbeHold] and then fails ([FakeEngine::hold_logout]);
    /// unset, it is unsupported (the trait default).
    logout_hold: Option<tokio::sync::watch::Receiver<bool>>,
    /// While set, auth_start counts the call and then waits for its [ProbeHold]
    /// ([FakeEngine::hold_auth_start]).
    auth_start_hold: Option<tokio::sync::watch::Receiver<bool>>,
    /// auth_logout answers that the account is signed out ([FakeEngine::set_logout_succeeds]).
    logout_succeeds: bool,
    /// How many auth_logout calls arrived.
    logouts: usize,
    /// How many probes ran.
    probes: usize,
    /// The provider instances probes and session starts were handed, in order.
    probe_targets: Vec<crate::engine::ProviderTarget>,
    /// The options each probe through
    /// [EngineFactory::probe_instance_with](crate::engine::EngineFactory::probe_instance_with)
    /// received, with its instance id, in order.
    probe_options: Vec<(String, crate::engine::ProbeOptions)>,
    /// Per-instance probe results ([FakeEngine::set_probe_for]); others use `probe`.
    probe_for: std::collections::HashMap<
        String,
        Result<goat2_contracts::ProviderProbeResult, EngineError>,
    >,
    start_targets: Vec<Option<crate::engine::ProviderTarget>>,
    /// Whether each session start came with a request for the Vault fence, in order.
    start_fences: Vec<(ThreadId, bool)>,
    vault_fence_support: goat2_engine_api::vault_fence::VaultFenceSupport,
    /// Accounts whose sessions run without the Vault fence whatever the others do.
    never_fenced: Vec<String>,
    /// The instructions each session start was handed, in order.
    start_instructions: Vec<Option<crate::engine::Instructions>>,
    /// P0-01.8: every EngineSession::withdraw_memory call, in order, with its replacement.
    withdrawals: Vec<(ThreadId, Option<crate::engine::Instructions>)>,
    /// P0-01.8: for each withdraw_memory call (same order as `withdrawals`), the length of
    /// `calls` when it arrived and, once it answered, when it answered (None while waiting or
    /// when its caller gave up): orders it against [FakeCall::Shutdown].
    withdrawal_marks: Vec<WithdrawalMark>,
    /// Threads whose withdraw_memory waits until its hold is released or dropped
    /// ([FakeEngine::hold_withdrawals]).
    withdraw_holds: HashMap<ThreadId, tokio::sync::watch::Receiver<bool>>,
    /// withdraw_memory calls waiting in such a hold now, per thread.
    withdrawals_waiting: HashMap<ThreadId, usize>,
    /// Threads whose withdraw_memory answers an error ([FakeEngine::fail_withdrawals]).
    failing_withdrawals: std::collections::HashSet<ThreadId>,
    /// The session skills each session start was handed, in order.
    start_skills: Vec<crate::engine::SessionSkills>,
    start_external_mcp_servers: Vec<Vec<crate::engine::ResolvedExternalMcpServer>>,
    /// `(thread_id, engine.cwd, resume_id)` for each session start, in order.
    start_cwds: Vec<(ThreadId, String, Option<String>)>,
    /// Provider sign-in/install: `None` = Unsupported (the trait defaults).
    setup: Option<goat2_contracts::ProviderSetup>,
    auth: Option<(
        Vec<goat2_contracts::ProviderAuthMethod>,
        goat2_contracts::ProviderAuthState,
    )>,
    auth_updates: Option<mpsc::UnboundedSender<goat2_contracts::ProviderAuthState>>,
    auth_starts: usize,
    /// Sign-in answers seen: (flow id, interaction id, credential field names). Values are
    /// never kept, like a real driver.
    auth_responses: Vec<(String, String, Vec<String>)>,
    /// When set, auth_respond answers with this flow id and phase instead of the requested
    /// flow and Verifying.
    auth_respond_answer: Option<(Option<String>, goat2_contracts::ProviderAuthPhase)>,
    /// Flows a pasted sign-in address finished (flow ids only; the address is never kept).
    auth_completions: Vec<String>,
    install: Option<goat2_contracts::ProviderInstallState>,
    install_updates: Option<mpsc::UnboundedSender<goat2_contracts::ProviderInstallState>>,
    turn_texts: HashMap<ThreadId, Vec<String>>,
    turn_inputs: HashMap<ThreadId, Vec<Vec<EngineInput>>>,
    steer_inputs: HashMap<ThreadId, Vec<Vec<EngineInput>>>,
    capabilities: Option<goat2_contracts::ProviderCapabilities>,
    /// [crate::engine::EngineFactory::enforces_skill_scope] (B-14); off like most drivers.
    enforces_skill_scope: bool,
    live_capabilities: Option<goat2_contracts::ProviderCapabilities>,
    /// What set_config answers: taken, refused, or (None) unsupported as the trait's default.
    takes_settings: Option<bool>,
    /// Override for `EngineFactory::screen_approval_identity()`. `None` defaults to `true`.
    screen_approval_identity: Option<bool>,
    /// B-08: what `supports_bot_api_confinement` answers (default false, as the trait).
    bot_api_confinement: bool,
    /// B-08: every confined start, as the driver received it.
    confined_starts: Vec<FakeConfinedStart>,
}

/// B-08: one `start_bot_api_confined` call, for assertions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeConfinedStart {
    pub thread_id: ThreadId,
    pub runtime_mode: goat2_contracts::RuntimeMode,
    pub cwd: String,
    pub external_mcp_servers: usize,
    pub skills_empty: bool,
    pub native_subagent_limit: Option<u32>,
    pub instructions: Option<String>,
    pub resume: bool,
}

/// The fake engine factory. Clone it to keep a control handle.
#[derive(Clone, Default)]
pub struct FakeEngine {
    shared: Arc<Mutex<Shared>>,
    starting: Arc<AtomicUsize>,
    max_starting: Arc<AtomicUsize>,
    /// Wakes held process starts (see [FakeEngine::hold_starts]).
    start_gate: Arc<tokio::sync::Notify>,
    /// Wakes held turn starts (see [FakeEngine::hold_turn_starts]).
    turn_start_gate: Arc<tokio::sync::Notify>,
}

impl FakeEngine {
    /// The knobs and records every session shares. A poisoned lock panics at the caller's line.
    #[track_caller]
    fn lock_shared(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().expect("fake")
    }
}

/// A streamed final answer: one delta, then the completed item.
pub fn reply_events(thread_id: &ThreadId, turn_id: &str, answer: &str) -> Vec<EngineEvent> {
    let item_id = ItemId::new(new_id("item"));
    vec![
        EngineEvent::TextDelta {
            turn_id: turn_id.to_owned(),
            item_id: item_id.clone(),
            text: answer.to_owned(),
        },
        EngineEvent::ItemCompleted {
            turn_id: turn_id.to_owned(),
            item: Box::new(assistant_item(thread_id, &item_id, turn_id, answer)),
            locator: Some(EngineItemLocator {
                turn_id: turn_id.to_owned(),
                item_id: item_id.to_string(),
            }),
        },
    ]
}

/// A completed final-answer item.
pub fn assistant_item(
    thread_id: &ThreadId,
    item_id: &ItemId,
    turn_id: &str,
    text: &str,
) -> TurnItem {
    let now = now_rfc3339();
    TurnItem {
        id: item_id.clone(),
        thread_id: thread_id.clone(),
        run_id: None,
        provider_thread_id: None,
        provider_turn_id: Some(turn_id.to_owned()),
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 0,
        status: TurnItemStatus::Completed,
        title: None,
        started_at: Some(now.clone()),
        completed_at: Some(now.clone()),
        updated_at: now,
        body: TurnItemBody::AssistantMessage {
            phase: Some(AssistantMessagePhase::FinalAnswer),
            delivery: None,
            message_id: MessageId::new(new_id("msg")),
            text: text.to_owned(),
            attachments: None,
            streaming: false,
        },
    }
}

struct FakeSession {
    thread_id: ThreadId,
    engine: FakeEngine,
    tx: mpsc::UnboundedSender<EngineEvent>,
    /// The gate the session was started with ([FakeEngine::ungated_turns_use_the_session_gate]).
    session_gate: Option<Arc<dyn SendGate>>,
    /// Empty-id interrupts this session got ([FakeEngine::empty_interrupts_cancel_held_starts]).
    empty_interrupts: Arc<AtomicUsize>,
}

impl FakeSession {
    /// Waits while [FakeEngine::hold_turn_starts] holds this thread, counted in
    /// turn_starts_waiting for as long as it waits (also when the caller drops this future).
    async fn wait_turn_start_hold(&self) {
        struct Waiting<'a>(&'a FakeSession);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                let mut shared = self.0.engine.lock_shared();
                if let Some(n) = shared.turn_starts_waiting.get_mut(&self.0.thread_id) {
                    *n -= 1;
                    if *n == 0 {
                        shared.turn_starts_waiting.remove(&self.0.thread_id);
                    }
                }
            }
        }
        let mut waiting = None;
        loop {
            let released = self.engine.turn_start_gate.notified();
            {
                let mut shared = self.engine.lock_shared();
                if !shared.held_turn_starts.contains(&self.thread_id) {
                    break;
                }
                if waiting.is_none() {
                    *shared
                        .turn_starts_waiting
                        .entry(self.thread_id.clone())
                        .or_default() += 1;
                    waiting = Some(Waiting(self));
                }
            }
            released.await;
        }
        drop(waiting);
    }
}

fn ids(inputs: &[EngineInput]) -> Vec<String> {
    inputs.iter().map(|i| i.input_id.to_string()).collect()
}

/// Opens the probes held by [FakeEngine::hold_probes].
pub struct ProbeHold(tokio::sync::watch::Sender<bool>);

/// One start_turn waiting on [FakeEngine::hold_all_turn_starts]; counts it down when it ends.
struct HeldTurnStart(Arc<Mutex<Shared>>);

/// One interrupt waiting on [FakeEngine::hold_interrupt_calls]; counts it down when it ends.
struct HeldInterruptCall(Arc<Mutex<Shared>>);

impl Drop for HeldInterruptCall {
    fn drop(&mut self) {
        if let Ok(mut shared) = self.0.lock() {
            shared.interrupt_calls_held -= 1;
        }
    }
}

impl Drop for HeldTurnStart {
    fn drop(&mut self) {
        if let Ok(mut shared) = self.0.lock() {
            shared.turn_starts_held_by_all -= 1;
        }
    }
}

/// One withdraw_memory waiting on [FakeEngine::hold_withdrawals]; counts it down when it ends.
struct HeldWithdrawal(Arc<Mutex<Shared>>, ThreadId);

/// P0-01.8: where one withdraw_memory call sits among [FakeEngine::calls]: `arrived` and
/// `answered` are the number of calls recorded before it arrived and before it answered (None:
/// still waiting, or its caller gave up). A [FakeCall::Shutdown] at index `i` came after the
/// answer when `answered <= i`. `given_up`: the same count when its caller dropped it while it
/// was held in [FakeEngine::hold_withdrawals].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WithdrawalMark {
    pub thread_id: ThreadId,
    pub arrived: usize,
    pub answered: Option<usize>,
    pub given_up: Option<usize>,
}

/// Marks a held withdraw_memory call given up when its caller drops it while it waits.
struct GivenUpWithdrawal(Option<(Arc<Mutex<Shared>>, usize)>);

impl Drop for GivenUpWithdrawal {
    fn drop(&mut self) {
        if let Some((shared, mark)) = self.0.take()
            && let Ok(mut shared) = shared.lock()
        {
            shared.withdrawal_marks[mark].given_up = Some(shared.calls.len());
        }
    }
}

impl Drop for HeldWithdrawal {
    fn drop(&mut self) {
        if let Ok(mut shared) = self.0.lock()
            && let Some(waiting) = shared.withdrawals_waiting.get_mut(&self.1)
        {
            *waiting -= 1;
        }
    }
}

/// One ungated start_turn waiting on [FakeEngine::hold_ungated_turns]; counts it down when it
/// ends.
struct HeldUngatedTurn(Arc<Mutex<Shared>>);

impl Drop for HeldUngatedTurn {
    fn drop(&mut self) {
        if let Ok(mut shared) = self.0.lock() {
            shared.ungated_turns_held -= 1;
        }
    }
}

impl ProbeHold {
    /// Let every held probe (and any later one under this hold) finish.
    pub fn release(self) {
        self.0.send_replace(true);
    }
}

async fn wait_for_release(hold: Option<tokio::sync::watch::Receiver<bool>>) {
    if let Some(mut hold) = hold {
        // A dropped hold also opens: a test that ends early never strands a probe.
        let _ = hold.wait_for(|open| *open).await;
    }
}
