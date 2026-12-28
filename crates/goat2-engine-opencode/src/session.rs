//! The [EngineSession] the host sees for one native OpenCode session: a [Backend] (either
//! generation) behind the same gating, steer bookkeeping, timeouts and error mapping the helper
//! driver applied (`crates/goat2-engine-sdk/src/helper/session.rs` `HelperSession`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::limits::{
    SUBAGENT_ACTIVITY_MAX_BYTES, SUBAGENT_ACTIVITY_MAX_STEPS, SUBAGENT_STEP_TEXT_MAX_UTF16,
    TOOL_OUTPUT_BLOB_MAX_BYTES, TOOL_OUTPUT_TRUNCATED_MARKER,
};
use goat2_contracts::{
    ChatAttachmentType, GoalControlAction, ProviderCapabilities, RunId, SubagentActivity,
    SubagentStep, ThreadId,
};
use goat2_engine_api::{
    EngineError, EngineGoalControlResult, EngineInput, EngineSession, Instructions, ProgramStatus,
    RequestAnswer, RunningProgram, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SendPermit,
    SteerResult, SubagentDetail, TurnSettings, TurnStartResult,
};
use goat2_engine_sdk::attachments::AttachmentResolver;

use crate::seam::{Backend, Input, Settings, Sink, utf16_prefix};
use crate::sink::EventSink;

/// The bound of one session call (the helper driver's `CALL_TIMEOUT`).
pub(crate) const CALL_TIMEOUT: Duration = Duration::from_secs(60);
/// The bound of a memory withdrawal (`WITHDRAW_MEMORY_TIMEOUT`; OpenCode 2 bounds its write at 10 s).
pub(crate) const WITHDRAW_MEMORY_TIMEOUT: Duration = Duration::from_secs(10);
/// The bound of a shutdown: the backend closes its server (the owned server's group stop has
/// its own 2 s grace), then the session reports its exit.
pub(crate) const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
/// The bound of a forced shutdown: a killed group is gone at once, and the host waits for this.
const FORCE_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
/// The exit reason after the host stopped the session.
pub(crate) const SHUTDOWN_REASON: &str = "OpenCode session shut down";

/// One native session.
pub(crate) struct NativeSession {
    backend: Arc<dyn Backend>,
    sink: Arc<EventSink>,
    thread_id: ThreadId,
    attachments: Option<AttachmentResolver>,
    /// P0-01.8: the gate the session was started with (its instructions carry GOAT memory). Both
    /// generations hand the instructions to the provider with turn starts (1.x as `system` with every
    /// prompt, 2.x in the session's instructions entry before every turn), so turn starts and
    /// steers the host passes no gate for go through this one.
    gate: Option<Arc<dyn SendGate>>,
    shut: AtomicBool,
}

impl std::fmt::Debug for NativeSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeSession")
            .field("thread_id", &self.thread_id)
            .field("engine_ref", &self.backend.engine_ref())
            .finish_non_exhaustive()
    }
}

/// Unknown runtime modes run as approval-required (helper driver `safe_runtime_mode`).
pub(crate) fn safe_runtime_mode(
    mode: &goat2_contracts::RuntimeMode,
) -> goat2_contracts::RuntimeMode {
    match mode {
        goat2_contracts::RuntimeMode::Unknown(_) => goat2_contracts::RuntimeMode::ApprovalRequired,
        mode => mode.clone(),
    }
}

pub(crate) fn settings(settings: &TurnSettings) -> Settings {
    Settings {
        model_selection: settings.model_selection.clone(),
        runtime_mode: safe_runtime_mode(&settings.runtime_mode),
        interaction_mode: settings.interaction_mode.clone(),
    }
}

/// The first attachment of a type GOAT does not know, as the refusal text.
fn unsupported_attachment(inputs: &[EngineInput]) -> Option<String> {
    inputs
        .iter()
        .flat_map(|input| &input.attachments)
        .find_map(|attachment| match &attachment.kind {
            ChatAttachmentType::Unknown(kind) => {
                Some(format!("Unsupported attachment type: {kind}"))
            }
            _ => None,
        })
}

/// The most tools and the longest name a transcript step may carry (goat2-contracts
/// `subagent_activity.rs`).
const STEP_MAX_TOOLS: usize = 16;
const NAME_MAX_UTF16: usize = 200;

