//! Scripted engine for tests and for UI work without Codex (`GOAT2_ENGINE=fake`).
//!
//! By default every turn streams `fake reply: <input text>` and finishes `Done` after
//! [FakeScript::turn_ms]. Tests switch `auto_finish` off and drive events with
//! [FakeEngine::emit], queue specific turn/steer answers, and read the recorded calls.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    AssistantMessagePhase, EngineDriver, EngineItemLocator, EngineRef, EngineTurnRef, ItemId,
    MessageId, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};
use tokio::sync::mpsc;

use super::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineSession,
    ProgramStatus, RequestAnswer, RunningProgram, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate,
    SessionSpec, SteerResult, TurnOutcome, TurnSettings, TurnStartResult,
};
use crate::util::{new_id, now_rfc3339};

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
    /// How often each thread's sessions were asked is_resumable (the host's idle checks).
    resumable_queries: HashMap<ThreadId, usize>,
    /// When set, answer_request fails with an error naming the key (as the Codex driver does).
    fail_answers: bool,
    /// What [EngineFactory::probe] answers; `None` = Unsupported (the trait default).
    probe: Option<Result<goat2_contracts::ProviderProbeResult, EngineError>>,
    supports_plan_mode: bool,
    /// How long a probe takes.
    probe_delay: Duration,
    /// When set, a session's native skill list never answers (a stalled discovery).
    stall_native_skills: bool,
    /// While set and not yet opened, probes wait for [ProbeHold::release] after their delay
    /// ([FakeEngine::hold_probes]).
    probe_hold: Option<tokio::sync::watch::Receiver<bool>>,
    /// While set, auth_logout waits for its [ProbeHold] and then fails ([FakeEngine::hold_logout]);
    /// unset, it is unsupported (the trait default).
    logout_hold: Option<tokio::sync::watch::Receiver<bool>>,
    /// How many auth_logout calls arrived.
    logouts: usize,
    /// How many probes ran.
    probes: usize,
    /// The provider instances probes and session starts were handed, in order.
    probe_targets: Vec<crate::engine::ProviderTarget>,
    /// The options each probe through [EngineFactory::probe_instance_with] received, with its
    /// instance id, in order.
    probe_options: Vec<(String, crate::engine::ProbeOptions)>,
    /// Per-instance probe results ([FakeEngine::set_probe_for]); others use `probe`.
    probe_for: std::collections::HashMap<
        String,
        Result<goat2_contracts::ProviderProbeResult, EngineError>,
    >,
    start_targets: Vec<Option<crate::engine::ProviderTarget>>,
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
    live_capabilities: Option<goat2_contracts::ProviderCapabilities>,
    /// Override for `EngineFactory::screen_approval_identity()`. `None` defaults to `true`.
    screen_approval_identity: Option<bool>,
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
    pub fn set_live_capabilities(&self, caps: Option<goat2_contracts::ProviderCapabilities>) {
        self.shared.lock().expect("fake").live_capabilities = caps;
    }
    /// Builder configuring what `EngineFactory::screen_approval_identity()` reports (defaults to
    /// `true` so fake sessions exercise screen capabilities unless a test opts out).
    pub fn with_screen_approval_identity(self, enabled: bool) -> Self {
        self.set_screen_approval_identity(enabled);
        self
    }

    /// Updates what `EngineFactory::screen_approval_identity()` reports for subsequent starts.
    pub fn set_screen_approval_identity(&self, enabled: bool) {
        self.shared.lock().expect("fake").screen_approval_identity = Some(enabled);
    }

    pub fn set_supports_plan_mode(&self, supported: bool) {
        self.shared.lock().expect("fake").supports_plan_mode = supported;
    }
    pub fn set_fork_capabilities(&self, capabilities: goat2_contracts::ProviderCapabilities) {
        self.shared.lock().expect("fake").fork_capabilities = Some(capabilities);
    }

    pub fn set_fork_result(&self, result: Result<EngineRef, EngineError>) {
        self.shared.lock().expect("fake").fork_result = Some(result);
    }

    pub fn fork_specs(&self) -> Vec<super::NativeForkSpec> {
        self.shared.lock().expect("fake").fork_specs.clone()
    }

    pub fn hold_forks(&self) -> ProbeHold {
        let (tx, rx) = tokio::sync::watch::channel(false);
        self.shared.lock().expect("fake").fork_hold = Some(rx);
        ProbeHold(tx)
    }

    /// From now on start_turn waits, before it decides its answer, until the returned hold is
    /// released (or dropped): a turn start the engine has not accepted yet.
    pub fn hold_all_turn_starts(&self) -> ProbeHold {
        let (tx, rx) = tokio::sync::watch::channel(false);
        self.shared.lock().expect("fake").all_turn_start_hold = Some(rx);
        ProbeHold(tx)
    }

    /// start_turn calls waiting on [FakeEngine::hold_all_turn_starts] now.
    /// Starts and turns whose [SendGate] refused them (P0-01.8).
    pub fn refused_sends(&self) -> usize {
        self.shared.lock().expect("fake").refused_sends
    }

    pub fn turn_starts_held_by_all(&self) -> usize {
        self.shared.lock().expect("fake").turn_starts_held_by_all
    }

    /// From now on every interrupt call waits, before it records or does anything, until the
    /// returned hold is released (or dropped): an engine whose driver never answers the interrupt.
    pub fn hold_interrupt_calls(&self) -> ProbeHold {
        let (tx, rx) = tokio::sync::watch::channel(false);
        self.shared.lock().expect("fake").interrupt_call_hold = Some(rx);
        ProbeHold(tx)
    }

    /// interrupt calls waiting on [FakeEngine::hold_interrupt_calls] now.
    pub fn interrupt_calls_held(&self) -> usize {
        self.shared.lock().expect("fake").interrupt_calls_held
    }

    /// From now on an interrupt that names no turn cancels the start its session holds at that
    /// moment ([FakeEngine::hold_all_turn_starts]): it answers Declined, as Codex's driver declines
    /// its current dispatch on an empty-id stop. A start that begins after it, or one on another
    /// session (a newer engine process), is not touched.
    pub fn empty_interrupts_cancel_held_starts(&self, on: bool) {
        self.shared
            .lock()
            .expect("fake")
            .empty_interrupt_cancels_start = on;
    }

    /// Held starts an empty-id interrupt cancelled so far
    /// ([FakeEngine::empty_interrupts_cancel_held_starts]).
    pub fn starts_cancelled_by_empty_interrupts(&self) -> usize {
        self.shared
            .lock()
            .expect("fake")
            .starts_cancelled_by_empty_interrupts
    }

    /// From now on an ungated start_turn waits, before its gate, until the returned hold is
    /// released (or dropped).
    pub fn hold_ungated_turns(&self) -> ProbeHold {
        let (tx, rx) = tokio::sync::watch::channel(false);
        self.shared.lock().expect("fake").ungated_turn_hold = Some(rx);
        ProbeHold(tx)
    }

    /// Ungated start_turn calls waiting on [FakeEngine::hold_ungated_turns] now.
    pub fn ungated_turns_held(&self) -> usize {
        self.shared.lock().expect("fake").ungated_turns_held
    }

    /// From now on an ungated start_turn goes through the gate its session was started with
    /// (ACP passes a first prompt that carries the session's preamble through it).
    pub fn ungated_turns_use_the_session_gate(&self) {
        self.shared
            .lock()
            .expect("fake")
            .ungated_turns_use_session_gate = true;
    }

    /// The next gated start_turn answers `Declined(SEND_REFUSED_MEMORY_WITHDRAWN)` as if its
    /// gate refused it, without asking the gate (the turn's own memory was withdrawn).
    pub fn refuse_next_gated_turn(&self) {
        self.shared.lock().expect("fake").refuse_gated_turns += 1;
    }

    pub fn new(script: FakeScript) -> Self {
        let engine = Self::default();
        engine.shared.lock().expect("fake").script = script;
        engine
    }

    /// Make every later answer_request fail with an error that names the key.
    pub fn fail_answers(&self, fail: bool) {
        self.shared.lock().expect("fake").fail_answers = fail;
    }

    /// Let read_item answer this item for that engine locator (a detail re-read, get_turn_item).
    pub fn set_read_item(&self, turn_id: &str, item_id: &str, item: TurnItem) {
        self.shared
            .lock()
            .expect("fake")
            .read_items
            .insert((turn_id.to_string(), item_id.to_string()), item);
    }

    /// Let read_subagent_detail answer this subagent item's run (G25 2C).
    pub fn set_subagent_detail(&self, item_id: &str, detail: goat2_engine_api::SubagentDetail) {
        self.shared
            .lock()
            .expect("fake")
            .subagent_details
            .insert(item_id.to_string(), detail);
    }

    /// Report these capability flags instead of Codex's.
    pub fn set_capabilities(&self, capabilities: goat2_contracts::ProviderCapabilities) {
        self.shared.lock().expect("fake").capabilities = Some(capabilities);
    }

    /// Codex's flags with active steering off (an engine that cannot steer).
    pub fn without_steering(&self) {
        let mut caps = super::codex::codex_capabilities();
        caps.turns.supports_active_steering = false;
        self.set_capabilities(caps);
    }

    pub fn set_script(&self, script: FakeScript) {
        self.shared.lock().expect("fake").script = script;
    }

    /// What generate_text answers from now on (None: Unsupported, Some(Err): a driver error),
    /// and how long it takes.
    pub fn set_text_answer(
        &self,
        answer: Option<Result<serde_json::Value, String>>,
        delay: Duration,
    ) {
        self.set_text_result(answer.map(|a| a.map_err(EngineError::Transport)), delay);
    }

    /// Like [FakeEngine::set_text_answer], with the driver error given as it is (a refusal).
    pub fn set_text_result(
        &self,
        answer: Option<Result<serde_json::Value, EngineError>>,
        delay: Duration,
    ) {
        let mut shared = self.shared.lock().expect("fake");
        shared.text_answer = answer;
        shared.text_delay = delay;
    }

    /// Hold every generate_text call until [FakeEngine::release_text].
    pub fn hold_text(&self) {
        self.shared.lock().expect("fake").text_hold =
            Some(Arc::new(tokio::sync::Semaphore::new(0)));
    }

    /// Let held generate_text calls answer.
    pub fn release_text(&self) {
        if let Some(hold) = self.shared.lock().expect("fake").text_hold.take() {
            hold.add_permits(tokio::sync::Semaphore::MAX_PERMITS / 2);
        }
    }

    /// Make generate_text panic (true) or answer again (false).
    pub fn panic_text(&self, panic: bool) {
        self.shared.lock().expect("fake").text_panic = panic;
    }

    pub fn calls(&self) -> Vec<FakeCall> {
        self.shared.lock().expect("fake").calls.clone()
    }

    /// Texts passed to start_turn, including calls the fake declines.
    pub fn turn_attempts(&self) -> Vec<(ThreadId, Vec<String>)> {
        self.shared.lock().expect("fake").turn_attempts.clone()
    }

    /// The attachments of each input start_turn and steer were handed (declined ones included),
    /// as the engine got them.
    pub fn input_attachments(&self) -> Vec<(ThreadId, Vec<goat2_contracts::ChatAttachment>)> {
        self.shared.lock().expect("fake").input_attachments.clone()
    }

    pub fn input_kinds(&self) -> Vec<(ThreadId, goat2_engine_api::EngineInputKind)> {
        self.shared.lock().expect("fake").input_kinds.clone()
    }

    /// The most concurrent process starts seen.
    pub fn max_concurrent_starts(&self) -> usize {
        self.max_starting.load(Ordering::SeqCst)
    }

    pub fn push_turn_result(&self, thread_id: &ThreadId, result: TurnStartResult) {
        let mut shared = self.shared.lock().expect("fake");
        shared
            .turn_results
            .entry(thread_id.clone())
            .or_default()
            .push_back(result);
    }

    /// Answer the next turn start of any thread (one without its own queued answer) with this,
    /// for a thread whose id is not known yet.
    pub fn push_next_turn_result(&self, result: TurnStartResult) {
        self.shared
            .lock()
            .expect("fake")
            .next_turn_results
            .push_back(result);
    }

    pub fn push_steer_result(&self, thread_id: &ThreadId, result: SteerResult) {
        let mut shared = self.shared.lock().expect("fake");
        shared
            .steer_results
            .entry(thread_id.clone())
            .or_default()
            .push_back(result);
    }

    /// The process group id a thread's fake process reports.
    pub fn set_pgid(&self, thread_id: &ThreadId, pgid: i32) {
        self.shared
            .lock()
            .expect("fake")
            .pgids
            .insert(thread_id.clone(), pgid);
    }

    /// Attach a test child to a session so shutdown reaps it like a real engine.
    pub fn set_shutdown_child(&self, thread_id: &ThreadId, child: tokio::process::Child) {
        self.shared
            .lock()
            .expect("fake")
            .shutdown_children
            .insert(thread_id.clone(), child);
    }

    /// Waits until a hanging shutdown of this thread's session ([FakeEngine::hang_shutdown]) was
    /// given up by its caller (its future dropped): a host that abandoned the engine.
    pub async fn shutdown_abandoned(&self, thread_id: &ThreadId) {
        self.wait_for_shutdowns(|shared| shared.abandoned_shutdowns.get(thread_id))
            .await;
    }

    /// Waits until a hanging shutdown of this thread's session ([FakeEngine::hang_shutdown]) has
    /// begun. The waiter is woken in the shutdown call itself, so it runs before the clock can
    /// move on.
    pub async fn shutdown_hanging(&self, thread_id: &ThreadId) {
        self.wait_for_shutdowns(|shared| shared.hanging_shutdowns.get(thread_id))
            .await;
    }

    async fn wait_for_shutdowns(&self, count: impl Fn(&Shared) -> Option<&usize>) {
        loop {
            let notify = self
                .shared
                .lock()
                .expect("fake")
                .abandoned_shutdown_notify
                .clone();
            let abandoned = notify.notified();
            tokio::pin!(abandoned);
            abandoned.as_mut().enable();
            if count(&self.shared.lock().expect("fake")).is_some_and(|n| *n > 0) {
                return;
            }
            abandoned.await;
        }
    }

    /// Make this thread's session shutdown never finish.
    pub fn hang_shutdown(&self, thread_id: &ThreadId) {
        self.shared
            .lock()
            .expect("fake")
            .hang_shutdown
            .insert(thread_id.clone());
    }

    /// Shutdowns of this thread's sessions called from now on finish again; one already hanging
    /// ([FakeEngine::hang_shutdown]) keeps hanging.
    pub fn stop_hanging_shutdown(&self, thread_id: &ThreadId) {
        self.shared
            .lock()
            .expect("fake")
            .hang_shutdown
            .remove(thread_id);
    }

    pub fn set_rss(&self, thread_id: &ThreadId, bytes: u64) {
        self.shared
            .lock()
            .expect("fake")
            .rss
            .insert(thread_id.clone(), bytes);
    }

    /// What this thread's live session answers from program_status until its next process
    /// start (default Unknown).
    pub fn set_program_status(&self, thread_id: &ThreadId, status: ProgramStatus) {
        self.shared
            .lock()
            .expect("fake")
            .program_status
            .insert(thread_id.clone(), status);
    }

    /// Mark this thread's live session as exited/closing until a fresh process start replaces it.
    pub fn mark_exited(&self, thread_id: &ThreadId) {
        self.shared
            .lock()
            .expect("fake")
            .exited_sessions
            .insert(thread_id.clone());
    }

    /// What this thread's sessions answer from is_resumable (default true), across starts.
    pub fn set_resumable(&self, thread_id: &ThreadId, resumable: bool) {
        let mut shared = self.shared.lock().expect("fake");
        if resumable {
            shared.not_resumable.remove(thread_id);
        } else {
            shared.not_resumable.insert(thread_id.clone());
        }
    }

    /// What this thread's sessions answer from has_pending_background_work (default false).
    pub fn set_background_work(&self, thread_id: &ThreadId, running: bool) {
        let mut shared = self.shared.lock().expect("fake");
        if running {
            shared.background_work.insert(thread_id.clone());
        } else {
            shared.background_work.remove(thread_id);
        }
    }

    /// How often this thread's sessions answered is_resumable (one per host idle check).
    pub fn resumable_queries(&self, thread_id: &ThreadId) -> usize {
        let shared = self.shared.lock().expect("fake");
        shared
            .resumable_queries
            .get(thread_id)
            .copied()
            .unwrap_or(0)
    }

    /// What this thread's live session answers from running_program until its next process
    /// start (default None).
    pub fn set_running_program(&self, thread_id: &ThreadId, program: RunningProgram) {
        self.shared
            .lock()
            .expect("fake")
            .running_program
            .insert(thread_id.clone(), program);
    }

    /// What the next probes answer.
    pub fn set_probe(&self, probe: Result<goat2_contracts::ProviderProbeResult, EngineError>) {
        self.shared.lock().expect("fake").probe = Some(probe);
    }

    /// What probing one provider instance answers (two instances listing different models).
    pub fn set_probe_for(
        &self,
        instance_id: &str,
        probe: Result<goat2_contracts::ProviderProbeResult, EngineError>,
    ) {
        self.shared
            .lock()
            .expect("fake")
            .probe_for
            .insert(instance_id.to_owned(), probe);
    }

    /// Make every session's native skill list hang (a discovery stuck on a slow folder).
    pub fn stall_native_skill_discovery(&self) {
        self.shared.lock().expect("fake").stall_native_skills = true;
    }

    /// Make every probe take `delay`.
    pub fn set_probe_delay(&self, delay: Duration) {
        self.shared.lock().expect("fake").probe_delay = delay;
    }

    /// Hold every probe from now on until the returned [ProbeHold] is released (each still
    /// counts in [FakeEngine::probes] when it starts): a test keeps a probe in flight across a
    /// step without guessing a delay.
    pub fn hold_probes(&self) -> ProbeHold {
        let (open, held) = tokio::sync::watch::channel(false);
        self.shared.lock().expect("fake").probe_hold = Some(held);
        ProbeHold(open)
    }

    /// Hold steer answers until the returned handle is released.
    pub fn hold_steers(&self) -> ProbeHold {
        let (open, held) = tokio::sync::watch::channel(false);
        self.shared.lock().expect("fake").steer_hold = Some(held);
        ProbeHold(open)
    }

    /// From now on auth_logout waits until the returned hold is released, then fails.
    pub fn hold_logout(&self) -> ProbeHold {
        let (open, held) = tokio::sync::watch::channel(false);
        self.shared.lock().expect("fake").logout_hold = Some(held);
        ProbeHold(open)
    }

    /// How many auth_logout calls arrived.
    pub fn logouts(&self) -> usize {
        self.shared.lock().expect("fake").logouts
    }

    /// Make start_continuation answer Declined (the engine no longer holds the key).
    pub fn decline_continuations(&self, decline: bool) {
        self.shared.lock().expect("fake").decline_continuations = decline;
    }

    /// Report `driver` in the EngineRef of later starts (the fake stands in for any driver).
    pub fn set_driver(&self, driver: EngineDriver) {
        self.shared.lock().expect("fake").driver = Some(driver);
    }

    /// Make start_continuation answer Unknown (no answer from the engine).
    pub fn unknown_continuations(&self, unknown: bool) {
        self.shared.lock().expect("fake").unknown_continuations = unknown;
    }

    /// Hold every later interrupt: the turn keeps running until [FakeEngine::release_interrupts].
    /// Hold every process start (it counts as starting) until called again with false.
    pub fn hold_starts(&self, hold: bool) {
        self.shared.lock().expect("fake").hold_starts = hold;
        if !hold {
            self.start_gate.notify_waiters();
        }
    }

    /// Process starts in flight now.
    pub fn starts_in_flight(&self) -> usize {
        self.starting.load(Ordering::SeqCst)
    }

    /// Hold every later start_turn and start_continuation of a thread (counted by
    /// [FakeEngine::turn_starts_in_flight]) until called again with false; each held call then
    /// answers as it would have (a pushed TurnStartResult included). An accepted start_turn has
    /// recorded its turn and sent its TurnStarted (unless held or delayed) before it waits, like
    /// Codex reporting turn/started before the turn/start answer.
    pub fn hold_turn_starts(&self, thread_id: &ThreadId, hold: bool) {
        let mut shared = self.shared.lock().expect("fake");
        if hold {
            shared.held_turn_starts.insert(thread_id.clone());
        } else {
            shared.held_turn_starts.remove(thread_id);
            drop(shared);
            self.turn_start_gate.notify_waiters();
        }
    }

    /// start_turn / start_continuation calls of a thread waiting in [FakeEngine::hold_turn_starts].
    pub fn turn_starts_in_flight(&self, thread_id: &ThreadId) -> usize {
        self.shared
            .lock()
            .expect("fake")
            .turn_starts_waiting
            .get(thread_id)
            .copied()
            .unwrap_or(0)
    }

    /// Hold the TurnStarted of a thread's later accepted turns until called again with false,
    /// which sends the held events in order.
    pub fn hold_turn_started(&self, thread_id: &ThreadId, hold: bool) {
        let mut shared = self.shared.lock().expect("fake");
        if hold {
            shared
                .held_turn_started
                .entry(thread_id.clone())
                .or_default();
        } else if let Some(held) = shared.held_turn_started.remove(thread_id) {
            for (tx, event) in held {
                let _ = tx.send(event);
            }
        }
    }

    pub fn hold_interrupts(&self, hold: bool) {
        self.shared.lock().expect("fake").hold_interrupts = hold;
    }

    /// Answer the held interrupts of a thread: each turn finishes as interrupted.
    pub fn release_interrupts(&self, thread_id: &ThreadId) -> usize {
        let mut shared = self.shared.lock().expect("fake");
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut shared.held_interrupts)
            .into_iter()
            .partition(|(t, _)| t == thread_id);
        shared.held_interrupts = rest;
        for (thread, turn) in &mine {
            if shared.active_turn.get(thread).map(String::as_str) == Some(turn.as_str()) {
                shared.active_turn.remove(thread);
                if let Some(tx) = shared.senders.get(thread) {
                    let _ = tx.send(EngineEvent::TurnFinished {
                        turn_id: turn.clone(),
                        outcome: TurnOutcome::Interrupted,
                    });
                }
            }
        }
        mine.len()
    }

    /// Make start_continuation take `delay` before it answers.
    pub fn set_continuation_delay(&self, delay: Duration) {
        self.shared.lock().expect("fake").continuation_delay = delay;
    }

    /// How many probes ran so far.
    pub fn probes(&self) -> usize {
        self.shared.lock().expect("fake").probes
    }

    /// The instances probes were run for, in order.
    pub fn probe_targets(&self) -> Vec<crate::engine::ProviderTarget> {
        self.shared.lock().expect("fake").probe_targets.clone()
    }

    /// The options each host probe (through [EngineFactory::probe_instance_with]) received, with
    /// its instance id, in order.
    pub fn probe_options(&self) -> Vec<(String, crate::engine::ProbeOptions)> {
        self.shared.lock().expect("fake").probe_options.clone()
    }

    /// The instance each session start was handed, in order.
    /// The instructions each session start was handed, in order.
    pub fn start_instructions(&self) -> Vec<Option<crate::engine::Instructions>> {
        self.shared.lock().expect("fake").start_instructions.clone()
    }

    /// P0-01.8: every withdraw_memory call so far (thread, replacement), in order; recorded when
    /// the call arrives, before any hold.
    pub fn withdrawals(&self) -> Vec<(ThreadId, Option<crate::engine::Instructions>)> {
        self.shared.lock().expect("fake").withdrawals.clone()
    }

    /// P0-01.8: where each withdraw_memory call sits among [FakeEngine::calls] (see
    /// [WithdrawalMark]), in call order.
    pub fn withdrawal_marks(&self) -> Vec<WithdrawalMark> {
        self.shared.lock().expect("fake").withdrawal_marks.clone()
    }

    /// From now on withdraw_memory of `thread_id` waits until the returned hold is released (or
    /// dropped): an engine that has not answered yet.
    pub fn hold_withdrawals(&self, thread_id: &ThreadId) -> ProbeHold {
        let (tx, rx) = tokio::sync::watch::channel(false);
        self.shared
            .lock()
            .expect("fake")
            .withdraw_holds
            .insert(thread_id.clone(), rx);
        ProbeHold(tx)
    }

    /// withdraw_memory calls of `thread_id` waiting in [FakeEngine::hold_withdrawals] now.
    pub fn withdrawals_waiting(&self, thread_id: &ThreadId) -> usize {
        self.shared
            .lock()
            .expect("fake")
            .withdrawals_waiting
            .get(thread_id)
            .copied()
            .unwrap_or(0)
    }

    /// withdraw_memory of `thread_id` answers an error (after any hold) while `fail` is set.
    pub fn fail_withdrawals(&self, thread_id: &ThreadId, fail: bool) {
        let mut shared = self.shared.lock().expect("fake");
        if fail {
            shared.failing_withdrawals.insert(thread_id.clone());
        } else {
            shared.failing_withdrawals.remove(thread_id);
        }
    }

    /// The session skills each session start was handed, in order.
    pub fn start_skills(&self) -> Vec<crate::engine::SessionSkills> {
        self.shared.lock().expect("fake").start_skills.clone()
    }

    pub fn start_targets(&self) -> Vec<Option<crate::engine::ProviderTarget>> {
        self.shared.lock().expect("fake").start_targets.clone()
    }

    /// The resolved external MCP servers each session start was handed, in order.
    pub fn start_external_mcp_servers(&self) -> Vec<Vec<crate::engine::ResolvedExternalMcpServer>> {
        self.shared
            .lock()
            .expect("fake")
            .start_external_mcp_servers
            .clone()
    }

    /// `(thread_id, engine.cwd, resume_id)` for each session start, in order.
    pub fn start_cwds(&self) -> Vec<(ThreadId, String, Option<String>)> {
        self.shared.lock().expect("fake").start_cwds.clone()
    }

    /// Offer sign-in (`methods`, answering a start with `start`) and install (answering with
    /// `install`).
    pub fn set_provider_setup(
        &self,
        auth: Option<(
            Vec<goat2_contracts::ProviderAuthMethod>,
            goat2_contracts::ProviderAuthState,
        )>,
        install: Option<goat2_contracts::ProviderInstallState>,
    ) {
        let mut shared = self.shared.lock().expect("fake");
        shared.setup = Some(goat2_contracts::ProviderSetup {
            can_authenticate: auth.is_some(),
            can_install: install.is_some(),
            documentation_url: None,
        });
        shared.auth = auth;
        shared.install = install;
    }

    /// The update channel of the last sign-in start, to send its later phases.
    pub fn auth_updates(
        &self,
    ) -> Option<mpsc::UnboundedSender<goat2_contracts::ProviderAuthState>> {
        self.shared.lock().expect("fake").auth_updates.clone()
    }

    pub fn auth_starts(&self) -> usize {
        self.shared.lock().expect("fake").auth_starts
    }

    /// Sign-in answers seen: (flow id, interaction id, credential field names).
    pub fn auth_responses(&self) -> Vec<(String, String, Vec<String>)> {
        self.shared.lock().expect("fake").auth_responses.clone()
    }

    /// Flows a pasted sign-in address finished (flow ids; the address is never kept).
    pub fn auth_completions(&self) -> Vec<String> {
        self.shared.lock().expect("fake").auth_completions.clone()
    }

    /// Make auth_respond answer with `flow_id` and `phase` (a driver that names another flow,
    /// or checks a key on submit).
    pub fn set_auth_respond_answer(
        &self,
        flow_id: Option<&str>,
        phase: goat2_contracts::ProviderAuthPhase,
    ) {
        self.shared.lock().expect("fake").auth_respond_answer =
            Some((flow_id.map(str::to_owned), phase));
    }

    /// The update channel of the last install start.
    pub fn install_updates(
        &self,
    ) -> Option<mpsc::UnboundedSender<goat2_contracts::ProviderInstallState>> {
        self.shared.lock().expect("fake").install_updates.clone()
    }

    /// The text of every turn the engine accepted for a thread (inputs joined by newlines).
    pub fn turn_texts(&self, thread_id: &ThreadId) -> Vec<String> {
        self.shared
            .lock()
            .expect("fake")
            .turn_texts
            .get(thread_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Inputs handed to the fake, including in-process provenance, for host integration tests.
    pub fn turn_inputs(&self, thread_id: &ThreadId) -> Vec<Vec<EngineInput>> {
        self.shared
            .lock()
            .expect("fake")
            .turn_inputs
            .get(thread_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn steer_inputs(&self, thread_id: &ThreadId) -> Vec<Vec<EngineInput>> {
        self.shared
            .lock()
            .expect("fake")
            .steer_inputs
            .get(thread_id)
            .cloned()
            .unwrap_or_default()
    }

    /// The turn currently running in a thread's fake process.
    pub fn active_turn(&self, thread_id: &ThreadId) -> Option<String> {
        self.shared
            .lock()
            .expect("fake")
            .active_turn
            .get(thread_id)
            .cloned()
    }

    /// Send an event from a thread's fake process. Returns false when no process is running.
    pub fn emit(&self, thread_id: &ThreadId, event: EngineEvent) -> bool {
        let mut shared = self.shared.lock().expect("fake");
        if let EngineEvent::TurnFinished { .. } = &event {
            shared.active_turn.remove(thread_id);
        }
        shared
            .senders
            .get(thread_id)
            .is_some_and(|tx| tx.send(event).is_ok())
    }

    /// Emit a content delta for the current turn.
    pub fn content_delta(
        &self,
        thread_id: &ThreadId,
        item_id: ItemId,
        stream_kind: goat2_contracts::ContentStreamKind,
        text: &str,
    ) -> bool {
        let Some(turn_id) = self.active_turn(thread_id) else {
            return false;
        };
        self.emit(
            thread_id,
            EngineEvent::ContentDelta {
                turn_id,
                item_id,
                stream_kind,
                text: text.to_owned(),
            },
        )
    }

    /// Finish the running turn with a final answer.
    pub fn finish_turn(&self, thread_id: &ThreadId, answer: &str) -> bool {
        let Some(turn_id) = self.active_turn(thread_id) else {
            return false;
        };
        for event in reply_events(thread_id, &turn_id, answer) {
            self.emit(thread_id, event);
        }
        self.emit(
            thread_id,
            EngineEvent::TurnFinished {
                turn_id,
                outcome: TurnOutcome::Done,
            },
        )
    }

    /// End a thread's process as if it crashed.
    pub fn crash(&self, thread_id: &ThreadId, reason: &str) -> bool {
        let tx = {
            let mut shared = self.shared.lock().expect("fake");
            shared.active_turn.remove(thread_id);
            shared.senders.remove(thread_id)
        };
        tx.is_some_and(|tx| {
            tx.send(EngineEvent::Exited {
                reason: reason.to_owned(),
            })
            .is_ok()
        })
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
                let mut shared = self.0.engine.shared.lock().expect("fake");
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
                let mut shared = self.engine.shared.lock().expect("fake");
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

#[async_trait]
impl EngineFactory for FakeEngine {
    fn supports_plan_mode(&self, _: &goat2_contracts::ProviderProbeResult) -> bool {
        self.shared.lock().expect("fake").supports_plan_mode
    }
    async fn generate_text(
        &self,
        _target: &crate::engine::ProviderTarget,
        request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        let (answer, delay, hold, panic) = {
            let mut shared = self.shared.lock().expect("fake");
            shared.calls.push(FakeCall::GenerateText {
                thread_id: request.thread_id.clone(),
                model: request.model.clone(),
                reasoning_effort: request.reasoning_effort.clone(),
                prompt: request.prompt.clone(),
            });
            (
                shared.text_answer.clone(),
                shared.text_delay,
                shared.text_hold.clone(),
                shared.text_panic,
            )
        };
        assert!(!panic, "fake generate_text panic");
        if let Some(hold) = hold {
            let _ = hold.acquire().await;
        }
        tokio::time::sleep(delay).await;
        match answer {
            None => Err(EngineError::Unsupported("generate_text".into())),
            Some(Ok(value)) => Ok(value),
            Some(Err(error)) => Err(error),
        }
    }

    async fn auth_logout(
        &self,
        target: &crate::engine::ProviderTarget,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        let _ = target;
        let hold = {
            let mut shared = self.shared.lock().expect("fake");
            shared.logouts += 1;
            shared.logout_hold.clone()
        };
        let Some(hold) = hold else {
            return Err(EngineError::Unsupported("auth_logout".into()));
        };
        wait_for_release(Some(hold)).await;
        Err(EngineError::Transport("the agent's sign-out failed".into()))
    }

    /// The fake stands in for Codex, so it reports v1's Codex capabilities.
    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        let shared = self.shared.lock().expect("fake");
        shared
            .fork_capabilities
            .clone()
            .or_else(|| shared.capabilities.clone())
            .unwrap_or_else(super::codex::codex_capabilities)
    }

    fn screen_approval_identity(&self) -> bool {
        self.shared
            .lock()
            .expect("fake")
            .screen_approval_identity
            .unwrap_or(true)
    }

    async fn fork(&self, spec: super::NativeForkSpec) -> Result<EngineRef, EngineError> {
        let (result, hold) = {
            let mut shared = self.shared.lock().expect("fake");
            shared.fork_specs.push(spec);
            (shared.fork_result.clone(), shared.fork_hold.clone())
        };
        wait_for_release(hold).await;
        result.unwrap_or_else(|| Err(EngineError::Unsupported("fork".into())))
    }

    async fn probe(&self) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        let (probe, delay, hold) = {
            let mut shared = self.shared.lock().expect("fake");
            shared.probes += 1;
            (
                shared.probe.clone(),
                shared.probe_delay,
                shared.probe_hold.clone(),
            )
        };
        tokio::time::sleep(delay).await;
        wait_for_release(hold).await;
        probe.unwrap_or_else(|| Err(EngineError::Unsupported("probe".into())))
    }

    async fn probe_instance(
        &self,
        target: &crate::engine::ProviderTarget,
    ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        let own = {
            let mut shared = self.shared.lock().expect("fake");
            shared.probe_targets.push(target.clone());
            shared
                .probe_for
                .get(&target.instance_id.to_string())
                .cloned()
                .map(|probe| (probe, shared.probe_delay, shared.probe_hold.clone()))
        };
        match own {
            Some((probe, delay, hold)) => {
                tokio::time::sleep(delay).await;
                wait_for_release(hold).await;
                probe
            }
            None => self.probe().await,
        }
    }

    async fn probe_instance_with(
        &self,
        target: &crate::engine::ProviderTarget,
        options: &crate::engine::ProbeOptions,
    ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        self.shared
            .lock()
            .expect("fake")
            .probe_options
            .push((target.instance_id.to_string(), options.clone()));
        self.probe_instance(target).await
    }

    fn setup(&self) -> goat2_contracts::ProviderSetup {
        self.shared
            .lock()
            .expect("fake")
            .setup
            .clone()
            .unwrap_or(goat2_contracts::ProviderSetup {
                can_authenticate: false,
                can_install: false,
                documentation_url: None,
            })
    }

    async fn auth_methods(
        &self,
        _target: &super::ProviderTarget,
    ) -> Result<Vec<goat2_contracts::ProviderAuthMethod>, EngineError> {
        let shared = self.shared.lock().expect("fake");
        shared
            .auth
            .as_ref()
            .map(|(methods, _)| methods.clone())
            .ok_or_else(|| EngineError::Unsupported("auth_methods".into()))
    }

    async fn auth_start(
        &self,
        _target: &super::ProviderTarget,
        _method_id: Option<String>,
        updates: mpsc::UnboundedSender<goat2_contracts::ProviderAuthState>,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        let mut shared = self.shared.lock().expect("fake");
        let Some((_, start)) = shared.auth.clone() else {
            return Err(EngineError::Unsupported("auth_start".into()));
        };
        shared.auth_starts += 1;
        shared.auth_updates = Some(updates);
        Ok(start)
    }

    async fn auth_cancel(
        &self,
        target: &super::ProviderTarget,
        flow_id: &str,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        let shared = self.shared.lock().expect("fake");
        let Some((_, start)) = shared.auth.clone() else {
            return Err(EngineError::Unsupported("auth_cancel".into()));
        };
        Ok(goat2_contracts::ProviderAuthState {
            instance_id: target.instance_id.clone(),
            phase: goat2_contracts::ProviderAuthPhase::Cancelled,
            flow_id: Some(flow_id.to_owned()),
            authorization_url: None,
            ..start
        })
    }

    /// Records only the field names of a credentials answer (never the values) and answers the
    /// flow as verifying.
    async fn auth_respond(
        &self,
        target: &super::ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        let mut shared = self.shared.lock().expect("fake");
        let Some((_, start)) = shared.auth.clone() else {
            return Err(EngineError::Unsupported("auth_respond".into()));
        };
        let goat2_contracts::ProviderAuthResponse::Credentials { values } = response else {
            return Err(EngineError::Unsupported("auth_respond".into()));
        };
        shared.auth_responses.push((
            flow_id.to_owned(),
            interaction_id.to_owned(),
            values.into_keys().collect(),
        ));
        let (flow_id, phase) = shared.auth_respond_answer.clone().unwrap_or((
            Some(flow_id.to_owned()),
            goat2_contracts::ProviderAuthPhase::Verifying,
        ));
        Ok(goat2_contracts::ProviderAuthState {
            instance_id: target.instance_id.clone(),
            phase,
            flow_id,
            authorization_url: None,
            ..start
        })
    }

    async fn install_start(
        &self,
        _launch: Option<&super::LaunchSpec>,
        updates: mpsc::UnboundedSender<goat2_contracts::ProviderInstallState>,
    ) -> Result<goat2_contracts::ProviderInstallState, EngineError> {
        let mut shared = self.shared.lock().expect("fake");
        let Some(start) = shared.install.clone() else {
            return Err(EngineError::Unsupported("install_start".into()));
        };
        shared.install_updates = Some(updates);
        Ok(start)
    }

    /// Records only the flow a pasted sign-in address finished and answers it as verifying.
    async fn auth_complete(
        &self,
        target: &super::ProviderTarget,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        let _ = callback_url;
        let mut shared = self.shared.lock().expect("fake");
        let Some((_, start)) = shared.auth.clone() else {
            return Err(EngineError::Unsupported("auth_complete".into()));
        };
        shared.auth_completions.push(flow_id.to_owned());
        Ok(goat2_contracts::ProviderAuthState {
            instance_id: target.instance_id.clone(),
            phase: goat2_contracts::ProviderAuthPhase::Verifying,
            flow_id: Some(flow_id.to_owned()),
            authorization_url: None,
            ..start
        })
    }

    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.start_gated(spec, None).await
    }

    fn send_gate_support(&self) -> bool {
        true
    }

    /// Like a real driver: the gate is passed right before the session's instructions are
    /// "written" (recorded), after the start holds; a refusal records nothing.
    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        let now = self.starting.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_starting.fetch_max(now, Ordering::SeqCst);
        loop {
            let released = self.start_gate.notified();
            if !self.shared.lock().expect("fake").hold_starts {
                break;
            }
            released.await;
        }
        let script = self.shared.lock().expect("fake").script.clone();
        if script.start_ms > 0 {
            tokio::time::sleep(Duration::from_millis(script.start_ms)).await;
        }
        self.starting.fetch_sub(1, Ordering::SeqCst);
        if let Some(reason) = script.fail_start {
            return Err(EngineError::StartFailed(reason));
        }
        let session_gate = gate.clone();
        let _permit = match gate {
            Some(gate) => match gate.acquire().await {
                Ok(permit) => Some(permit),
                Err(_) => {
                    self.shared.lock().expect("fake").refused_sends += 1;
                    return Err(EngineError::NotAllowed(
                        SEND_REFUSED_MEMORY_WITHDRAWN.into(),
                    ));
                }
            },
            None => None,
        };
        let (tx, rx) = mpsc::unbounded_channel();
        let engine_id = spec
            .resume
            .as_ref()
            .map(|r| r.id.clone())
            .unwrap_or_else(|| new_id("fakethread"));
        {
            let mut shared = self.shared.lock().expect("fake");
            shared.start_targets.push(spec.instance.clone());
            shared.start_instructions.push(spec.instructions.clone());
            shared.start_skills.push(spec.skills.clone());
            shared
                .start_external_mcp_servers
                .push(spec.external_mcp_servers.clone());
            shared.start_cwds.push((
                spec.thread_id.clone(),
                spec.engine.cwd.clone(),
                spec.resume.as_ref().map(|r| r.id.clone()),
            ));
            shared.calls.push(FakeCall::Start {
                thread_id: spec.thread_id.clone(),
                resume: spec.resume.as_ref().map(|r| r.id.clone()),
                process_generation: spec.process_generation,
                mcp_token: spec.mcp.bearer_token.clone(),
            });
            shared.senders.insert(spec.thread_id.clone(), tx.clone());
            shared.program_status.remove(&spec.thread_id);
            shared.exited_sessions.remove(&spec.thread_id);
            shared.running_program.remove(&spec.thread_id);
        }
        Ok(EngineHandle {
            session: Box::new(FakeSession {
                thread_id: spec.thread_id,
                engine: self.clone(),
                tx,
                session_gate,
                empty_interrupts: Arc::new(AtomicUsize::new(0)),
            }),
            events: rx,
            engine_ref: EngineRef {
                driver: self
                    .shared
                    .lock()
                    .expect("fake")
                    .driver
                    .clone()
                    .unwrap_or(EngineDriver::Codex),
                id: engine_id,
            },
        })
    }
}

fn ids(inputs: &[EngineInput]) -> Vec<String> {
    inputs.iter().map(|i| i.input_id.to_string()).collect()
}

#[async_trait]
impl EngineSession for FakeSession {
    fn live_capabilities(&self) -> Option<goat2_contracts::ProviderCapabilities> {
        self.engine
            .shared
            .lock()
            .expect("fake")
            .live_capabilities
            .clone()
    }
    async fn native_skill_snapshot(
        &self,
    ) -> Result<Option<std::sync::Arc<goat2_engine_api::NativeSkillSnapshot>>, EngineError> {
        if self.engine.shared.lock().expect("fake").stall_native_skills {
            std::future::pending::<()>().await;
        }
        Ok(None)
    }
    fn goal_recorded(&self, goal: Option<goat2_contracts::ProviderGoal>, recorded: bool) {
        self.engine
            .shared
            .lock()
            .expect("fake")
            .calls
            .push(FakeCall::GoalRecorded {
                thread_id: self.thread_id.clone(),
                goal,
                recorded,
            });
    }
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.start_turn_gated(inputs, settings, None).await
    }

    fn send_gate_support(&self) -> bool {
        true
    }

    /// Like a real driver: the gate is passed after the start holds, right before the turn is
    /// "written" (recorded); a refusal records nothing.
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let (hold, empty_interrupts_seen, empty_interrupt_notify) = {
            let mut shared = self.engine.shared.lock().expect("fake");
            // An opened (released or dropped) hold holds nothing and counts nothing.
            let hold = shared
                .all_turn_start_hold
                .clone()
                .filter(|hold| !*hold.borrow() && hold.has_changed().is_ok());
            if hold.is_some() {
                shared.turn_starts_held_by_all += 1;
            }
            let seen = self.empty_interrupts.load(Ordering::SeqCst);
            (hold, seen, shared.empty_interrupt_notify.clone())
        };
        if hold.is_some() {
            // Counted down also when this start is dropped while it waits.
            let _held = HeldTurnStart(self.engine.shared.clone());
            let release = wait_for_release(hold);
            tokio::pin!(release);
            loop {
                let interrupted = empty_interrupt_notify.notified();
                tokio::pin!(interrupted);
                interrupted.as_mut().enable();
                let cancelled = {
                    let mut shared = self.engine.shared.lock().expect("fake");
                    let cancelled = shared.empty_interrupt_cancels_start
                        && self.empty_interrupts.load(Ordering::SeqCst) != empty_interrupts_seen;
                    if cancelled {
                        shared.starts_cancelled_by_empty_interrupts += 1;
                    }
                    cancelled
                };
                if cancelled {
                    return TurnStartResult::Declined {
                        reason: "GOAT stopped this before it was sent to Codex".into(),
                    };
                }
                tokio::select! {
                    () = &mut release => break,
                    () = &mut interrupted => {}
                }
            }
        }
        let gate = match gate {
            Some(gate) => {
                let mut shared = self.engine.shared.lock().expect("fake");
                if shared.refuse_gated_turns > 0 {
                    shared.refuse_gated_turns -= 1;
                    shared.refused_sends += 1;
                    return TurnStartResult::Declined {
                        reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
                    };
                }
                Some(gate)
            }
            None => {
                let (hold, use_session_gate) = {
                    let mut shared = self.engine.shared.lock().expect("fake");
                    let hold = shared
                        .ungated_turn_hold
                        .clone()
                        .filter(|hold| !*hold.borrow() && hold.has_changed().is_ok());
                    if hold.is_some() {
                        shared.ungated_turns_held += 1;
                    }
                    (hold, shared.ungated_turns_use_session_gate)
                };
                if hold.is_some() {
                    let _held = HeldUngatedTurn(self.engine.shared.clone());
                    wait_for_release(hold).await;
                }
                use_session_gate
                    .then(|| self.session_gate.clone())
                    .flatten()
            }
        };
        let _permit = match gate {
            Some(gate) => match gate.acquire().await {
                Ok(permit) => Some(permit),
                Err(_) => {
                    self.engine.shared.lock().expect("fake").refused_sends += 1;
                    return TurnStartResult::Declined {
                        reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
                    };
                }
            },
            None => None,
        };
        let (result, script, started) = {
            let mut shared = self.engine.shared.lock().expect("fake");
            if shared.exited_sessions.contains(&self.thread_id) {
                return TurnStartResult::Declined {
                    reason: "the agent process has ended".into(),
                };
            }
            shared.turn_attempts.push((
                self.thread_id.clone(),
                inputs.iter().map(|input| input.text.clone()).collect(),
            ));
            for input in &inputs {
                shared
                    .input_kinds
                    .push((self.thread_id.clone(), input.kind.clone()));
                shared
                    .input_attachments
                    .push((self.thread_id.clone(), input.attachments.clone()));
            }
            let result = shared
                .turn_results
                .get_mut(&self.thread_id)
                .and_then(VecDeque::pop_front)
                .or_else(|| shared.next_turn_results.pop_front())
                .unwrap_or_else(|| TurnStartResult::Accepted {
                    turn_id: new_id("turn"),
                });
            let mut started = None;
            if let TurnStartResult::Accepted { turn_id } = &result {
                shared
                    .turn_inputs
                    .entry(self.thread_id.clone())
                    .or_default()
                    .push(inputs.clone());
                shared.calls.push(FakeCall::Turn {
                    thread_id: self.thread_id.clone(),
                    turn_id: turn_id.clone(),
                    input_ids: ids(&inputs),
                    texts: inputs.iter().map(|input| input.text.clone()).collect(),
                    model: settings.model_selection.model.clone(),
                });
                shared
                    .active_turn
                    .insert(self.thread_id.clone(), turn_id.clone());
                // Like Codex: the recorded turn is running, so its TurnStarted comes before any
                // of its items (and possibly before this answer reaches the host).
                if let Some(run_id) = &settings.run_id {
                    started = Some(EngineEvent::TurnStarted {
                        run_id: run_id.clone(),
                        turn: EngineTurnRef {
                            driver: shared.driver.clone().unwrap_or(EngineDriver::Codex),
                            id: turn_id.clone(),
                        },
                    });
                }
                let text = inputs
                    .iter()
                    .map(|i| i.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                shared
                    .turn_texts
                    .entry(self.thread_id.clone())
                    .or_default()
                    .push(text);
            }
            let script = shared.script.clone();
            let started =
                started.filter(|_| script.reports_turn_started && !script.skip_turn_started);
            // Held TurnStarted: kept with this session's sender (under the same lock that
            // recorded the turn) until FakeEngine::hold_turn_started releases it.
            let started = match (started, shared.held_turn_started.get_mut(&self.thread_id)) {
                (Some(event), Some(held)) => {
                    held.push((self.tx.clone(), event));
                    None
                }
                (started, _) => started,
            };
            (result, script, started)
        };
        if let Some(event) = started {
            if script.turn_started_ms == 0 {
                let _ = self.tx.send(event);
            } else {
                let tx = self.tx.clone();
                let delay = Duration::from_millis(script.turn_started_ms);
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = tx.send(event);
                });
            }
        }
        self.wait_turn_start_hold().await;
        if script.turn_start_ms > 0 {
            tokio::time::sleep(Duration::from_millis(script.turn_start_ms)).await;
        }
        if let (TurnStartResult::Accepted { turn_id }, true) = (&result, script.auto_finish) {
            let text = inputs
                .iter()
                .map(|i| i.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let events = reply_events(&self.thread_id, turn_id, &format!("fake reply: {text}"));
            let (tx, turn_id, engine, thread_id) = (
                self.tx.clone(),
                turn_id.clone(),
                self.engine.clone(),
                self.thread_id.clone(),
            );
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(script.turn_ms)).await;
                if engine.active_turn(&thread_id).as_deref() != Some(turn_id.as_str()) {
                    return;
                }
                for event in events {
                    let _ = tx.send(event);
                }
                engine
                    .shared
                    .lock()
                    .expect("fake")
                    .active_turn
                    .remove(&thread_id);
                let _ = tx.send(EngineEvent::TurnFinished {
                    turn_id,
                    outcome: TurnOutcome::Done,
                });
            });
        }
        result
    }

    /// Like a real driver: the gate is passed right before the continuation is written.
    async fn start_continuation_gated(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let _permit = match gate {
            Some(gate) => match gate.acquire().await {
                Ok(permit) => Some(permit),
                Err(_) => {
                    self.engine.shared.lock().expect("fake").refused_sends += 1;
                    return TurnStartResult::Declined {
                        reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
                    };
                }
            },
            None => None,
        };
        self.start_continuation(key, inputs, settings).await
    }

    async fn start_continuation(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        _settings: &TurnSettings,
    ) -> TurnStartResult {
        self.wait_turn_start_hold().await;
        let delay = self.engine.shared.lock().expect("fake").continuation_delay;
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let mut shared = self.engine.shared.lock().expect("fake");
        let result = if shared.decline_continuations {
            TurnStartResult::Declined {
                reason: "continuation no longer available".into(),
            }
        } else if shared.unknown_continuations {
            TurnStartResult::Unknown {
                reason: "no answer".into(),
            }
        } else {
            TurnStartResult::Accepted {
                turn_id: new_id("turn"),
            }
        };
        let turn_id = match &result {
            TurnStartResult::Accepted { turn_id } => {
                shared
                    .active_turn
                    .insert(self.thread_id.clone(), turn_id.clone());
                Some(turn_id.clone())
            }
            _ => None,
        };
        shared.calls.push(FakeCall::Continuation {
            thread_id: self.thread_id.clone(),
            key: key.to_owned(),
            turn_id,
            input_ids: ids(&inputs),
        });
        result
    }

    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        let (result, hold) = {
            let mut shared = self.engine.shared.lock().expect("fake");
            shared
                .steer_inputs
                .entry(self.thread_id.clone())
                .or_default()
                .push(inputs.clone());
            for input in &inputs {
                shared
                    .input_kinds
                    .push((self.thread_id.clone(), input.kind.clone()));
                shared
                    .input_attachments
                    .push((self.thread_id.clone(), input.attachments.clone()));
            }
            let result = shared
                .steer_results
                .get_mut(&self.thread_id)
                .and_then(VecDeque::pop_front)
                .unwrap_or(SteerResult::Accepted);
            shared.calls.push(FakeCall::Steer {
                thread_id: self.thread_id.clone(),
                turn_id: turn_id.to_owned(),
                input_ids: ids(&inputs),
                texts: inputs.into_iter().map(|input| input.text).collect(),
            });
            (result, shared.steer_hold.clone())
        };
        wait_for_release(hold).await;
        result
    }

    async fn read_item(
        &self,
        locator: &goat2_contracts::EngineItemLocator,
    ) -> Result<TurnItem, EngineError> {
        self.engine
            .shared
            .lock()
            .expect("fake")
            .read_items
            .get(&(
                locator.turn_id.clone(),
                locator.item_id.as_str().to_string(),
            ))
            .cloned()
            .ok_or_else(|| EngineError::Unsupported("read_item".into()))
    }

    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<goat2_engine_api::SubagentDetail>, EngineError> {
        Ok(self
            .engine
            .shared
            .lock()
            .expect("fake")
            .subagent_details
            .get(item_id)
            .cloned())
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        let hold = {
            let mut shared = self.engine.shared.lock().expect("fake");
            // An opened (released or dropped) hold holds nothing and counts nothing.
            let hold = shared
                .interrupt_call_hold
                .clone()
                .filter(|hold| !*hold.borrow() && hold.has_changed().is_ok());
            if hold.is_some() {
                shared.interrupt_calls_held += 1;
            }
            hold
        };
        if hold.is_some() {
            // Counted down also when this call is dropped while it waits.
            let _held = HeldInterruptCall(self.engine.shared.clone());
            wait_for_release(hold).await;
        }
        let was_active = {
            let mut shared = self.engine.shared.lock().expect("fake");
            shared.calls.push(FakeCall::Interrupt {
                thread_id: self.thread_id.clone(),
                turn_id: turn_id.to_owned(),
            });
            if turn_id.is_empty() {
                self.empty_interrupts.fetch_add(1, Ordering::SeqCst);
                shared.empty_interrupt_notify.notify_waiters();
            }
            let active =
                shared.active_turn.get(&self.thread_id).map(String::as_str) == Some(turn_id);
            if active && shared.hold_interrupts {
                shared
                    .held_interrupts
                    .push((self.thread_id.clone(), turn_id.to_owned()));
                return Ok(());
            }
            if active {
                shared.active_turn.remove(&self.thread_id);
            }
            active
        };
        if was_active {
            let _ = self.tx.send(EngineEvent::TurnFinished {
                turn_id: turn_id.to_owned(),
                outcome: TurnOutcome::Interrupted,
            });
        }
        Ok(())
    }

    async fn stop_held_turn(
        &self,
        native_turn_id: &str,
    ) -> Result<goat2_contracts::StopHeldTurnOutcome, EngineError> {
        let mut shared = self.engine.shared.lock().expect("fake");
        shared.calls.push(FakeCall::StopHeldTurn {
            thread_id: self.thread_id.clone(),
            native_turn_id: native_turn_id.to_owned(),
        });
        Ok(goat2_contracts::StopHeldTurnOutcome::Stopping)
    }

    async fn goal_control(
        &self,
        action: goat2_contracts::GoalControlAction,
        run_id: Option<goat2_contracts::RunId>,
    ) -> Result<goat2_engine_api::EngineGoalControlResult, EngineError> {
        use goat2_contracts::{GoalControlAction, ProviderGoal, ProviderGoalStatus};
        let (goal, cleared, resumed_turn_id) = {
            let mut shared = self.engine.shared.lock().expect("fake");
            shared.calls.push(FakeCall::GoalControl {
                thread_id: self.thread_id.clone(),
                action,
                run_id: run_id.clone(),
            });
            match action {
                GoalControlAction::Resume => {
                    let turn_id = format!("fake-goal-turn-{}", shared.calls.len());
                    shared
                        .active_turn
                        .insert(self.thread_id.clone(), turn_id.clone());
                    let goal = ProviderGoal {
                        objective: "fake goal".into(),
                        status: ProviderGoalStatus::Active,
                        tokens_used: None,
                        token_budget: None,
                        time_used_seconds: None,
                        checks: None,
                        last_check: None,
                    };
                    (Some(goal), false, Some(turn_id))
                }
                GoalControlAction::Pause => {
                    let goal = ProviderGoal {
                        objective: "fake goal".into(),
                        status: ProviderGoalStatus::Paused,
                        tokens_used: None,
                        token_budget: None,
                        time_used_seconds: None,
                        checks: None,
                        last_check: None,
                    };
                    (Some(goal), false, None)
                }
                GoalControlAction::Clear => (None, true, None),
            }
        };
        let _ = self
            .tx
            .send(EngineEvent::GoalUpdated { goal: goal.clone() });
        if let (Some(run_id), Some(turn_id)) = (run_id, resumed_turn_id.clone()) {
            let _ = self.tx.send(EngineEvent::TurnStarted {
                run_id,
                turn: goat2_contracts::EngineTurnRef {
                    driver: goat2_contracts::EngineDriver::Codex,
                    id: turn_id,
                },
            });
        }
        Ok(goat2_engine_api::EngineGoalControlResult {
            goal,
            cleared,
            resumed_turn_id,
        })
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        let fail = {
            let mut shared = self.engine.shared.lock().expect("fake");
            shared.calls.push(FakeCall::Answer {
                thread_id: self.thread_id.clone(),
                key: key.to_owned(),
                outcome: answer.outcome,
            });
            shared.fail_answers
        };
        if fail {
            return Err(EngineError::Transport(format!("no pending request {key}")));
        }
        let _ = self.tx.send(EngineEvent::RequestClosed {
            key: key.to_owned(),
        });
        Ok(())
    }

    fn reports_turn_started(&self) -> bool {
        // Like Codex by default: an accepted turn with a run id sends TurnStarted (FakeScript
        // can delay or skip it, or play an engine without it).
        self.engine
            .shared
            .lock()
            .expect("fake")
            .script
            .reports_turn_started
    }

    fn process_group_id(&self) -> Option<i32> {
        self.engine
            .shared
            .lock()
            .expect("fake")
            .pgids
            .get(&self.thread_id)
            .copied()
    }

    fn group_rss_bytes(&self) -> Option<u64> {
        self.engine
            .shared
            .lock()
            .expect("fake")
            .rss
            .get(&self.thread_id)
            .copied()
    }

    fn running_program(&self) -> Option<RunningProgram> {
        self.engine
            .shared
            .lock()
            .expect("fake")
            .running_program
            .get(&self.thread_id)
            .cloned()
    }

    fn program_status(&self) -> ProgramStatus {
        self.engine
            .shared
            .lock()
            .expect("fake")
            .program_status
            .get(&self.thread_id)
            .copied()
            .unwrap_or(ProgramStatus::Unknown)
    }

    fn is_exited(&self) -> bool {
        self.engine
            .shared
            .lock()
            .expect("fake")
            .exited_sessions
            .contains(&self.thread_id)
    }

    fn is_resumable(&self) -> bool {
        let mut shared = self.engine.shared.lock().expect("fake");
        *shared
            .resumable_queries
            .entry(self.thread_id.clone())
            .or_default() += 1;
        !shared.not_resumable.contains(&self.thread_id)
    }

    fn has_pending_background_work(&self) -> bool {
        let shared = self.engine.shared.lock().expect("fake");
        shared.background_work.contains(&self.thread_id)
    }

    /// P0-01.8: recorded at once; then waits in [FakeEngine::hold_withdrawals] when set and answers
    /// an error for a thread in [FakeEngine::fail_withdrawals].
    async fn withdraw_memory(
        &self,
        replacement: Option<crate::engine::Instructions>,
    ) -> Result<(), EngineError> {
        let (hold, mark) = {
            let mut shared = self.engine.shared.lock().expect("fake");
            shared
                .withdrawals
                .push((self.thread_id.clone(), replacement));
            let arrived = shared.calls.len();
            shared.withdrawal_marks.push(WithdrawalMark {
                thread_id: self.thread_id.clone(),
                arrived,
                answered: None,
                given_up: None,
            });
            let mark = shared.withdrawal_marks.len() - 1;
            let hold = shared
                .withdraw_holds
                .get(&self.thread_id)
                .cloned()
                .filter(|hold| !*hold.borrow() && hold.has_changed().is_ok());
            if hold.is_some() {
                *shared
                    .withdrawals_waiting
                    .entry(self.thread_id.clone())
                    .or_default() += 1;
            }
            (hold, mark)
        };
        if hold.is_some() {
            // Counted down when the wait ends, also when the caller gives up (its bound).
            let _waiting = HeldWithdrawal(self.engine.shared.clone(), self.thread_id.clone());
            // Records when the caller gave up, if it drops this call while it waits.
            let mut given_up = GivenUpWithdrawal(Some((self.engine.shared.clone(), mark)));
            wait_for_release(hold).await;
            given_up.0 = None;
        }
        let mut shared = self.engine.shared.lock().expect("fake");
        shared.withdrawal_marks[mark].answered = Some(shared.calls.len());
        if shared.failing_withdrawals.contains(&self.thread_id) {
            return Err(EngineError::Transport("fake withdrawal failure".into()));
        }
        Ok(())
    }

    async fn shutdown(&self) {
        let (hangs, child) = {
            let mut shared = self.engine.shared.lock().expect("fake");
            shared.calls.push(FakeCall::Shutdown {
                thread_id: self.thread_id.clone(),
            });
            shared.senders.remove(&self.thread_id);
            shared.active_turn.remove(&self.thread_id);
            (
                shared.hang_shutdown.contains(&self.thread_id),
                shared.shutdown_children.remove(&self.thread_id),
            )
        };
        if let Some(mut child) = child {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        if hangs {
            {
                let mut shared = self.engine.shared.lock().expect("fake");
                *shared
                    .hanging_shutdowns
                    .entry(self.thread_id.clone())
                    .or_default() += 1;
                shared.abandoned_shutdown_notify.notify_waiters();
            }
            // Counted as abandoned when the caller drops this shutdown while it hangs.
            struct Abandoned(Arc<Mutex<Shared>>, ThreadId);
            impl Drop for Abandoned {
                fn drop(&mut self) {
                    if let Ok(mut shared) = self.0.lock() {
                        *shared
                            .abandoned_shutdowns
                            .entry(self.1.clone())
                            .or_default() += 1;
                        shared.abandoned_shutdown_notify.notify_waiters();
                    }
                }
            }
            let _abandoned = Abandoned(self.engine.shared.clone(), self.thread_id.clone());
            std::future::pending::<()>().await;
        }
    }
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
