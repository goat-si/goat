//! Official `codex app-server` WebRTC V3 realtime bridge (BYOS).
//!
//! Communicates exclusively over the official `codex app-server` JSON-RPC 2.0
//! stdio protocol (`schema/codex-0.167.0/v2/ThreadRealtime*.json`). GOAT never
//! reads, forwards, or proxies consumer OAuth tokens; `codex app-server` owns
//! its own official session authentication and returns only the WebRTC SDP
//! answer and realtime notifications.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex, mpsc};

use crate::process::{ChildProcess, Launch};
use crate::protocol::client::{
    InitializeParams, ThreadOpenResponse, ThreadResumeParams, ThreadStartParams,
};
use crate::protocol::server::{
    CommandApprovalResponse, CommandDecision, ElicitationAction, ElicitationResponse,
    FileChangeApprovalResponse, FileChangeDecision, Notification, PermissionsApprovalResponse,
    ServerRequest, UserInputResponse,
};
use crate::protocol::{RpcId, methods};
use crate::transport::{CallError, Connection, Inbound, TransportConfig};

/// Maximum initial context items accepted by Codex realtime V3 (`ThreadRealtimeStartParams.json`).
pub const MAX_REALTIME_INITIAL_ITEMS: usize = 128;

/// Maximum estimated text tokens across `initialItems` in Codex realtime V3.
pub const MAX_REALTIME_INITIAL_ESTIMATED_TOKENS: usize = 8_192;

/// Default bounded wait for `thread/realtime/sdp` after calling `thread/realtime/start`.
pub const DEFAULT_SDP_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(25);

/// Realtime conversation protocol version (`RealtimeConversationVersion`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RealtimeConversationVersion {
    V1,
    V2,
    V3,
}

/// Output modality for a realtime session (`RealtimeOutputModality`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RealtimeOutputModality {
    Text,
    Audio,
}

/// Role for role-bearing realtime text items (`ConversationTextRole`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConversationTextRole {
    User,
    Developer,
    Assistant,
}

/// Role-bearing text item included when starting a realtime V3 session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRealtimeInitialItem {
    pub role: ConversationTextRole,
    pub text: String,
}

/// Transport selected in `thread/realtime/start` (`ThreadRealtimeStartTransport`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ThreadRealtimeStartTransport {
    Websocket,
    Webrtc {
        sdp: String,
    },
    #[serde(rename_all = "camelCase")]
    ExistingCall {
        call_id: String,
    },
}

/// `thread/realtime/start` params (`ThreadRealtimeStartParams.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRealtimeStartParams {
    pub thread_id: String,
    pub output_modality: RealtimeOutputModality,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<RealtimeConversationVersion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<ThreadRealtimeStartTransport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub realtime_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_items: Option<Vec<ThreadRealtimeInitialItem>>,
    /// Non-nullable boolean in the Codex 0.167.0 schema: omit when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_reasoning_status: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_startup_context: Option<bool>,
}

/// `thread/realtime/stop` params (`ThreadRealtimeStopParams.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRealtimeStopParams {
    pub thread_id: String,
}

/// `thread/realtime/appendText` params (`ThreadRealtimeAppendTextParams.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRealtimeAppendTextParams {
    pub thread_id: String,
    pub role: ConversationTextRole,
    pub text: String,
}

/// Audio chunk for `thread/realtime/appendAudio` and `thread/realtime/outputAudio/delta`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRealtimeAudioChunk {
    pub data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    pub num_channels: u16,
    pub sample_rate: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub samples_per_channel: Option<u32>,
}

/// `thread/realtime/appendAudio` params (`ThreadRealtimeAppendAudioParams.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRealtimeAppendAudioParams {
    pub thread_id: String,
    pub audio: ThreadRealtimeAudioChunk,
}

/// Empty object `{}` required by `thread/realtime/listVoices` (`ClientRequest.json`).
/// Never pass `Value::Null`: `protocol::with_params` omits `"params"` on null.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ThreadRealtimeListVoicesParams {}

/// Supported voice catalog returned by `thread/realtime/listVoices`.
/// Voice names are kept as open `String`s so newer Codex releases decode cleanly.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RealtimeVoicesList {
    #[serde(default)]
    pub default_v1: Option<String>,
    #[serde(default)]
    pub default_v2: Option<String>,
    #[serde(default)]
    pub v1: Vec<String>,
    #[serde(default)]
    pub v2: Vec<String>,
    #[serde(default)]
    pub v3: Vec<String>,
}

/// `thread/realtime/listVoices` response (`ThreadRealtimeListVoicesResponse.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRealtimeListVoicesResponse {
    pub voices: RealtimeVoicesList,
}

