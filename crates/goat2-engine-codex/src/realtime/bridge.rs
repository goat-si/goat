use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::sync::{Mutex, mpsc};

use super::protocol::{
    ConversationTextRole, MAX_REALTIME_INITIAL_ESTIMATED_TOKENS, MAX_REALTIME_INITIAL_ITEMS,
    RealtimeConversationVersion, RealtimeNotification, RealtimeOutputModality,
    ThreadRealtimeAppendTextParams, ThreadRealtimeInitialItem, ThreadRealtimeListVoicesParams,
    ThreadRealtimeListVoicesResponse, ThreadRealtimeStartParams, ThreadRealtimeStartTransport,
    ThreadRealtimeStopParams,
};
use super::turns;
use crate::process::{ChildProcess, Launch};
use crate::protocol::client::{InitializeParams, ThreadOpenResponse, ThreadStartParams};
use crate::protocol::server::{
    CommandApprovalResponse, CommandDecision, ElicitationAction, ElicitationResponse,
    FileChangeApprovalResponse, FileChangeDecision, Notification, PermissionsApprovalResponse,
    ServerRequest, UserInputResponse,
};
use crate::protocol::{METHOD_NOT_FOUND, RpcId, methods};
use crate::transport::{CallError, Connection, Inbound, TransportConfig};

const EVENT_CAPACITY: usize = 64;
const EVENT_OVERFLOW: &str = "codex realtime event queue overflow";

/// How long the start waits for the SDP answer after the sideband failed.
const SDP_AFTER_SIDEBAND_FAILURE: Duration = Duration::from_secs(5);

/// Configuration for starting a WebRTC V3 session through [`CodexRealtimeBridge`].
#[derive(Debug, Clone)]
pub struct CodexRealtimeStartRequest {
    pub sdp_offer: String,
    pub voice: Option<String>,
    pub model: Option<String>,
    pub prompt: Option<String>,
    pub voice_session_id: String,
    pub initial_items: Vec<ThreadRealtimeInitialItem>,
    pub client_version: String,
    pub sdp_timeout: Duration,
}

/// Whether a realtime error is only about the event side channel of a WebRTC call. The media runs
/// directly between the browser and the provider, so it can work without that channel.
#[must_use]
pub fn is_sideband_unavailable(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("sideband")
        || (message.contains("realtime websocket")
            && (message.contains("handshake failed") || message.contains("failed to connect")))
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
    let service_tier = model
        .as_deref()
        .and_then(|m| goat2_engine_api::service_tier_policy::pinned_codex_service_tier(m, None));
    ThreadStartParams {
        model,
        cwd: None,
        runtime_workspace_roots: None,
        approval_policy: Some(json!("untrusted")),
        sandbox: Some("read-only".into()),
        config: Some(config),
        developer_instructions: None,
        ephemeral: Some(true),
        service_name: Some("goat-live-voice".into()),
        service_tier,
        disable_implicit_project_trust: Some(true),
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

/// Scrub host identity and unrelated provider credentials from the voice process and its tools.
#[must_use]
pub fn realtime_launch(program: impl Into<std::path::PathBuf>) -> Launch {
    let mut launch = Launch::new(program)
        .without_host_identity()
        .without_unrelated_provider_credentials(&["OPENAI_API_KEY", "CODEX_API_KEY"]);
    for arg in ["app-server", "-c", "thread_unload_delay_secs=0"] {
        launch = launch.arg(arg);
    }
    launch
}

fn spawn_event_pump(
    pump_conn: Connection,
    pump_thread: String,
    mut inbound: mpsc::UnboundedReceiver<Inbound>,
    events_tx: mpsc::Sender<RealtimeNotification>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        // After the realtime close the stream stays open for as long as the child lives, so its end
        // tells the consumer that the process is gone.
        let mut closed = false;
        let mut turns = turns::Turns::default();
        while let Some(frame) = inbound.recv().await {
            let (event, overflowed) = match frame {
                Inbound::Request { id, request } => {
                    decline_server_request(&pump_conn, &id, request);
                    continue;
                }
                Inbound::Notification(Notification::Realtime(rt))
                    if rt.thread_id() == pump_thread =>
                {
                    (rt, pump_conn.received_realtime())
                }
                Inbound::Notification(frame) => match turns.read(&pump_thread, frame) {
                    Some(event) => (event, false),
                    None => continue,
                },
                Inbound::Closed | Inbound::Retired { .. } => break,
                _ => continue,
            };
            if closed {
                continue;
            }
            closed = matches!(event, RealtimeNotification::Closed { .. });
            let terminal = overflowed || closed;
            if !terminal && events_tx.capacity() <= 1 {
                let _ = events_tx.try_send(RealtimeNotification::Error {
                    thread_id: pump_thread.clone(),
                    message: EVENT_OVERFLOW.into(),
                });
                break;
            }
            if events_tx.try_send(event).is_err() || overflowed {
                break;
            }
        }
    })
}

