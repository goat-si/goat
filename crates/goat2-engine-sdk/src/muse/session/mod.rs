//! One native Muse thread session: the `muse serve` child, its MSP client, the state machine ported from
//! engine-helper muse/index.ts `MuseSession`, and the helper-protocol events it writes. Those events go
//! through the same [Translator](crate::translator::Translator) the engine helper's output goes
//! through, so TurnItem host fields, redaction, delta holdback, UsageLimited and Exited are the helper
//! path's own.

mod agents;
mod compact;
mod detail;
mod goal;
mod goal_command;
mod mode;
mod notify;
mod relay;
mod requests;
mod scrub;
mod skills;
mod start;
mod state;
mod stream;
mod tasks;
mod turns;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    EngineDriver, EngineItemLocator, EngineTurnRef, GoalControlAction, ProviderInstanceId, RunId,
    ThreadId, TurnItem,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineGoalControlResult, EngineInput, EngineSession, Instructions,
    ProgramStatus, RequestAnswer, RunningProgram, SendGate, SteerResult, SubagentDetail,
    TurnSettings, TurnStartResult,
};
use serde_json::{Map, Value, json};
use tokio::sync::{Notify, mpsc, watch};

use super::launch::close_parts;
use super::program::RunningCli;
use super::wire::{CommandOptions, MspClient, MspError, MspInbound};
use crate::attachments::AttachmentResolver;
use crate::jsonl::Inbound;
use crate::process::{ChildProcess, group_rss_bytes_of};
use crate::workspace_trust::WorkspaceTrust;
use mode::ModeError;
use relay::Relay;
use scrub::Scrubber;
use state::State;
use stream::DeltaStage;

pub(in crate::muse) use start::environment_secrets;
pub(crate) use start::start_session;

/// index.ts `command`: every session command is bounded at 30 s.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// The exit reason the translator reports after a stop (the helper's own output ending).
const OUTPUT_ENDED: &str = "engine closed its output";

/// How long a forced stop waits for the kill it asked for (TERM, 300 ms, KILL, reap).
const FORCE_SHUTDOWN_CAP: Duration = Duration::from_secs(2);

/// What the session needs from its start parameters.
struct Config {
    thread_id: ThreadId,
    /// `params.instanceId?.trim() || modelSelection.instanceId` (account-wide usage).
    usage_instance_id: String,
    /// `modelSelection.instanceId`.
    model_instance_id: String,
    /// Launched without the sandbox. Fixed for the life of the process.
    full_access: bool,
    /// The thread's folder, then its additional ones.
    workspace_roots: Vec<String>,
    /// Where `session/setModel` routes.
    provider_id: String,
    resumed: bool,
    provider_instance_id: ProviderInstanceId,
    /// The host's own generation of the catalog, handed back with every report.
    provider_catalog_epoch: u64,
    workspace_trust: Option<WorkspaceTrust>,
}

struct Inner {
    client: MspClient,
    engine_ref: String,
    config: Config,
    state: Mutex<State>,
    events: mpsc::UnboundedSender<Inbound>,
    /// The helper's streaming stage (Bearer hold-back) in front of the translator.
    stream: Mutex<DeltaStage>,
    /// The current start's write cancel (session/state.rs start_stopped): an unnamed interrupt abandons a
    /// `turn/start` not yet written, synchronously with the writer.
    start_cancel: Mutex<Arc<crate::jsonl::WriteCancel>>,
    /// The helper's event redaction (redact.ts redactEvent) on everything the stage lets out.
    scrubber: Scrubber,
    /// The events the translator has no record for.
    relay: Arc<Relay>,
    /// `state.closed`, readable without the state lock.
    exited: AtomicBool,
    /// Turns true when a stop may no longer wait for Muse to drain.
    forced: watch::Sender<bool>,
    /// Turns true once the process is gone.
    stopped: watch::Sender<bool>,
    cli: RunningCli,
    /// One mode or model change at a time.
    config_lock: tokio::sync::Mutex<()>,
    /// A subagent item changed ([detail::read_subagent_detail] waits for its result).
    item_changed: Notify,
    process: tokio::sync::Mutex<Option<ChildProcess>>,
    pgid: u32,
    /// P0-01.8: the start's gate; `turn/start` (it carries the preamble) and `turn/steer` go through it.
    gate: Option<Arc<dyn SendGate>>,
    attachments: Option<AttachmentResolver>,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn now() -> String {
        goat2_engine_api::time::now_rfc3339()
    }