/// Typed `thread/realtime/*` server notifications from `codex app-server`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RealtimeNotification {
    Started {
        thread_id: String,
        realtime_session_id: Option<String>,
        version: RealtimeConversationVersion,
    },
    Sdp {
        thread_id: String,
        sdp: String,
    },
    TranscriptDelta {
        thread_id: String,
        role: String,
        delta: String,
    },
    TranscriptDone {
        thread_id: String,
        role: String,
        text: String,
    },
    OutputAudioDelta {
        thread_id: String,
        audio: ThreadRealtimeAudioChunk,
    },
    Error {
        thread_id: String,
        message: String,
    },
    Closed {
        thread_id: String,
        reason: Option<String>,
    },
}

impl RealtimeNotification {
    pub fn thread_id(&self) -> &str {
        match self {
            Self::Started { thread_id, .. }
            | Self::Sdp { thread_id, .. }
            | Self::TranscriptDelta { thread_id, .. }
            | Self::TranscriptDone { thread_id, .. }
            | Self::OutputAudioDelta { thread_id, .. }
            | Self::Error { thread_id, .. }
            | Self::Closed { thread_id, .. } => thread_id,
        }
    }
}

/// Decodes `thread/realtime/*` server notifications into `Notification::Realtime(...)`.
/// Returns `None` for non-realtime methods.
pub(crate) fn parse_realtime_notification(method: &str, params: Value) -> Option<Notification> {
    fn decode<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, String> {
        serde_json::from_value(params).map_err(|error| error.to_string())
    }
    let result = match method {
        methods::THREAD_REALTIME_STARTED => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Started {
                thread_id: String,
                #[serde(default)]
                realtime_session_id: Option<String>,
                version: RealtimeConversationVersion,
            }
            decode::<Started>(params).map(|s| RealtimeNotification::Started {
                thread_id: s.thread_id,
                realtime_session_id: s.realtime_session_id,
                version: s.version,
            })
        }
        methods::THREAD_REALTIME_SDP => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Sdp {
                thread_id: String,
                sdp: String,
            }
            decode::<Sdp>(params).map(|s| RealtimeNotification::Sdp {
                thread_id: s.thread_id,
                sdp: s.sdp,
            })
        }
        methods::THREAD_REALTIME_TRANSCRIPT_DELTA => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct TranscriptDelta {
                thread_id: String,
                role: String,
                delta: String,
            }
            decode::<TranscriptDelta>(params).map(|d| RealtimeNotification::TranscriptDelta {
                thread_id: d.thread_id,
                role: d.role,
                delta: d.delta,
            })
        }
        methods::THREAD_REALTIME_TRANSCRIPT_DONE => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct TranscriptDone {
                thread_id: String,
                role: String,
                text: String,
            }
            decode::<TranscriptDone>(params).map(|d| RealtimeNotification::TranscriptDone {
                thread_id: d.thread_id,
                role: d.role,
                text: d.text,
            })
        }
        methods::THREAD_REALTIME_OUTPUT_AUDIO_DELTA => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct OutputAudio {
                thread_id: String,
                audio: ThreadRealtimeAudioChunk,
            }
            decode::<OutputAudio>(params).map(|o| RealtimeNotification::OutputAudioDelta {
                thread_id: o.thread_id,
                audio: o.audio,
            })
        }
        methods::THREAD_REALTIME_ERROR => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct ErrNotif {
                thread_id: String,
                message: String,
            }
            decode::<ErrNotif>(params).map(|e| RealtimeNotification::Error {
                thread_id: e.thread_id,
                message: e.message,
            })
        }
        methods::THREAD_REALTIME_CLOSED => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Closed {
                thread_id: String,
                #[serde(default)]
                reason: Option<String>,
            }
            decode::<Closed>(params).map(|c| RealtimeNotification::Closed {
                thread_id: c.thread_id,
                reason: c.reason,
            })
        }
        _ => return None,
    };
    Some(match result {
        Ok(rt) => Notification::Realtime(rt),
        Err(error) => Notification::Malformed {
            method: method.to_owned(),
            error,
        },
    })
}

/// How the Codex realtime V3 bridge opens its backing Codex thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodexRealtimeThreadTarget {
    /// Bot Live: opens an ephemeral, read-only locked-down thread (`shell_tool = false`,
    /// `unified_exec = false`, `approval_policy = "untrusted"`).
    BotEphemeral,
    /// Thread Live: attempts to attach to `codex_thread_id` via `thread/resume`. If Codex
    /// reports `-32600` (`already has an active writer`), falls back to an ephemeral
    /// read-only sidecar thread when `allow_ephemeral_sidecar_on_conflict` is `true`,
    /// otherwise returns [`CodexRealtimeError::ActiveWriterConflict`].
    ThreadResume {
        codex_thread_id: String,
        allow_ephemeral_sidecar_on_conflict: bool,
    },
}

