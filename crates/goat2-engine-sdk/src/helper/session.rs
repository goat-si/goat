//! One helper-backed thread session: the JSONL client, turn payloads and [EngineSession].

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{InputId, RequestKind, ThreadId};
use goat2_engine_api::{
    EngineError, EngineInput, EngineSession, Instructions, LaunchSpec, RequestAnswer,
    SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SteerResult, TurnSettings, TurnStartResult,
};
use serde_json::{Map, Value, json};

use super::{AttachmentResolver, CALL_TIMEOUT, SHUTDOWN_TIMEOUT, WITHDRAW_MEMORY_TIMEOUT};
use crate::event_redaction::EngineRedaction;
use crate::jsonl::{CallError, Connection, Dialect, RemoteError};
use crate::process::{ChildProcess, group_rss_bytes_of};

/// Helper responses: `{id: number, result}` or `{id: number, error: {code, message}}`.
pub(super) struct HelperDialect;

impl Dialect for HelperDialect {
    fn response(&self, record: &Value) -> Option<(String, Result<Value, RemoteError>)> {
        let id = record.get("id")?.as_u64()?;
        if let Some(result) = record.get("result") {
            return Some((id.to_string(), Ok(result.clone())));
        }
        let error = record.get("error")?;
        Some((
            id.to_string(),
            Err(RemoteError {
                code: error
                    .get("code")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                message: error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("engine helper error")
                    .to_string(),
            }),
        ))
    }
}

pub(super) struct Client {
    pub(super) connection: Arc<Connection>,
    pub(super) next_id: AtomicU64,
}

impl Client {
    pub(super) async fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, CallError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = json!({ "id": id, "method": method, "params": params });
        self.connection.call(id.to_string(), &frame, timeout).await
    }

    /// [Self::call] under `gate` when there is one ([Connection::call_gated]).
    pub(super) async fn call_maybe_gated(
        &self,
        method: &str,
        params: Value,
        gate: Option<Arc<dyn SendGate>>,
        timeout: Duration,
    ) -> Result<Value, CallError> {
        let Some(gate) = gate else {
            return self.call(method, params, timeout).await;
        };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = json!({ "id": id, "method": method, "params": params });
        self.connection
            .call_gated(id.to_string(), &frame, gate, timeout)
            .await
    }
}

pub(super) struct HelperSession {
    pub(super) thread_id: ThreadId,
    pub(super) attachments: Option<AttachmentResolver>,
    pub(super) client: Client,
    pub(super) process: tokio::sync::Mutex<ChildProcess>,
    pub(super) pgid: u32,
    pub(super) logs: Arc<Mutex<VecDeque<String>>>,
    /// P0-01.8: the gate the session was started with (its instructions carry GOAT memory). The
    /// helper holds those instructions and hands them to the provider with turn starts (Cursor
    /// and Muse prepend them to the first prompt, OpenCode 1.x sends them as `system` with
    /// every prompt, OpenCode 2 writes them to the session's instructions entry before every
    /// turn), so a `turn.start` the host passes no gate for goes through this one.
    pub(super) gate: Option<Arc<dyn SendGate>>,
    /// P0-01.8: the factory's [EngineFactory::send_gate_support](goat2_engine_api::EngineFactory::send_gate_support) for this driver.
    pub(super) send_gate_support: bool,
    /// Some when the engine takes unread steers back if the helper dies (initialize answered
    /// unreadSteersCancelledOnExit): accepted steers are recorded for [Translator::cancel_unread](crate::helper::translator::Translator::cancel_unread).
    pub(super) steers: Option<Arc<Mutex<SteerLedger>>>,
    /// Per-session Rust-side secret redactor applied to RPC replies, errors, logs, and events.
    pub(super) redaction: Arc<EngineRedaction>,
}

/// Sent and accepted steers per turn and the inputs the helper already settled with steer_updated. A
/// turn's entries go at its turn_finished (every accepted steer is settled before it).
#[derive(Default)]
pub(super) struct SteerLedger {
    /// Steers sent (or accepted) per turn, each under a token so a refused one can be dropped.
    pub(super) accepted: HashMap<String, Vec<(u64, Vec<InputId>)>>,
    next_token: u64,
    pub(super) settled: HashMap<String, HashSet<InputId>>,
}

impl HelperSession {
    /// The helper's recent `log` lines (diagnostics only).
    #[allow(dead_code)]
    fn recent_logs(&self) -> Vec<String> {
        self.logs
            .lock()
            .map(|logs| logs.iter().cloned().collect())
            .unwrap_or_default()
    }
}

/// Inputs as the helper reads them: each attachment gains `path` (absolute, or null when the
/// file cannot be found).
pub(super) fn safe_runtime_mode(
    mode: &goat2_contracts::RuntimeMode,
) -> &goat2_contracts::RuntimeMode {
    match mode {
        goat2_contracts::RuntimeMode::Unknown(_) => &goat2_contracts::RuntimeMode::ApprovalRequired,
        mode => mode,
    }
}