    /// One helper-protocol event, in order, to the translator.
    fn emit(&self, event: Value) {
        let out = self.stage().apply(event);
        self.send_all(out);
    }

    fn stage(&self) -> MutexGuard<'_, DeltaStage> {
        self.stream
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn send_all(&self, events: Vec<Value>) {
        for event in events {
            let event = self.scrubber.scrub_event(event);
            if let Some(live) = self.relay.live_event(&event) {
                self.relay.push(&self.events, live);
                continue;
            }
            let _ = self.events.send(Inbound::Record(json!({ "event": event })));
        }
    }

    /// Muse admitted the turn GOAT started for `run_id`.
    fn turn_started(&self, run_id: Option<RunId>, turn_id: &str) {
        let Some(run_id) = run_id else { return };
        let turn = EngineTurnRef {
            driver: EngineDriver::Muse,
            id: turn_id.to_string(),
        };
        self.relay
            .push(&self.events, EngineEvent::TurnStarted { run_id, turn });
    }

    fn mark_closed(&self, state: &mut State) {
        state.closed = true;
        self.exited.store(true, Ordering::Release);
    }

    /// The item stopped streaming (redact.ts `flushItem`).
    fn flush_item(&self, item_key: &str) {
        let out = self.stage().flush_item(item_key);
        self.send_all(out);
    }