/// Configuration for starting a WebRTC V3 session through [`CodexRealtimeBridge`].
#[derive(Debug, Clone)]
pub struct CodexRealtimeStartRequest {
    pub target: CodexRealtimeThreadTarget,
    pub sdp_offer: String,
    pub voice: Option<String>,
    pub model: Option<String>,
    pub prompt: Option<String>,
    pub voice_session_id: String,
    pub initial_items: Vec<ThreadRealtimeInitialItem>,
    pub client_version: String,
    pub sdp_timeout: Duration,
}

/// Errors returned while establishing or driving a Codex realtime V3 session.
#[derive(Debug, thiserror::Error)]
pub enum CodexRealtimeError {
    #[error("SDP offer must not be empty")]
    EmptySdpOffer,
    #[error("failed to spawn codex app-server: {0}")]
    Spawn(String),
    #[error("codex app-server call failed: {0}")]
    Rpc(#[from] CallError),
    #[error("codex thread already has an active writer: {0}")]
    ActiveWriterConflict(String),
    #[error("codex realtime session error: {0}")]
    RealtimeError(String),
    #[error("codex realtime session closed before SDP answer: {0}")]
    ClosedBeforeSdp(String),
    #[error("timed out waiting for codex thread/realtime/sdp answer")]
    SdpTimeout,
}

/// Result of a successful WebRTC V3 handshake with `codex app-server`.
pub struct CodexRealtimeHandshake {
    pub bridge: CodexRealtimeBridge,
    pub codex_thread_id: String,
    pub realtime_session_id: Option<String>,
    pub sdp_answer: String,
    pub voices: Vec<String>,
    pub events: mpsc::Receiver<RealtimeNotification>,
}

/// Bounded estimate of token count for `initialItems` (4 chars ~ 1 token, ceiling).
fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4).max(1)
}

/// Enforces Codex V3 `initialItems` bounds (<= 128 items, <= 8,192 estimated tokens).
pub fn clamp_initial_items(
    items: Vec<ThreadRealtimeInitialItem>,
) -> Vec<ThreadRealtimeInitialItem> {
    let mut kept = Vec::new();
    let mut used_tokens = 0usize;
    for item in items.into_iter().take(MAX_REALTIME_INITIAL_ITEMS) {
        if item.text.trim().is_empty() {
            continue;
        }
        let tokens = estimate_tokens(&item.text);
        if used_tokens.saturating_add(tokens) > MAX_REALTIME_INITIAL_ESTIMATED_TOKENS {
            break;
        }
        used_tokens = used_tokens.saturating_add(tokens);
        kept.push(item);
    }
    kept
}

/// Locked-down ephemeral thread params so voice prompts cannot trigger unsolicited shell or
/// file-modification tools.
pub fn locked_down_ephemeral_thread_params(model: Option<String>) -> ThreadStartParams {
    let mut config = Map::new();
    let mut features = Map::new();
    features.insert("shell_tool".into(), Value::Bool(false));
    features.insert("unified_exec".into(), Value::Bool(false));
    config.insert("features".into(), Value::Object(features));
    ThreadStartParams {
        model,
        cwd: None,
        approval_policy: Some(json!("untrusted")),
        sandbox: Some("read-only".into()),
        config: Some(config),
        developer_instructions: None,
        ephemeral: Some(true),
        service_name: Some("goat-live-voice".into()),
    }
}

/// Explicitly declines any inbound Codex server request so `codex app-server` never deadlocks
/// waiting for interactive approval on a voice bridge.
fn decline_server_request(conn: &Connection, id: &RpcId, request: ServerRequest) {
    let payload = match request {
        ServerRequest::CommandApproval(_) => serde_json::to_value(CommandApprovalResponse {
            decision: CommandDecision::Decline,
        }),
        ServerRequest::FileChangeApproval(_) => serde_json::to_value(FileChangeApprovalResponse {
            decision: FileChangeDecision::Decline,
        }),
        ServerRequest::PermissionsApproval(_) => {
            serde_json::to_value(PermissionsApprovalResponse::decline())
        }
        ServerRequest::UserInput(_) => {
            serde_json::to_value(UserInputResponse::new(BTreeMap::new()))
        }
        ServerRequest::Elicitation(_) => serde_json::to_value(ElicitationResponse {
            action: ElicitationAction::Decline,
            content: None,
        }),
    };
    if let Ok(value) = payload {
        let _ = conn.respond(id, value);
    }
}