/// Owns a live `codex app-server` WebRTC V3 realtime session.
pub struct CodexRealtimeBridge {
    conn: Connection,
    codex_thread_id: String,
    speech_unsupported: AtomicBool,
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
    /// Start a voice-only app-server and negotiate WebRTC V3.
    pub async fn spawn_and_start(
        launch: Launch,
        request: CodexRealtimeStartRequest,
    ) -> Result<CodexRealtimeHandshake, CodexRealtimeError> {
        let mut child = ChildProcess::start(&launch)
            .await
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

    /// Negotiate WebRTC V3 over an existing connection.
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

        // Realtime methods require experimentalApi.
        let init = InitializeParams::goat(&request.client_version);
        let _: Value = conn.request_value(methods::INITIALIZE, &init).await?;
        conn.notify(methods::INITIALIZED, &Value::Null)?;

        // Use a fresh confined ephemeral thread so the voice server cannot become a second writer.
        // Thread Live passes context through initial_items.
        let opened: ThreadOpenResponse = conn
            .request(
                methods::THREAD_START,
                &locked_down_ephemeral_thread_params(request.model.clone()),
            )
            .await?;
        let codex_thread_id = opened.thread.id;
        conn.attach_realtime(&codex_thread_id)?;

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

        // Listen during startup because the SDP notification can precede the RPC reply.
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

        // One producer across the handoff. Keep the last slot for a terminal
        // event even when the consumer has not attached yet.
        let (events_tx, events_rx) = mpsc::channel(EVENT_CAPACITY + 1);
        let start_conn = conn.clone();
        let start_call = start_conn.request_value(methods::THREAD_REALTIME_START, &start_params);
        tokio::pin!(start_call);
        let mut realtime_session_id = None;
        let mut sdp_answer = None;
        let mut start_done = false;
        let mut sideband_error = None;
        let deadline = tokio::time::sleep(request.sdp_timeout);
        tokio::pin!(deadline);
        while !start_done || sdp_answer.is_none() {
            tokio::select! {
                biased;
                _ = &mut deadline => return Err(sideband_error
                    .map_or(CodexRealtimeError::SdpTimeout, CodexRealtimeError::RealtimeError)),
                result = &mut start_call, if !start_done => {
                    result?;
                    start_done = true;
                }
                msg = inbound.recv() => match msg {
                    None | Some(Inbound::Closed) => {
                        return Err(CodexRealtimeError::ClosedBeforeSdp("connection closed".into()));
                    }
                    Some(Inbound::Retired { method }) => {
                        return Err(CodexRealtimeError::ClosedBeforeSdp(format!("connection retired on {method}")));
                    }
                    Some(Inbound::Request { id, request }) => {
                        decline_server_request(&conn, &id, request);
                    }
                    Some(Inbound::Notification(Notification::Realtime(rt))) if rt.thread_id() == codex_thread_id => {
                        conn.received_realtime();
                        match rt {
                            RealtimeNotification::Started { realtime_session_id: sid, .. } => {
                                realtime_session_id = sid;
                            }
                            RealtimeNotification::Sdp { sdp, .. } => sdp_answer = Some(sdp),
                            RealtimeNotification::Error { thread_id, message }
                                if sideband_error.is_none() && is_sideband_unavailable(&message) =>
                            {
                                let latest = tokio::time::Instant::now() + SDP_AFTER_SIDEBAND_FAILURE;
                                if latest < deadline.deadline() {
                                    deadline.as_mut().reset(latest);
                                }
                                sideband_error = Some(message.clone());
                                let _ = events_tx
                                    .try_send(RealtimeNotification::Error { thread_id, message });
                            }
                            RealtimeNotification::Error { message, .. } => {
                                return Err(CodexRealtimeError::RealtimeError(message));
                            }
                            // The side channel that failed is closed next. The answer may still come.
                            closed @ RealtimeNotification::Closed { .. } if sideband_error.is_some() => {
                                let _ = events_tx.try_send(closed);
                            }
                            RealtimeNotification::Closed { reason, .. } => {
                                return Err(CodexRealtimeError::ClosedBeforeSdp(
                                    reason.unwrap_or_else(|| "realtime closed".into()),
                                ));
                            }
                            event => {
                                if events_tx.capacity() <= 1 || events_tx.try_send(event).is_err() {
                                    return Err(CodexRealtimeError::RealtimeError(EVENT_OVERFLOW.into()));
                                }
                            }
                        }
                    }
                    Some(_) => {}
                }
            }
        }
        let sdp_answer = sdp_answer.ok_or(CodexRealtimeError::SdpTimeout)?;

        let pump_task = spawn_event_pump(conn.clone(), codex_thread_id.clone(), inbound, events_tx);

        Ok(CodexRealtimeHandshake {
            bridge: Self {
                conn,
                codex_thread_id: codex_thread_id.clone(),
                speech_unsupported: AtomicBool::new(false),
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

    /// Queue a spoken notice. True means accepted, without confirming playback.
    /// False means the server lacks appendSpeech. Never retry as conversational text.
    pub async fn append_speech(&self, text: impl Into<String>) -> Result<bool, CallError> {
        if self.speech_unsupported.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let params = json!({"threadId": self.codex_thread_id, "text": text.into()});
        match self
            .conn
            .request_value(methods::THREAD_REALTIME_APPEND_SPEECH, &params)
            .await
        {
            Ok(_) => Ok(true),
            Err(CallError::Rpc(error)) if error.code == METHOD_NOT_FOUND => {
                self.speech_unsupported.store(true, Ordering::Relaxed);
                Ok(false)
            }
            Err(error) => Err(error),
        }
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