fn unsupported_attachment(inputs: &[EngineInput]) -> Option<String> {
    inputs
        .iter()
        .flat_map(|input| &input.attachments)
        .find_map(|attachment| {
            if let goat2_contracts::ChatAttachmentType::Unknown(kind) = &attachment.kind {
                Some(format!("Unsupported attachment type: {kind}"))
            } else {
                None
            }
        })
}

fn inputs_json(
    inputs: &[EngineInput],
    thread: &ThreadId,
    resolver: Option<&AttachmentResolver>,
) -> Value {
    Value::Array(
        inputs
            .iter()
            .map(|input| {
                let attachments: Vec<Value> = input
                    .attachments
                    .iter()
                    .map(|attachment| {
                        let mut value = serde_json::to_value(attachment).unwrap_or(Value::Null);
                        let path = resolver
                            .and_then(|resolve| resolve(thread, attachment))
                            .map(|path| path.to_string_lossy().into_owned());
                        if let Value::Object(map) = &mut value {
                            map.insert("path".into(), json!(path));
                        }
                        value
                    })
                    .collect();
                json!({
                    "inputId": input.input_id,
                    "text": input.text,
                    "attachments": attachments,
                })
            })
            .collect(),
    )
}

pub(super) fn settings_json(settings: &TurnSettings) -> Value {
    json!({
        "modelSelection": settings.model_selection,
        "runtimeMode": safe_runtime_mode(&settings.runtime_mode),
        "interactionMode": settings.interaction_mode,
    })
}

/// Map a `turn.start` / `turn.continue` answer. A request the helper rejected outright never
/// reached the engine (Declined); a transport failure may have (Unknown).
fn turn_start_result(
    answer: Result<Value, CallError>,
    redaction: &EngineRedaction,
) -> TurnStartResult {
    match answer {
        Ok(result) => match status_reason(&result) {
            (status, _) if status == "accepted" => {
                match result.get("turnId").and_then(Value::as_str) {
                    Some(turn_id) => TurnStartResult::Accepted {
                        turn_id: turn_id.to_string(),
                    },
                    None => TurnStartResult::Unknown {
                        reason: "engine accepted the turn without a turn id".into(),
                    },
                }
            }
            (status, reason) if status == "declined" => TurnStartResult::Declined {
                reason: redaction.scrub_text(&reason),
            },
            (status, reason) if status == "refused_unowned" => TurnStartResult::RefusedUnowned {
                reason: redaction.scrub_text(&reason),
            },
            (_, reason) => TurnStartResult::Unknown {
                reason: redaction.scrub_text(&reason),
            },
        },
        Err(CallError::Remote(remote)) => TurnStartResult::Declined {
            reason: redaction.scrub_text(&remote.message),
        },
        // P0-01.8: refused by the send gate, or never written: nothing reached the helper.
        Err(CallError::SendRefused) => TurnStartResult::Declined {
            reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
        },
        Err(CallError::NotSent(reason)) => TurnStartResult::Declined {
            reason: redaction.scrub_text(&reason),
        },
        Err(error) => TurnStartResult::Unknown {
            reason: redaction.scrub_text(&error.to_string()),
        },
    }
}

/// The `launch` field the helper reads (InitializeParams and ProbeParams): null for the default.
pub(super) fn launch_json(launch: Option<&LaunchSpec>) -> Value {
    match launch {
        Some(launch) => json!({
            "binary": launch.binary.as_ref().map(|path| path.to_string_lossy().into_owned()),
            "args": launch.args,
            "env": launch.env,
        }),
        None => Value::Null,
    }
}

/// Merges allowlisted safe skill env vars into `launch.env` for session initialization (explicit
/// instance launch env wins on conflict). Returns `Value::Null` when neither launch nor safe
/// skill env is present.
pub(super) fn launch_json_with_skills(
    launch: Option<&LaunchSpec>,
    skills: &goat2_engine_api::SessionSkills,
) -> Value {
    let safe_env = skills.safe_env();
    if safe_env.is_empty() {
        return launch_json(launch);
    }
    let mut merged_env = std::collections::BTreeMap::new();
    for (k, v) in safe_env {
        merged_env.insert(k, v);
    }
    if let Some(launch) = launch {
        for (k, v) in &launch.env {
            merged_env.insert(k.clone(), v.clone());
        }
        json!({
            "binary": launch.binary.as_ref().map(|path| path.to_string_lossy().into_owned()),
            "args": launch.args,
            "env": merged_env,
        })
    } else {
        json!({
            "binary": Value::Null,
            "args": Vec::<String>::new(),
            "env": merged_env,
        })
    }
}