/// Owns a live `codex app-server` WebRTC V3 realtime session.
pub struct CodexRealtimeBridge {
    conn: Connection,
    codex_thread_id: String,
    child: Arc<Mutex<Option<ChildProcess>>>,
    pump_task: tokio::task::JoinHandle<()>,
}

impl Drop for CodexRealtimeBridge {
    fn drop(&mut self) {
        self.pump_task.abort();
        if let Ok(mut guard) = self.child.try_lock()
            && let Some(mut child) = guard.take()
        {
            tokio::spawn(async move {
                child.shutdown().await;
            });
        }
    }
}

impl CodexRealtimeBridge {
    /// Spawns an official `codex app-server` child process (via `ChildProcess::spawn` using
    /// `spawn_guard` + scrubbed environment) and negotiates a WebRTC V3 realtime session.
    pub async fn spawn_and_start(
        launch: Launch,
        request: CodexRealtimeStartRequest,
    ) -> Result<CodexRealtimeHandshake, CodexRealtimeError> {
        let mut child = ChildProcess::spawn(&launch)
            .map_err(|err| CodexRealtimeError::Spawn(err.to_string()))?;
        let Some(stdin) = child.take_stdin() else {
            child.shutdown().await;
            return Err(CodexRealtimeError::Spawn("missing child stdin".into()));
        };
        let Some(stdout) = child.take_stdout() else {
            child.shutdown().await;
            return Err(CodexRealtimeError::Spawn("missing child stdout".into()));
        };
        let (conn, inbound) =
            Connection::start_with(stdin, stdout, None, TransportConfig::default());
        let child_slot = Arc::new(Mutex::new(Some(child)));
        match Self::start_inner(conn, inbound, Arc::clone(&child_slot), request).await {
            Ok(handshake) => Ok(handshake),
            Err(err) => {
                if let Some(mut proc) = child_slot.lock().await.take() {
                    proc.shutdown().await;
                }
                Err(err)
            }
        }
    }

    /// Runs the official WebRTC V3 handshake over an already-established `Connection`
    /// (used for deterministic in-memory protocol testing without spawning external binaries).
    pub async fn start_on_connection(
        conn: Connection,
        inbound: mpsc::UnboundedReceiver<Inbound>,
        request: CodexRealtimeStartRequest,
    ) -> Result<CodexRealtimeHandshake, CodexRealtimeError> {
        Self::start_inner(conn, inbound, Arc::new(Mutex::new(None)), request).await
    }