/// `raw` as the one-line name the contract takes; None when nothing is left.
fn one_line(raw: &str) -> Option<String> {
    let spaced: String = raw
        .chars()
        .map(|c| match c {
            '\u{2028}' | '\u{2029}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let line = words.join(" ");
    let name = utf16_prefix(&line, NAME_MAX_UTF16).trim_end();
    (!name.is_empty()).then(|| name.to_owned())
}

/// `text` within the bytes a kept tool output may take, the marker included.
fn bounded_result(mut text: String) -> String {
    if text.len() > TOOL_OUTPUT_BLOB_MAX_BYTES {
        let end = TOOL_OUTPUT_BLOB_MAX_BYTES - TOOL_OUTPUT_TRUNCATED_MARKER.len();
        text.truncate(text.floor_char_boundary(end));
        text.push_str(TOOL_OUTPUT_TRUNCATED_MARKER);
    }
    text
}

/// A backend's raw transcript as the host may answer it: scrubbed, then cut to the contract's
/// limits, the newest steps kept. In this order a cut never leaves part of a secret readable.
fn bounded_detail(detail: SubagentDetail, scrub: &dyn Fn(&str) -> String) -> SubagentDetail {
    let name = |raw: &str| one_line(&scrub(raw));
    let SubagentActivity {
        steps: raw,
        mut truncated,
    } = detail.activity;
    let total = raw.len();
    // `{"steps":[],"truncated":false}`, then each step and its comma.
    let mut bytes = 32;
    let mut steps = Vec::new();
    for step in raw.into_iter().rev().take(SUBAGENT_ACTIVITY_MAX_STEPS) {
        let text = step.text.map(|text| {
            let text = scrub(&text);
            if text.encode_utf16().count() <= SUBAGENT_STEP_TEXT_MAX_UTF16 {
                return text;
            }
            truncated = true;
            let marker = TOOL_OUTPUT_TRUNCATED_MARKER.encode_utf16().count();
            let kept = utf16_prefix(&text, SUBAGENT_STEP_TEXT_MAX_UTF16 - marker);
            format!("{kept}{TOOL_OUTPUT_TRUNCATED_MARKER}")
        });
        let tools: Vec<String> = step
            .tools
            .iter()
            .flatten()
            .filter_map(|tool| name(tool))
            .take(STEP_MAX_TOOLS)
            .collect();
        let step = SubagentStep {
            text,
            tools: (!tools.is_empty()).then_some(tools),
            model: step.model.as_deref().and_then(name),
            ..step
        };
        // A step that does not serialize is over a limit this function does not know.
        let Ok(wire) = serde_json::to_vec(&step) else {
            continue;
        };
        if bytes + wire.len() + 1 > SUBAGENT_ACTIVITY_MAX_BYTES {
            break;
        }
        bytes += wire.len() + 1;
        steps.push(step);
    }
    truncated |= steps.len() < total;
    steps.reverse();
    SubagentDetail {
        activity: SubagentActivity { steps, truncated },
        result: detail.result.map(|result| bounded_result(scrub(&result))),
        model: detail.model.as_deref().and_then(name),
        duration_ms: detail.duration_ms,
    }
}

impl NativeSession {
    pub(crate) fn new(
        backend: Arc<dyn Backend>,
        sink: Arc<EventSink>,
        thread_id: ThreadId,
        attachments: Option<AttachmentResolver>,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Self {
        Self {
            backend,
            sink,
            thread_id,
            attachments,
            gate,
            shut: AtomicBool::new(false),
        }
    }

    /// Each input with its attachments' saved files (None when the host could not find one).
    fn inputs(&self, inputs: Vec<EngineInput>) -> Vec<Input> {
        inputs
            .into_iter()
            .map(|input| Input {
                attachments: input
                    .attachments
                    .iter()
                    .map(|attachment| {
                        let path = self
                            .attachments
                            .as_ref()
                            .and_then(|resolve| resolve(&self.thread_id, attachment));
                        (attachment.clone(), path)
                    })
                    .collect(),
                input_id: input.input_id,
                text: input.text,
            })
            .collect()
    }

    /// A permit of `gate`, or the reason the write may not go out (refused, or not granted in time).
    async fn permit(gate: Option<&Arc<dyn SendGate>>) -> Result<Option<SendPermit>, String> {
        let Some(gate) = gate else {
            return Ok(None);
        };
        match tokio::time::timeout(CALL_TIMEOUT, gate.acquire()).await {
            Ok(Ok(permit)) => Ok(Some(permit)),
            Ok(Err(goat2_engine_api::SendRefused)) => Err(SEND_REFUSED_MEMORY_WITHDRAWN.into()),
            Err(_) => Err("OpenCode turn was not sent: the send gate did not open in time".into()),
        }
    }

    fn scrub_error(&self, error: EngineError) -> EngineError {
        match error {
            EngineError::Unavailable(m) => EngineError::Unavailable(self.sink.scrub(&m)),
            EngineError::StartFailed(m) => EngineError::StartFailed(self.sink.scrub(&m)),
            EngineError::Transport(m) => EngineError::Transport(self.sink.scrub(&m)),
            EngineError::Unsupported(m) => EngineError::Unsupported(self.sink.scrub(&m)),
            EngineError::NotAllowed(m) => EngineError::NotAllowed(self.sink.scrub(&m)),
            EngineError::Refused { reason, message } => EngineError::Refused {
                reason,
                message: self.sink.scrub(&message),
            },
            EngineError::SchemaEnforcement { message } => EngineError::SchemaEnforcement {
                message: self.sink.scrub(&message),
            },
            other => other,
        }
    }

    fn scrub_start(&self, result: TurnStartResult) -> TurnStartResult {
        match result {
            TurnStartResult::Accepted { turn_id } => TurnStartResult::Accepted { turn_id },
            TurnStartResult::Declined { reason } => TurnStartResult::Declined {
                reason: self.sink.scrub(&reason),
            },
            TurnStartResult::RefusedUnowned { reason } => TurnStartResult::RefusedUnowned {
                reason: self.sink.scrub(&reason),
            },
            TurnStartResult::Unknown { reason } => TurnStartResult::Unknown {
                reason: self.sink.scrub(&reason),
            },
        }
    }

    /// A bounded call that answers `Transport` when it runs out of time.
    async fn bounded<T>(
        &self,
        bound: Duration,
        what: &str,
        call: impl std::future::Future<Output = Result<T, EngineError>>,
    ) -> Result<T, EngineError> {
        match tokio::time::timeout(bound, call).await {
            Ok(result) => result.map_err(|error| self.scrub_error(error)),
            Err(_) => Err(EngineError::Transport(format!(
                "OpenCode did not answer {what} in time"
            ))),
        }
    }
}

#[async_trait]
impl EngineSession for NativeSession {
    fn live_capabilities(&self) -> Option<ProviderCapabilities> {
        self.backend.live_capabilities()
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

    /// The turn start goes out under the turn's gate, or without one under the session's own. A
    /// refused (or not granted in time) permit declines the turn with nothing sent; the permit
    /// is held across the backend's start call.
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        if let Some(reason) = unsupported_attachment(&inputs) {
            return TurnStartResult::Declined { reason };
        }
        let gate = gate.or_else(|| self.gate.clone());
        let permit = match Self::permit(gate.as_ref()).await {
            Ok(permit) => permit,
            Err(reason) => return TurnStartResult::Declined { reason },
        };
        let inputs = self.inputs(inputs);
        let result = tokio::time::timeout(
            CALL_TIMEOUT,
            self.backend.start_turn(inputs, self::settings(settings)),
        )
        .await;
        drop(permit);
        match result {
            Ok(result) => self.scrub_start(result),
            Err(_) => TurnStartResult::Unknown {
                reason: "OpenCode did not answer the turn start in time".into(),
            },
        }
    }

    /// Continuations replay work the engine already holds: no instructions or input of it go to
    /// the provider, so no gate (helper driver `turn.continue`).
    async fn start_continuation(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        if let Some(reason) = unsupported_attachment(&inputs) {
            return TurnStartResult::Declined { reason };
        }
        let inputs = self.inputs(inputs);
        match tokio::time::timeout(
            CALL_TIMEOUT,
            self.backend
                .start_continuation(key, inputs, self::settings(settings)),
        )
        .await
        {
            Ok(result) => self.scrub_start(result),
            Err(_) => TurnStartResult::Unknown {
                reason: "OpenCode did not answer the continuation in time".into(),
            },
        }
    }

    /// Steers go out under the session's gate. With an inbox engine the steer is recorded before
    /// it is sent, so an exit right behind its answer reports it cancelled; a refused one is
    /// forgotten again.
    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        if let Some(reason) = unsupported_attachment(&inputs) {
            return SteerResult::Declined { reason };
        }
        let permit = match Self::permit(self.gate.as_ref()).await {
            Ok(permit) => permit,
            Err(reason) => return SteerResult::Declined { reason },
        };
        let ids = inputs.iter().map(|input| input.input_id.clone()).collect();
        let token = self.sink.record_steer(turn_id, ids);
        let inputs = self.inputs(inputs);
        let result = tokio::time::timeout(CALL_TIMEOUT, self.backend.steer(turn_id, inputs)).await;
        drop(permit);
        let result = match result {
            Ok(SteerResult::Accepted) => SteerResult::Accepted,
            Ok(SteerResult::Declined { reason }) => SteerResult::Declined {
                reason: self.sink.scrub(&reason),
            },
            Ok(SteerResult::RefusedUnowned { reason }) => SteerResult::RefusedUnowned {
                reason: self.sink.scrub(&reason),
            },
            Ok(SteerResult::Unknown { reason }) => SteerResult::Unknown {
                reason: self.sink.scrub(&reason),
            },
            Err(_) => SteerResult::Unknown {
                reason: "OpenCode did not answer the steer in time".into(),
            },
        };
        if matches!(
            result,
            SteerResult::Declined { .. } | SteerResult::RefusedUnowned { .. }
        ) && let Some(token) = token
        {
            self.sink.forget_steer(turn_id, token);
        }
        result
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        self.bounded(
            CALL_TIMEOUT,
            "the interrupt",
            self.backend.interrupt(turn_id),
        )
        .await
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        self.bounded(
            CALL_TIMEOUT,
            "the answer",
            self.backend.answer_request(key, answer),
        )
        .await
    }

    /// Never gated: memory is already off when the host calls it. Any failure is an error and
    /// the host stops the session.
    async fn withdraw_memory(&self, replacement: Option<Instructions>) -> Result<(), EngineError> {
        self.bounded(
            WITHDRAW_MEMORY_TIMEOUT,
            "the memory withdrawal",
            self.backend.withdraw_memory(replacement),
        )
        .await
    }

    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        self.bounded(
            CALL_TIMEOUT,
            "the settings change",
            self.backend.set_config(self::settings(settings)),
        )
        .await
    }

    fn group_rss_bytes(&self) -> Option<u64> {
        let pgid = u32::try_from(self.backend.process_group_id()?).ok()?;
        goat2_engine_sdk::process::group_rss_bytes_of(pgid).ok()
    }

    fn uses_os_group_rss(&self) -> bool {
        cfg!(unix) && self.backend.process_group_id().is_some()
    }

    fn process_group_id(&self) -> Option<i32> {
        self.backend.process_group_id()
    }

    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<SubagentDetail>, EngineError> {
        let detail = self
            .bounded(
                CALL_TIMEOUT,
                "the subagent read",
                self.backend.read_subagent_detail(item_id),
            )
            .await?;
        Ok(detail.map(|detail| bounded_detail(detail, &|text| self.sink.scrub(text))))
    }

    async fn stop_subagent(&self, target_id: &str) -> Result<(), EngineError> {
        self.bounded(
            CALL_TIMEOUT,
            "the subagent stop",
            self.backend.stop_subagent(target_id),
        )
        .await
    }

    async fn goal_control(
        &self,
        action: GoalControlAction,
        _run_id: Option<RunId>,
    ) -> Result<EngineGoalControlResult, EngineError> {
        let mut result = self
            .bounded(
                CALL_TIMEOUT,
                "the goal change",
                self.backend.goal_control(action),
            )
            .await?;
        if let Some(goal) = &mut result.goal {
            goal.objective = self.sink.scrub(&goal.objective);
            goal.last_check = goal.last_check.take().map(|text| self.sink.scrub(&text));
        }
        Ok(result)
    }

    fn running_program(&self) -> Option<RunningProgram> {
        self.backend
            .running_program()
            .map(|program| RunningProgram {
                path: self.sink.scrub(&program.path),
                version: program.version,
            })
    }

    fn program_status(&self) -> ProgramStatus {
        self.backend.program_status()
    }

    fn has_pending_background_work(&self) -> bool {
        self.backend.has_pending_background_work()
    }

    fn is_exited(&self) -> bool {
        self.sink.has_exited()
    }

    /// A later session resumes this one by its OpenCode session id.
    fn is_resumable(&self) -> bool {
        true
    }

    async fn shutdown(&self) {
        if self.shut.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, self.backend.shutdown()).await;
        self.sink.exited(SHUTDOWN_REASON);
    }

    /// Never waits for a graceful shutdown under way: it cuts that one short.
    async fn force_shutdown(&self, reason: &str) {
        self.shut.store(true, Ordering::SeqCst);
        let _ = tokio::time::timeout(FORCE_SHUTDOWN_TIMEOUT, self.backend.force_shutdown()).await;
        self.sink.exited(reason);
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