/// Optional `skills` payload forwarded to engine-helper on `initialize` when non-empty.
pub(super) fn skills_json(skills: &goat2_engine_api::SessionSkills) -> Option<Value> {
    if skills.skill_dirs.is_empty()
        && skills.built_in_skills.is_empty()
        && skills.screen_code_skill_path.is_none()
        && skills.browser_skill_path.is_none()
        && skills.computer_use_skill_path.is_none()
    {
        return None;
    }
    Some(json!({
        "skillDirs": skills
            .skill_dirs
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
        "builtInSkills": skills.built_in_skills,
        "screenCodeSkillPath": skills
            .screen_code_skill_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
        "browserSkillPath": skills
            .browser_skill_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
        "computerUseSkillPath": skills
            .computer_use_skill_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
    }))
}

pub(super) fn request_kind(kind: &str) -> Result<RequestKind, String> {
    match kind {
        "approval" => Ok(RequestKind::Approval),
        "question" => Ok(RequestKind::Question),
        "signin" => Ok(RequestKind::Signin),
        other => Err(format!("unknown request kind {other}")),
    }
}

fn status_reason(result: &Value) -> (String, String) {
    let status = result
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let reason = result
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    (status, reason)
}

fn transport_error(error: CallError, redaction: &EngineRedaction) -> EngineError {
    match error {
        CallError::Remote(remote) => EngineError::Transport(redaction.scrub_text(&remote.message)),
        other => EngineError::Transport(redaction.scrub_text(&other.to_string())),
    }
}