    async fn start_inner(
        conn: Connection,
        mut inbound: mpsc::UnboundedReceiver<Inbound>,
        child: Arc<Mutex<Option<ChildProcess>>>,
        request: CodexRealtimeStartRequest,
    ) -> Result<CodexRealtimeHandshake, CodexRealtimeError> {
        if request.sdp_offer.trim().is_empty() {
            return Err(CodexRealtimeError::EmptySdpOffer);
        }

        // 1. Official handshake: experimentalApi = true is required for thread/realtime/*.
        let init = InitializeParams::goat(&request.client_version);
        let _: Value = conn.request_value(methods::INITIALIZE, &init).await?;
        conn.notify(methods::INITIALIZED, &Value::Null)?;

        // 2. Open/resume backing Codex thread according to ThreadLive vs BotLive mode.
        let codex_thread_id = match request.target {
            CodexRealtimeThreadTarget::BotEphemeral => {
                let opened: ThreadOpenResponse = conn
                    .request(
                        methods::THREAD_START,
                        &locked_down_ephemeral_thread_params(request.model.clone()),
                    )
                    .await?;
                opened.thread.id
            }
            CodexRealtimeThreadTarget::ThreadResume {
                codex_thread_id,
                allow_ephemeral_sidecar_on_conflict,
            } => {
                let resume = ThreadResumeParams {
                    thread_id: codex_thread_id.clone(),
                    model: request.model.clone(),
                    exclude_turns: true,
                    ..ThreadResumeParams::default()
                };
                match conn
                    .request::<_, ThreadOpenResponse>(methods::THREAD_RESUME, &resume)
                    .await
                {
                    Ok(opened) => opened.thread.id,
                    Err(CallError::Rpc(rpc))
                        if crate::retry::active_writer_message(rpc.code, &rpc.message)
                            .is_some() =>
                    {
                        if allow_ephemeral_sidecar_on_conflict {
                            let opened: ThreadOpenResponse = conn
                                .request(
                                    methods::THREAD_START,
                                    &locked_down_ephemeral_thread_params(request.model.clone()),
                                )
                                .await?;
                            opened.thread.id
                        } else {
                            return Err(CodexRealtimeError::ActiveWriterConflict(rpc.message));
                        }
                    }
                    Err(other) => return Err(CodexRealtimeError::Rpc(other)),
                }
            }
        };

        // 3. Best-effort voice catalog query (always passing `{}` for params!).
        let voices = match conn
            .request::<_, ThreadRealtimeListVoicesResponse>(
                methods::THREAD_REALTIME_LIST_VOICES,
                &ThreadRealtimeListVoicesParams {},
            )
            .await
        {
            Ok(resp) => {
                if !resp.voices.v3.is_empty() {
                    resp.voices.v3
                } else if !resp.voices.v2.is_empty() {
                    resp.voices.v2
                } else {
                    resp.voices.v1
                }
            }
            Err(_) => Vec::new(),
        };

        // 4. Start realtime V3 WebRTC and pump inbound notifications concurrently so an
        // early `thread/realtime/sdp` notification arriving before the RPC reply is never lost.
        let clamped_items = clamp_initial_items(request.initial_items);
        let start_params = ThreadRealtimeStartParams {
            thread_id: codex_thread_id.clone(),
            output_modality: RealtimeOutputModality::Audio,
            version: Some(RealtimeConversationVersion::V3),
            transport: Some(ThreadRealtimeStartTransport::Webrtc {
                sdp: request.sdp_offer,
            }),
            voice: request.voice,
            model: request.model,
            prompt: request.prompt,
            realtime_session_id: None,
            voice_session_id: Some(request.voice_session_id),
            initial_items: (!clamped_items.is_empty()).then_some(clamped_items),
            backend_reasoning_status: None,
            include_startup_context: Some(true),
        };

        let start_conn = conn.clone();
        let start_call = tokio::spawn(async move {
            start_conn
                .request_value(methods::THREAD_REALTIME_START, &start_params)
                .await
        });

        let mut realtime_session_id: Option<String> = None;
        let mut sdp_answer: Option<String> = None;
        let mut start_done = false;
        let mut start_handle = Some(start_call);
        let deadline = tokio::time::Instant::now() + request.sdp_timeout;

        loop {
            if start_done && sdp_answer.is_some() {
                break;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                if let Some(handle) = start_handle.take() {
                    handle.abort();
                }
                return Err(CodexRealtimeError::SdpTimeout);
            }
            tokio::select! {
                biased;
                res = async {
                    match start_handle.as_mut() {
                        Some(handle) => handle.await,
                        None => std::future::pending().await,
                    }
                }, if !start_done => {
                    start_done = true;
                    start_handle = None;
                    match res {
                        Ok(Ok(_)) => {}
                        Ok(Err(call_err)) => return Err(CodexRealtimeError::Rpc(call_err)),
                        Err(_) => return Err(CodexRealtimeError::ClosedBeforeSdp("start task aborted".into())),
                    }
                }
                msg = tokio::time::timeout(remaining, inbound.recv()) => {
                    match msg {
                        Err(_) => {
                            if let Some(handle) = start_handle.take() {
                                handle.abort();
                            }
                            return Err(CodexRealtimeError::SdpTimeout);
                        }
                        Ok(None) | Ok(Some(Inbound::Closed)) => {
                            if let Some(handle) = start_handle.take() {
                                handle.abort();
                            }
                            return Err(CodexRealtimeError::ClosedBeforeSdp("connection closed".into()));
                        }
                        Ok(Some(Inbound::Retired { method })) => {
                            if let Some(handle) = start_handle.take() {
                                handle.abort();
                            }
                            return Err(CodexRealtimeError::ClosedBeforeSdp(format!("connection retired on {method}")));
                        }
                        Ok(Some(Inbound::Request { id, request })) => {
                            decline_server_request(&conn, &id, request);
                        }
                        Ok(Some(Inbound::Notification(Notification::Realtime(rt)))) => {
                            if rt.thread_id() != codex_thread_id {
                                continue;
                            }
                            match rt {
                                RealtimeNotification::Started { realtime_session_id: Some(sid), .. } => {
                                    realtime_session_id = Some(sid);
                                }
                                RealtimeNotification::Sdp { sdp, .. } => {
                                    sdp_answer = Some(sdp);
                                }
                                RealtimeNotification::Error { message, .. } => {
                                    if let Some(handle) = start_handle.take() {
                                        handle.abort();
                                    }
                                    return Err(CodexRealtimeError::RealtimeError(message));
                                }
                                RealtimeNotification::Closed { reason, .. } => {
                                    if let Some(handle) = start_handle.take() {
                                        handle.abort();
                                    }
                                    return Err(CodexRealtimeError::ClosedBeforeSdp(
                                        reason.unwrap_or_else(|| "realtime closed".into()),
                                    ));
                                }
                                _ => {}
                            }
                        }
                        Ok(Some(_)) => {}
                    }
                }
            }
        }

        let Some(sdp_answer) = sdp_answer else {
            return Err(CodexRealtimeError::SdpTimeout);
        };

        // 5. Post-handshake forwarder: relays realtime notifications and auto-declines any
        // server approval requests so Codex stays responsive without deadlock.
        let (events_tx, events_rx) = mpsc::channel(64);
        let pump_conn = conn.clone();
        let pump_thread = codex_thread_id.clone();
        let pump_task = tokio::spawn(async move {
            while let Some(frame) = inbound.recv().await {
                match frame {
                    Inbound::Request { id, request } => {
                        decline_server_request(&pump_conn, &id, request);
                    }
                    Inbound::Notification(Notification::Realtime(rt))
                        if rt.thread_id() == pump_thread =>
                    {
                        let is_closed = matches!(rt, RealtimeNotification::Closed { .. });
                        let _ = events_tx.try_send(rt);
                        if is_closed {
                            break;
                        }
                    }
                    Inbound::Closed | Inbound::Retired { .. } => break,
                    _ => {}
                }
            }
        });

        Ok(CodexRealtimeHandshake {
            bridge: Self {
                conn,
                codex_thread_id: codex_thread_id.clone(),
                child,
                pump_task,
            },
            codex_thread_id,
            realtime_session_id,
            sdp_answer,
            voices,
            events: events_rx,
        })
    }