    /// index.ts `command`: a session command (`sessionId` added), 30 s, one attempt except `turn/start`
    /// (three, the SDK default); a deadline hit fails the session.
    async fn command(
        self: &Arc<Self>,
        method: &str,
        params: Map<String, Value>,
        command_id: Option<String>,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<Value, MspError> {
        self.command_until(method, params, command_id, gate, None)
            .await
    }

    /// [Self::command] that gives up while nothing was written once `cancel` turns true
    /// ([MspError::Cancelled], which does not fail the session).
    async fn command_until(
        self: &Arc<Self>,
        method: &str,
        params: Map<String, Value>,
        command_id: Option<String>,
        gate: Option<Arc<dyn SendGate>>,
        cancel: Option<Arc<crate::jsonl::WriteCancel>>,
    ) -> Result<Value, MspError> {
        let mut body = Map::new();
        body.insert("sessionId".into(), json!(self.engine_ref));
        body.extend(params);
        let options = CommandOptions {
            command_id,
            max_attempts: if method == "turn/start" { 3 } else { 1 },
            timeout: COMMAND_TIMEOUT,
            gate,
            cancel,
        };
        let ungated = options.gate.is_none();
        let answer = self.client.command(method, body, options).await;
        // A deadline hit fails the session; for an ungated command, "not sent" means the host stopped
        // reading its input before the deadline (a real memory gate's wait is the turn's own decline).
        if matches!(answer, Err(MspError::Timeout))
            || (ungated && matches!(answer, Err(MspError::NotSent(_))))
        {
            self.fail("Muse request timed out");
        }
        answer
    }

    /// index.ts `fail` (taking the state lock).
    fn fail(self: &Arc<Self>, reason: &str) {
        let mut state = self.lock();
        self.fail_locked(&mut state, reason);
    }

    /// index.ts `fail`: the session is gone. Pending requests close, an admitted turn fails, the host
    /// hears `exited`, and the child is stopped.
    fn fail_locked(self: &Arc<Self>, state: &mut State, reason: &str) {
        if state.closed {
            return;
        }
        self.end_session(state, json!({ "type": "failed", "reason": reason }));
        self.emit(json!({ "type": "exited", "reason": reason }));
        let inner = Arc::clone(self);
        tokio::spawn(async move { inner.close_native().await });
    }

    /// Everything open ends: the held wake, the shown requests, agents and the admitted turn.
    fn end_session(&self, state: &mut State, outcome: Value) {
        self.mark_closed(state);
        self.withdraw_wake(state);
        let turn = state.active.take();
        if let Some(turn) = &turn {
            turn.finish();
        }
        self.close_all_pending(state);
        self.cancel_outliving(state);
        if let Some(turn) = turn.filter(|turn| turn.admitted) {
            self.emit(json!({ "type": "turn_finished", "turnId": turn.id, "outcome": outcome }));
        }
    }

    fn close_all_pending(&self, state: &mut State) {
        for (key, _) in std::mem::take(&mut state.pending) {
            state.forget_shown(&key);
            self.emit(json!({ "type": "request_closed", "key": key }));
        }
    }

    fn withdraw_wake(&self, state: &mut State) {
        if let Some(wake) = state.wake.take() {
            self.emit(json!({ "type": "continuation_withdrawn", "key": wake.offer }));
        }
    }

    /// Stop the child (once) and end the translator's input.
    async fn close_native(&self) {
        let process = self.process.lock().await.take();
        if let Some(process) = process {
            close_parts(&self.client, process, self.forced.subscribe()).await;
            self.stopped.send_replace(true);
        }
        let _ = self.events.send(Inbound::Closed(OUTPUT_ENDED.to_string()));
    }

    /// Reads `muse serve` until it ends.
    async fn pump(self: Arc<Self>, mut inbound: mpsc::UnboundedReceiver<MspInbound>) {
        while let Some(message) = inbound.recv().await {
            match message {
                MspInbound::Notification { method, params } => {
                    let mut state = self.lock();
                    self.notify(&mut state, &method, params);
                }
                // Answered with a receipt by the wire; the decision follows the notification.
                MspInbound::ServerRequest { .. } => {}
                MspInbound::ProtocolError(_) => self.fail("Muse protocol error"),
                MspInbound::Closed(_) => {
                    self.fail("Muse connection closed");
                    return;
                }
            }
        }
        self.fail("Muse connection closed");
    }
}

/// The [EngineSession] the native Muse factory hands the host.
pub(crate) struct MuseSession {
    inner: Arc<Inner>,
}

#[async_trait]
impl EngineSession for MuseSession {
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

    /// P0-01.8: `turn/start` carries the held preamble, so it goes out under the turn's gate, or else
    /// the session's (as the helper session does).
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let gate = gate.or_else(|| self.inner.gate.clone());
        turns::start_turn(&self.inner, inputs, settings, gate).await
    }