#[async_trait]
impl EngineSession for HelperSession {
    /// The helper supplies the turn id in its reply, after it may have sent events.
    fn reports_turn_started(&self) -> bool {
        false
    }
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.start_turn_gated(inputs, settings, None).await
    }

    fn send_gate_support(&self) -> bool {
        self.send_gate_support
    }

    /// P0-01.8: `turn.start` goes out under the turn's gate, or without one under the
    /// session's own ([HelperSession::gate]: the helper hands the session's instructions to the
    /// provider with turn starts). Refused, or never written (its deadline passed while it waited
    /// for the permit), the turn is `Declined` with nothing written and no retry. Steers go
    /// through the session's gate too ([Self::steer]).
    /// `turn.continue` (the default [EngineSession::start_continuation_gated]) ignores its gate:
    /// every helper engine replays a wake it already ran and sends no instructions or input of
    /// it to the provider.
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        if let Some(reason) = unsupported_attachment(&inputs) {
            return TurnStartResult::Declined { reason };
        }
        let params = json!({ "inputs": inputs_json(&inputs, &self.thread_id, self.attachments.as_ref()), "settings": settings_json(settings) });
        let gate = gate.or_else(|| self.gate.clone());
        turn_start_result(
            self.client
                .call_maybe_gated("turn.start", params, gate, CALL_TIMEOUT)
                .await,
            &self.redaction,
        )
    }

    /// `turn.continue`: run a continuation the engine offered; declined when it no longer holds it.
    async fn start_continuation(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        if let Some(reason) = unsupported_attachment(&inputs) {
            return TurnStartResult::Declined { reason };
        }
        let params = json!({ "key": key, "inputs": inputs_json(&inputs, &self.thread_id, self.attachments.as_ref()), "settings": settings_json(settings) });
        turn_start_result(
            self.client
                .call("turn.continue", params, CALL_TIMEOUT)
                .await,
            &self.redaction,
        )
    }

    /// P0-01.8: `turn.steer` goes out under the session's gate ([HelperSession::gate]): OpenCode
    /// 1.x sends the session's instructions as `system` with every prompt, steers included, and a
    /// steer accepted after the agent went idle (before the driver settled the turn) starts a new
    /// provider call with them. The writer holds the permit across the write and its flush only.
    /// Refused or never written, the steer is `Declined` with nothing written (the host queues
    /// the input again as a followup, and the next turn start restarts a withdrawn session).
    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        if let Some(reason) = unsupported_attachment(&inputs) {
            return SteerResult::Declined { reason };
        }
        let params = json!({ "turnId": turn_id, "inputs": inputs_json(&inputs, &self.thread_id, self.attachments.as_ref()) });
        // Recorded before the request goes out: the reader hands the reply to this call and the
        // next events (an exited right behind it) to the translator at the same time, so a steer
        // recorded only after the reply could miss the cancel_unread that precedes Exited.
        let token = self.steers.as_ref().and_then(|steers| {
            let mut ledger = steers.lock().ok()?;
            ledger.next_token += 1;
            let token = ledger.next_token;
            let ids = inputs.iter().map(|input| input.input_id.clone()).collect();
            ledger
                .accepted
                .entry(turn_id.to_string())
                .or_default()
                .push((token, ids));
            Some(token)
        });
        let result = match self
            .client
            .call_maybe_gated("turn.steer", params, self.gate.clone(), CALL_TIMEOUT)
            .await
        {
            Ok(result) => match status_reason(&result) {
                (status, _) if status == "accepted" => SteerResult::Accepted,
                (status, reason) if status == "declined" => SteerResult::Declined {
                    reason: self.redaction.scrub_text(&reason),
                },
                (status, reason) if status == "refused_unowned" => SteerResult::RefusedUnowned {
                    reason: self.redaction.scrub_text(&reason),
                },
                (_, reason) => SteerResult::Unknown {
                    reason: self.redaction.scrub_text(&reason),
                },
            },
            Err(CallError::Remote(remote)) => SteerResult::Declined {
                reason: self.redaction.scrub_text(&remote.message),
            },
            // Refused by the send gate, or never written: nothing reached the helper.
            Err(CallError::SendRefused) => SteerResult::Declined {
                reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
            },
            Err(CallError::NotSent(reason)) => SteerResult::Declined {
                reason: self.redaction.scrub_text(&reason),
            },
            Err(error) => SteerResult::Unknown {
                reason: self.redaction.scrub_text(&error.to_string()),
            },
        };
        // A refused steer never reached the engine. Accepted and unknown ones stay: the engine
        // may hold them, and it takes unread ones back when the helper dies.
        if matches!(
            result,
            SteerResult::Declined { .. } | SteerResult::RefusedUnowned { .. }
        ) && let (Some(steers), Some(token)) = (&self.steers, token)
            && let Ok(mut ledger) = steers.lock()
            && let Some(groups) = ledger.accepted.get_mut(turn_id)
        {
            groups.retain(|(id, _)| *id != token);
        }
        result
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        self.client
            .call("turn.interrupt", json!({ "turnId": turn_id }), CALL_TIMEOUT)
            .await
            .map(|_| ())
            .map_err(|error| transport_error(error, &self.redaction))
    }

    /// P0-01.8: `session.withdraw_memory` with `replacement` (the session's instructions built
    /// without memory; null for none). A plain record: it carries no memory, so it is written
    /// while the session's gate refuses (memory is already off when the host calls this). Each
    /// engine replaces the instructions it keeps for later provider calls; OpenCode 2 rewrites
    /// the server's `goat` instructions entry (bounded at 10 s). Bounded here by
    /// [WITHDRAW_MEMORY_TIMEOUT]; any failure is an error and the host stops the session.
    async fn withdraw_memory(&self, replacement: Option<Instructions>) -> Result<(), EngineError> {
        let instructions = replacement.map(|instructions| {
            json!({
                "appendSystemPrompt": instructions.append_system_prompt,
                "firstMessagePreamble": instructions.first_message_preamble,
            })
        });
        self.client
            .call(
                "session.withdraw_memory",
                json!({ "instructions": instructions }),
                WITHDRAW_MEMORY_TIMEOUT,
            )
            .await
            .map(|_| ())
            .map_err(|error| transport_error(error, &self.redaction))
    }

    /// `session.set_config`: engines without an in-session switch answer `unsupported`.
    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        match self
            .client
            .call(
                "session.set_config",
                json!({ "settings": settings_json(settings) }),
                CALL_TIMEOUT,
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(CallError::Remote(RemoteError { code, message }))
                if code.as_deref() == Some("unsupported") =>
            {
                Err(EngineError::Unsupported(
                    self.redaction.scrub_text(&message),
                ))
            }
            Err(error) => Err(transport_error(error, &self.redaction)),
        }
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        let mut body = Map::new();
        body.insert(
            "outcome".into(),
            serde_json::to_value(answer.outcome).unwrap_or(Value::Null),
        );
        if let Some(text) = answer.text {
            body.insert("text".into(), Value::String(text));
        }
        if let Some(answers) = answer.answers {
            body.insert("answers".into(), Value::Object(answers));
        }
        self.client
            .call(
                "request.answer",
                json!({ "key": key, "answer": Value::Object(body) }),
                CALL_TIMEOUT,
            )
            .await
            .map(|_| ())
            .map_err(|error| transport_error(error, &self.redaction))
    }

    fn group_rss_bytes(&self) -> Option<u64> {
        group_rss_bytes_of(self.pgid).ok()
    }

    fn uses_os_group_rss(&self) -> bool {
        cfg!(unix)
    }

    fn process_group_id(&self) -> Option<i32> {
        i32::try_from(self.pgid).ok()
    }

    /// Part 4 P4-D: a later helper is initialized with this session's id as `resume`.
    fn is_resumable(&self) -> bool {
        true
    }

    async fn shutdown(&self) {
        let _ = self
            .client
            .call("shutdown", json!({}), SHUTDOWN_TIMEOUT)
            .await;
        self.client.connection.close_input().await;
        self.process.lock().await.shutdown().await;
    }
}