    pub fn codex_thread_id(&self) -> &str {
        &self.codex_thread_id
    }

    /// Appends a text item (e.g. barge-in turn context or handoff message) to the live session.
    pub async fn append_text(
        &self,
        role: ConversationTextRole,
        text: impl Into<String>,
    ) -> Result<(), CallError> {
        let params = ThreadRealtimeAppendTextParams {
            thread_id: self.codex_thread_id.clone(),
            role,
            text: text.into(),
        };
        let _: Value = self
            .conn
            .request_value(methods::THREAD_REALTIME_APPEND_TEXT, &params)
            .await?;
        Ok(())
    }

    /// Queries the live voice catalog from `codex app-server` (always sending `params: {}`).
    pub async fn list_voices(&self) -> Result<ThreadRealtimeListVoicesResponse, CallError> {
        self.conn
            .request(
                methods::THREAD_REALTIME_LIST_VOICES,
                &ThreadRealtimeListVoicesParams {},
            )
            .await
    }

    /// Gracefully stops the realtime session and terminates any spawned child process group.
    pub async fn stop(self) {
        let params = ThreadRealtimeStopParams {
            thread_id: self.codex_thread_id.clone(),
        };
        let _ = tokio::time::timeout(
            Duration::from_secs(3),
            self.conn
                .request_value(methods::THREAD_REALTIME_STOP, &params),
        )
        .await;
        self.pump_task.abort();
        if let Some(mut proc) = self.child.lock().await.take() {
            proc.shutdown().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    #[test]
    fn wire_params_match_codex_0_167_schema() {
        let start = ThreadRealtimeStartParams {
            thread_id: "thr_1".into(),
            output_modality: RealtimeOutputModality::Audio,
            version: Some(RealtimeConversationVersion::V3),
            transport: Some(ThreadRealtimeStartTransport::Webrtc {
                sdp: "v=0\r\n".into(),
            }),
            voice: Some("marin".into()),
            model: None,
            prompt: None,
            realtime_session_id: None,
            voice_session_id: Some("vs_1".into()),
            initial_items: None,
            backend_reasoning_status: None,
            include_startup_context: Some(true),
        };
        let val = serde_json::to_value(&start).expect("serialize");
        assert_eq!(val["version"], "v3");
        assert_eq!(val["outputModality"], "audio");
        assert_eq!(val["transport"]["type"], "webrtc");
        assert_eq!(val["transport"]["sdp"], "v=0\r\n");
        // Non-nullable boolean must be omitted when None, never serialized as null.
        assert!(val.get("backendReasoningStatus").is_none());

        // listVoices MUST serialize as `{}` so protocol::with_params includes `"params": {}`.
        let list_params =
            serde_json::to_value(ThreadRealtimeListVoicesParams {}).expect("serialize");
        assert_eq!(list_params, json!({}));

        // Unknown future voices and omitted v3 array must decode cleanly.
        let decoded: ThreadRealtimeListVoicesResponse = serde_json::from_value(json!({
            "voices": {
                "defaultV1": "alloy",
                "defaultV2": "marin",
                "v1": ["alloy"],
                "v2": ["marin", "future_voice_2027"]
            }
        }))
        .expect("decode");
        assert!(decoded.voices.v3.is_empty());
        assert!(decoded.voices.v2.iter().any(|v| v == "future_voice_2027"));
    }

    #[test]
    fn clamp_initial_items_enforces_codex_v3_limits() {
        let items: Vec<_> = (0..200)
            .map(|i| ThreadRealtimeInitialItem {
                role: ConversationTextRole::User,
                text: format!("item {i}"),
            })
            .collect();
        let clamped = clamp_initial_items(items);
        assert_eq!(clamped.len(), MAX_REALTIME_INITIAL_ITEMS);

        let huge = vec![ThreadRealtimeInitialItem {
            role: ConversationTextRole::User,
            text: "a".repeat(MAX_REALTIME_INITIAL_ESTIMATED_TOKENS * 4 + 100),
        }];
        assert!(clamp_initial_items(huge).is_empty());
    }

    #[tokio::test]
    async fn bot_live_webrtc_v3_handshake_handles_early_sdp_and_declines_approvals() {
        let (client_to_server, server_read) = tokio::io::duplex(64 * 1024);
        let (server_write, server_to_client) = tokio::io::duplex(64 * 1024);
        let (conn, inbound) = Connection::start_with(
            client_to_server,
            server_to_client,
            None,
            TransportConfig::default(),
        );

        let server = tokio::spawn(async move {
            let mut reader = BufReader::new(server_read).lines();
            let mut writer = server_write;
            let mut saw_list_voices_empty_object = false;
            let mut saw_bot_lockdown = false;
            let mut saw_declined_approval = false;

            while let Ok(Some(line)) = reader.next_line().await {
                let frame: Value = serde_json::from_str(&line).expect("json");
                let method = frame.get("method").and_then(Value::as_str).unwrap_or("");
                let id = frame.get("id").cloned();

                match method {
                    "initialize" => {
                        assert_eq!(frame["params"]["capabilities"]["experimentalApi"], true);
                        let resp = json!({ "id": id, "result": { "userAgent": "codex-test" } });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "initialized" => {}
                    "thread/start" => {
                        assert_eq!(frame["params"]["ephemeral"], true);
                        assert_eq!(frame["params"]["sandbox"], "read-only");
                        assert_eq!(frame["params"]["approvalPolicy"], "untrusted");
                        assert_eq!(frame["params"]["config"]["features"]["shell_tool"], false);
                        assert_eq!(frame["params"]["config"]["features"]["unified_exec"], false);
                        saw_bot_lockdown = true;
                        let resp = json!({ "id": id, "result": { "thread": { "id": "codex_thr_bot_1" } } });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "thread/realtime/listVoices" => {
                        assert_eq!(frame.get("params"), Some(&json!({})));
                        saw_list_voices_empty_object = true;
                        let resp = json!({
                            "id": id,
                            "result": {
                                "voices": {
                                    "defaultV1": "alloy",
                                    "defaultV2": "marin",
                                    "v1": ["alloy"],
                                    "v2": ["marin"],
                                    "v3": ["marin", "cedar"]
                                }
                            }
                        });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "thread/realtime/start" => {
                        assert_eq!(frame["params"]["version"], "v3");
                        assert_eq!(frame["params"]["transport"]["type"], "webrtc");
                        assert_eq!(frame["params"]["outputModality"], "audio");
                        // Send an unsolicited approval request first to verify bridge auto-declines without hanging.
                        let approval = json!({
                            "id": 999,
                            "method": "item/commandExecution/requestApproval",
                            "params": {
                                "threadId": "codex_thr_bot_1",
                                "turnId": "t1",
                                "itemId": "i1",
                                "command": "rm -rf /"
                            }
                        });
                        writer
                            .write_all(format!("{approval}\n").as_bytes())
                            .await
                            .unwrap();
                        // Emit started + SDP BEFORE sending the RPC response to prove race-safety!
                        let started = json!({
                            "method": "thread/realtime/started",
                            "params": {
                                "threadId": "codex_thr_bot_1",
                                "realtimeSessionId": "rt_sess_42",
                                "version": "v3"
                            }
                        });
                        let sdp = json!({
                            "method": "thread/realtime/sdp",
                            "params": {
                                "threadId": "codex_thr_bot_1",
                                "sdp": "v=0\r\na=answer-v3\r\n"
                            }
                        });
                        let resp = json!({ "id": id, "result": {} });
                        for msg in [started, sdp, resp] {
                            writer
                                .write_all(format!("{msg}\n").as_bytes())
                                .await
                                .unwrap();
                        }
                    }
                    "thread/realtime/stop" => {
                        let resp = json!({ "id": id, "result": {} });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                        break;
                    }
                    "" if id == Some(json!(999)) => {
                        assert_eq!(frame["result"]["decision"], "decline");
                        saw_declined_approval = true;
                    }
                    _ => {}
                }
            }
            (
                saw_list_voices_empty_object,
                saw_bot_lockdown,
                saw_declined_approval,
            )
        });

        let handshake = CodexRealtimeBridge::start_on_connection(
            conn,
            inbound,
            CodexRealtimeStartRequest {
                target: CodexRealtimeThreadTarget::BotEphemeral,
                sdp_offer: "v=0\r\na=offer\r\n".into(),
                voice: Some("marin".into()),
                model: None,
                prompt: None,
                voice_session_id: "vs_bot_1".into(),
                initial_items: Vec::new(),
                client_version: "0.0.0-test".into(),
                sdp_timeout: Duration::from_secs(5),
            },
        )
        .await
        .expect("handshake");

        assert_eq!(handshake.codex_thread_id, "codex_thr_bot_1");
        assert_eq!(handshake.realtime_session_id.as_deref(), Some("rt_sess_42"));
        assert_eq!(handshake.sdp_answer, "v=0\r\na=answer-v3\r\n");
        assert_eq!(handshake.voices, vec!["marin", "cedar"]);

        handshake.bridge.stop().await;
        let (saw_list, saw_lockdown, saw_declined) = server.await.expect("server");
        assert!(saw_list);
        assert!(saw_lockdown);
        assert!(saw_declined);
    }

    #[tokio::test]
    async fn thread_live_handles_single_writer_conflict_with_ephemeral_sidecar() {
        let (client_to_server, server_read) = tokio::io::duplex(64 * 1024);
        let (server_write, server_to_client) = tokio::io::duplex(64 * 1024);
        let (conn, inbound) = Connection::start_with(
            client_to_server,
            server_to_client,
            None,
            TransportConfig::default(),
        );

        let server = tokio::spawn(async move {
            let mut reader = BufReader::new(server_read).lines();
            let mut writer = server_write;
            while let Ok(Some(line)) = reader.next_line().await {
                let frame: Value = serde_json::from_str(&line).expect("json");
                let method = frame.get("method").and_then(Value::as_str).unwrap_or("");
                let id = frame.get("id").cloned();
                match method {
                    "initialize" => {
                        let resp = json!({ "id": id, "result": {} });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "thread/resume" => {
                        let err = json!({
                            "id": id,
                            "error": {
                                "code": -32600,
                                "message": "thread thr_busy already has an active writer"
                            }
                        });
                        writer
                            .write_all(format!("{err}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "thread/start" => {
                        assert_eq!(frame["params"]["ephemeral"], true);
                        let resp = json!({ "id": id, "result": { "thread": { "id": "codex_sidecar_1" } } });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "thread/realtime/listVoices" => {
                        let resp = json!({ "id": id, "result": { "voices": { "v1": [], "v2": [], "v3": ["cedar"] } } });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "thread/realtime/start" => {
                        assert_eq!(frame["params"]["threadId"], "codex_sidecar_1");
                        let resp = json!({ "id": id, "result": {} });
                        let sdp = json!({
                            "method": "thread/realtime/sdp",
                            "params": { "threadId": "codex_sidecar_1", "sdp": "v=0\r\na=sidecar\r\n" }
                        });
                        writer
                            .write_all(format!("{resp}\n{sdp}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "thread/realtime/stop" => {
                        let resp = json!({ "id": id, "result": {} });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                        break;
                    }
                    _ => {}
                }
            }
        });

        let handshake = CodexRealtimeBridge::start_on_connection(
            conn,
            inbound,
            CodexRealtimeStartRequest {
                target: CodexRealtimeThreadTarget::ThreadResume {
                    codex_thread_id: "thr_busy".into(),
                    allow_ephemeral_sidecar_on_conflict: true,
                },
                sdp_offer: "v=0\r\na=offer\r\n".into(),
                voice: Some("cedar".into()),
                model: None,
                prompt: None,
                voice_session_id: "vs_thread_1".into(),
                initial_items: vec![ThreadRealtimeInitialItem {
                    role: ConversationTextRole::User,
                    text: "Context from busy coding thread".into(),
                }],
                client_version: "0.0.0-test".into(),
                sdp_timeout: Duration::from_secs(5),
            },
        )
        .await
        .expect("sidecar handshake");

        assert_eq!(handshake.codex_thread_id, "codex_sidecar_1");
        assert_eq!(handshake.sdp_answer, "v=0\r\na=sidecar\r\n");
        handshake.bridge.stop().await;
        server.await.expect("server");
    }
}