    async fn start_continuation(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        turns::start_continuation(&self.inner, key, &inputs, settings).await
    }

    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        turns::steer(&self.inner, turn_id, inputs).await
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        turns::interrupt(&self.inner, turn_id).await
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        requests::answer_request(&self.inner, key, answer).await
    }

    /// index.ts `withdrawMemory`: the next first prompt carries the replacement; nothing to call.
    async fn withdraw_memory(&self, replacement: Option<Instructions>) -> Result<(), EngineError> {
        let mut state = self.inner.lock();
        if !state.preamble_sent {
            state.preamble =
                start::compose_preamble(replacement.as_ref(), self.inner.config.resumed);
        }
        Ok(())
    }

    /// `session/setApprovalMode` and `session/setModel`. Entering or leaving full access changes a launch
    /// flag, so that needs another process.
    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        let inner = &self.inner;
        if self.is_exited() {
            return Err(EngineError::Unavailable("Muse host is closed".into()));
        }
        if settings.model_selection.instance_id.as_str() != inner.config.model_instance_id {
            return Err(EngineError::Unsupported(
                "the model belongs to another Muse instance".into(),
            ));
        }
        inner.lock().config_epoch += 1;
        let config = inner.config_lock.lock().await;
        let changed = async {
            match mode::sync_mode(inner, &settings.runtime_mode, &config).await {
                Ok(()) => {}
                Err(ModeError::NeedsNewProcess) => {
                    return Err(EngineError::Unsupported(turns::NEEDS_FRESH_HOST.into()));
                }
                Err(ModeError::Failed(_)) => {
                    return Err(EngineError::Transport(turns::MODE_NOT_CHANGED.into()));
                }
            }
            mode::sync_model(inner, &settings.model_selection, &config)
                .await
                .map_err(|_| EngineError::Transport("Muse did not change the model".into()))
        }
        .await;
        inner.lock().config_epoch += 1;
        changed
    }

    async fn stop_subagent(&self, target_id: &str) -> Result<(), EngineError> {
        self.inner.stop_agent(target_id).await
    }

    async fn goal_control(
        &self,
        action: GoalControlAction,
        _run_id: Option<RunId>,
    ) -> Result<EngineGoalControlResult, EngineError> {
        self.inner.goal_control(action, None).await
    }

    async fn read_item(&self, locator: &EngineItemLocator) -> Result<TurnItem, EngineError> {
        detail::read_item(&self.inner, locator).await
    }

    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<SubagentDetail>, EngineError> {
        detail::read_subagent_detail(&self.inner, item_id).await
    }

    fn reports_turn_started(&self) -> bool {
        true
    }

    fn running_program(&self) -> Option<RunningProgram> {
        let path = self.inner.cli.path()?.to_string_lossy();
        Some(RunningProgram {
            path: self.inner.relay.scrub_text(&path),
            version: self.inner.cli.version.clone(),
        })
    }

    /// Also stale once a turn asked to enter or leave full access: a new process gets the other sandbox flag.
    /// A stale session is restarted before its next turn, which would end its background work, so while any
    /// runs the answer is to keep the session.
    fn program_status(&self) -> ProgramStatus {
        let needs_new_process = {
            let state = self.inner.lock();
            if state.background.is_running() {
                return ProgramStatus::Unknown;
            }
            state.needs_new_process
        };
        if needs_new_process {
            return ProgramStatus::Stale;
        }
        self.inner.cli.status()
    }

    fn is_exited(&self) -> bool {
        self.inner.exited.load(Ordering::Acquire)
    }

    fn has_pending_background_work(&self) -> bool {
        self.inner.lock().has_pending_work()
    }

    fn group_rss_bytes(&self) -> Option<u64> {
        group_rss_bytes_of(self.inner.pgid).ok()
    }

    fn uses_os_group_rss(&self) -> bool {
        cfg!(unix)
    }

    fn process_group_id(&self) -> Option<i32> {
        i32::try_from(self.inner.pgid).ok()
    }

    /// A later start resumes this Muse session (`session/resume`).
    fn is_resumable(&self) -> bool {
        true
    }

    /// index.ts `shutdown`: close pending requests, end an admitted turn as interrupted, stop the host.
    async fn shutdown(&self) {
        {
            let mut state = self.inner.lock();
            if state.closed {
                return;
            }
            let outcome = json!({ "type": "interrupted" });
            self.inner.end_session(&mut state, outcome);
        }
        self.inner.close_native().await;
    }

    /// [Self::shutdown] without the drain, also for one already under way: TERM, KILL within 300 ms, reaped.
    async fn force_shutdown(&self, reason: &str) {
        {
            let mut state = self.inner.lock();
            if !state.closed {
                let outcome = json!({ "type": "interrupted" });
                self.inner.end_session(&mut state, outcome);
                self.inner
                    .emit(json!({ "type": "exited", "reason": reason }));
            }
        }
        self.inner.forced.send_replace(true);
        // On its own task: the kill goes on if the caller stops waiting.
        let inner = Arc::clone(&self.inner);
        tokio::spawn(async move { inner.close_native().await });
        let mut stopped = self.inner.stopped.subscribe();
        let _ = tokio::time::timeout(FORCE_SHUTDOWN_CAP, stopped.wait_for(|gone| *gone)).await;
    }
}
