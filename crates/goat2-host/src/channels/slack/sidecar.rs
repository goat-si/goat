//! Sidecar process supervision and pluggable transport abstraction for `engine-helper --slack-sidecar`.
//!
//! Credentials (`appToken`, `botToken`) are transmitted ONLY over stdin NDJSON in `slack.start`
//! and `slack.ping` — never via CLI arguments or environment variables.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{ReplyAddress, SlackChannelScope};
use goat2_engine_sdk::HelperLaunch;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, mpsc, oneshot};

use super::{SlackDeliveryResult, redact_slack_error};

const SIDECAR_RPC_TIMEOUT: Duration = Duration::from_secs(15);
const SIDECAR_SEND_RPC_TIMEOUT: Duration = Duration::from_secs(30);
const SIDECAR_STOP_RPC_TIMEOUT: Duration = Duration::from_millis(1_500);
const SIDECAR_STOP_WAIT_TIMEOUT: Duration = Duration::from_millis(1_500);

/// Parameters sent over stdin JSON to start a Socket Mode connection inside `engine-helper`.
#[derive(Clone)]
pub struct SlackSidecarStartParams {
    pub connection_id: String,
    pub app_token: String,
    pub bot_token: String,
    pub bot_user_id: Option<String>,
    pub team_id: Option<String>,
    pub initial_lease_seq: u64,
    pub initial_lease_expires_at_ms: Option<u64>,
    pub channel_scope: SlackChannelScope,
    pub allowed_channel_ids: Vec<String>,
    pub tracked_thread_keys: Vec<String>,
}

impl std::fmt::Debug for SlackSidecarStartParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlackSidecarStartParams")
            .field("connection_id", &self.connection_id)
            .field("has_app_token", &!self.app_token.is_empty())
            .field("has_bot_token", &!self.bot_token.is_empty())
            .field("bot_user_id", &self.bot_user_id)
            .field("team_id", &self.team_id)
            .field("initial_lease_seq", &self.initial_lease_seq)
            .field("channel_scope", &self.channel_scope)
            .finish()
    }
}

/// Result returned by `slack.start`.
#[derive(Debug, Clone, Default)]
pub struct SlackSidecarStartResult {
    pub team_id: Option<String>,
    pub bot_user_id: Option<String>,
    pub team_name: Option<String>,
    pub connected: bool,
}

/// Result returned by `slack.ping`.
#[derive(Debug, Clone)]
pub struct SlackSidecarPingResult {
    pub ok: bool,
    pub ready: bool,
    pub latency_ms: u64,
    pub team_id: Option<String>,
    pub team_name: Option<String>,
    pub bot_user_id: Option<String>,
    pub message: String,
}

/// Normalized inbound message emitted by the sidecar.
#[derive(Debug, Clone)]
pub struct SlackSidecarInbound {
    pub connection_id: String,
    pub lease_seq: u64,
    pub event_id: Option<String>,
    pub client_msg_id: Option<String>,
    pub team_id: String,
    pub channel_id: String,
    pub is_direct_message: bool,
    pub user_id: String,
    pub thread_ts: Option<String>,
    /// Reply destination thread timestamp emitted in `envelope.replyAddress.threadTs` (e.g.
    /// `Some(message_ts)` for top-level channel `@mention`s so replies land in-thread).
    pub reply_thread_ts: Option<String>,
    pub message_ts: String,
    pub reply_broadcast: bool,
    pub text: String,
    pub from_me: bool,
    pub is_bot_message: bool,
    /// True when the user explicitly addressed the bot (DM, `app_mention`, or `@mention`);
    /// false for passive follow-up messages inside a tracked channel thread.
    pub was_direct_address: bool,
}

/// Typed transport error returned by [`SlackSidecarSession::send`].
///
/// Distinguishes pre-dispatch failures (the `slack.send` line was never written to the sidecar
/// process, so an outbox retry is guaranteed duplicate-free) from post-dispatch failures (the
/// request crossed the process pipe before a timeout or crash, so the outcome is ambiguous and
/// must NEVER be auto-retried).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SlackSidecarSendError {
    #[error("pre-dispatch sidecar send error: {0}")]
    PreDispatch(String),
    #[error("post-dispatch sidecar send error: {0}")]
    PostDispatch(String),
}

/// Normalized interactive action emitted by the sidecar.
#[derive(Debug, Clone)]
pub struct SlackSidecarInteractive {
    pub connection_id: String,
    pub lease_seq: u64,
    pub envelope_id: String,
    pub interaction_type: String,
    pub team_id: String,
    pub channel_id: Option<String>,
    pub user_id: String,
    pub thread_ts: Option<String>,
    pub message_ts: Option<String>,
    pub action_id: Option<String>,
    pub action_value: Option<String>,
    pub callback_id: Option<String>,
}

/// Normalized slash command emitted by the sidecar.
#[derive(Debug, Clone)]
pub struct SlackSidecarSlashCommand {
    pub connection_id: String,
    pub lease_seq: u64,
    pub envelope_id: String,
    pub team_id: String,
    pub channel_id: String,
    pub user_id: String,
    pub command: String,
    pub text: String,
}

/// Asynchronous events pushed from the sidecar process to [`super::runtime::SlackRuntime`].
#[derive(Debug, Clone)]
pub enum SlackSidecarEvent {
    Inbound(SlackSidecarInbound),
    Interactive(SlackSidecarInteractive),
    SlashCommand(SlackSidecarSlashCommand),
    Status {
        state: String,
        last_error: Option<String>,
    },
    LeaseLost {
        lease_seq: u64,
        reason: String,
    },
    Revoked {
        kind: String,
    },
    Error {
        code: String,
        message: String,
        retryable: bool,
    },
}

/// Live control handle for one running Slack Socket Mode sidecar instance.
#[async_trait]
pub trait SlackSidecarSession: Send + Sync {
    async fn start(
        &self,
        params: SlackSidecarStartParams,
    ) -> Result<SlackSidecarStartResult, String>;
    async fn renew_lease(
        &self,
        connection_id: &str,
        lease_seq: u64,
        expires_at_ms: Option<u64>,
    ) -> Result<bool, String>;
    async fn send(
        &self,
        lease_seq: u64,
        reply_address: &ReplyAddress,
        text: &str,
    ) -> Result<SlackDeliveryResult, SlackSidecarSendError>;
    async fn ping(&self, bot_token: Option<&str>) -> Result<SlackSidecarPingResult, String>;
    async fn track_thread(&self, _channel_id: &str, _thread_ts: &str) -> Result<(), String> {
        Ok(())
    }
    async fn stop(&self, reason: &str) -> Result<(), String>;
}

/// Factory spawning one [`SlackSidecarSession`] per active Slack connection.
pub trait SlackSidecarFactory: Send + Sync {
    fn spawn(
        &self,
        events_tx: mpsc::UnboundedSender<SlackSidecarEvent>,
    ) -> Result<Arc<dyn SlackSidecarSession>, String>;
}

/// Production factory launching `apps/engine-helper` in `--slack-sidecar` stdio NDJSON mode.
pub struct EngineHelperSidecarFactory {
    launch: HelperLaunch,
}

impl EngineHelperSidecarFactory {
    pub fn new(launch: HelperLaunch) -> Self {
        Self { launch }
    }

    /// Reads `GOAT2_ENGINE_HELPER_ENTRY` / `_NODE` / `_RUN_AS_NODE` via `HelperLaunch::from_env`.
    pub fn from_env() -> Option<Self> {
        HelperLaunch::from_env().map(Self::new)
    }
}

impl SlackSidecarFactory for EngineHelperSidecarFactory {
    fn spawn(
        &self,
        events_tx: mpsc::UnboundedSender<SlackSidecarEvent>,
    ) -> Result<Arc<dyn SlackSidecarSession>, String> {
        let session = EngineHelperSidecarProcess::spawn(&self.launch, events_tx)?;
        Ok(Arc::new(session))
    }
}

type PendingRpcMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

struct EngineHelperSidecarProcess {
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Option<Child>>,
    pending: PendingRpcMap,
    next_id: AtomicU64,
    reader_task: Mutex<Option<tokio::task::AbortHandle>>,
    stderr_task: Mutex<Option<tokio::task::AbortHandle>>,
}

impl EngineHelperSidecarProcess {
    fn spawn(
        launch: &HelperLaunch,
        events_tx: mpsc::UnboundedSender<SlackSidecarEvent>,
    ) -> Result<Self, String> {
        let mut cmd = Command::new(&launch.node);
        cmd.arg(&launch.entry)
            .arg("--slack-sidecar")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (key, val) in &launch.env {
            cmd.env(key, val);
        }
        let mut child = cmd
            .spawn()
            .map_err(|err| format!("failed to spawn Slack sidecar helper: {err}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Slack sidecar stdin unavailable".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Slack sidecar stdout unavailable".to_owned())?;
        let stderr = child.stderr.take();

        let pending: PendingRpcMap = Arc::new(Mutex::new(HashMap::new()));
        let pending_reader = Arc::clone(&pending);
        let reader_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                if let Some(id) = value.get("id").and_then(Value::as_u64) {
                    let tx = pending_reader.lock().await.remove(&id);
                    if let Some(tx) = tx {
                        if let Some(err) = value.get("error") {
                            let msg = err
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("sidecar IPC error");
                            let _ = tx.send(Err(redact_slack_error(msg, &[])));
                        } else {
                            let _ =
                                tx.send(Ok(value.get("result").cloned().unwrap_or(Value::Null)));
                        }
                    }
                    continue;
                }
                if let Some(event_val) = value.get("slackEvent")
                    && let Some(event) = parse_sidecar_event(event_val)
                {
                    let _ = events_tx.send(event);
                }
            }
            // Fail any in-flight RPCs if the child stdout closed unexpectedly.
            let mut map = pending_reader.lock().await;
            for (_, tx) in map.drain() {
                let _ = tx.send(Err("Slack sidecar process exited".to_owned()));
            }
        })
        .abort_handle();

        let stderr_task = stderr.map(|err_pipe| {
            tokio::spawn(async move {
                let mut lines = BufReader::new(err_pipe).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!(
                        target: "goat2_host::slack::sidecar",
                        message = %redact_slack_error(&line, &[]),
                        "slack sidecar stderr"
                    );
                }
            })
            .abort_handle()
        });

        Ok(Self {
            stdin: Mutex::new(Some(stdin)),
            child: Mutex::new(Some(child)),
            pending,
            next_id: AtomicU64::new(1),
            reader_task: Mutex::new(Some(reader_task)),
            stderr_task: Mutex::new(stderr_task),
        })
    }

    async fn call(
        &self,
        method: &str,
        params: Value,
        extra_secrets: &[&str],
    ) -> Result<Value, String> {
        self.call_with_timeout(method, params, extra_secrets, SIDECAR_RPC_TIMEOUT)
            .await
    }

    async fn call_with_timeout(
        &self,
        method: &str,
        params: Value,
        extra_secrets: &[&str],
        timeout: Duration,
    ) -> Result<Value, String> {
        self.call_with_timeout_staged(method, params, extra_secrets, timeout)
            .await
            .map_err(|err| match err {
                SlackSidecarSendError::PreDispatch(msg)
                | SlackSidecarSendError::PostDispatch(msg) => msg,
            })
    }

    async fn call_with_timeout_staged(
        &self,
        method: &str,
        params: Value,
        extra_secrets: &[&str],
        timeout: Duration,
    ) -> Result<Value, SlackSidecarSendError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);

        let mut payload = serde_json::to_string(&json!({
            "id": id,
            "method": method,
            "params": params,
        }))
        .map_err(|err| {
            SlackSidecarSendError::PreDispatch(redact_slack_error(&err.to_string(), extra_secrets))
        })?;
        payload.push('\n');

        {
            let mut stdin_guard = self.stdin.lock().await;
            let Some(stdin) = stdin_guard.as_mut() else {
                self.pending.lock().await.remove(&id);
                return Err(SlackSidecarSendError::PreDispatch(
                    "Slack sidecar stdin closed".to_owned(),
                ));
            };
            if let Err(err) = stdin.write_all(payload.as_bytes()).await {
                self.pending.lock().await.remove(&id);
                return Err(SlackSidecarSendError::PreDispatch(redact_slack_error(
                    &format!("failed to write to Slack sidecar: {err}"),
                    extra_secrets,
                )));
            }
            let _ = stdin.flush().await;
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(val))) => Ok(val),
            Ok(Ok(Err(msg))) => Err(SlackSidecarSendError::PostDispatch(redact_slack_error(
                &msg,
                extra_secrets,
            ))),
            Ok(Err(_)) => Err(SlackSidecarSendError::PostDispatch(
                "Slack sidecar closed before answering".to_owned(),
            )),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(SlackSidecarSendError::PostDispatch(format!(
                    "Slack sidecar RPC {method} timed out"
                )))
            }
        }
    }
}

#[async_trait]
impl SlackSidecarSession for EngineHelperSidecarProcess {
    async fn start(
        &self,
        params: SlackSidecarStartParams,
    ) -> Result<SlackSidecarStartResult, String> {
        let secrets = [params.app_token.as_str(), params.bot_token.as_str()];
        let scope = match params.channel_scope {
            SlackChannelScope::All => "all",
            SlackChannelScope::Listed => "listed",
        };
        let result = self
            .call(
                "slack.start",
                json!({
                    "connectionId": params.connection_id,
                    "appToken": params.app_token,
                    "botToken": params.bot_token,
                    "botUserId": params.bot_user_id.unwrap_or_default(),
                    "teamId": params.team_id,
                    "initialLeaseSeq": params.initial_lease_seq,
                    "initialLeaseExpiresAtMs": params.initial_lease_expires_at_ms,
                    "channelScope": scope,
                    "allowedChannelIds": params.allowed_channel_ids,
                    "trackedThreadKeys": params.tracked_thread_keys,
                }),
                &secrets,
            )
            .await?;
        let auth = result.get("authInfo");
        let state = result
            .get("status")
            .and_then(|s| s.get("state"))
            .and_then(Value::as_str)
            .unwrap_or("");
        Ok(SlackSidecarStartResult {
            team_id: auth
                .and_then(|a| a.get("teamId"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            bot_user_id: auth
                .and_then(|a| a.get("botUserId"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            team_name: auth
                .and_then(|a| a.get("teamName"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            connected: state == "connected",
        })
    }

    async fn renew_lease(
        &self,
        connection_id: &str,
        lease_seq: u64,
        expires_at_ms: Option<u64>,
    ) -> Result<bool, String> {
        let result = self
            .call(
                "slack.renew_lease",
                json!({
                    "connectionId": connection_id,
                    "leaseSeq": lease_seq,
                    "expiresAtMs": expires_at_ms,
                }),
                &[],
            )
            .await?;
        Ok(result
            .get("updated")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    async fn send(
        &self,
        lease_seq: u64,
        reply_address: &ReplyAddress,
        text: &str,
    ) -> Result<SlackDeliveryResult, SlackSidecarSendError> {
        let result = self
            .call_with_timeout_staged(
                "slack.send",
                json!({
                    "leaseSeq": lease_seq,
                    "replyAddress": {
                        "channelId": reply_address.channel_id,
                        "threadTs": reply_address.thread_ts,
                        "teamId": reply_address.team_id,
                        "replyBroadcast": reply_address.reply_broadcast,
                    },
                    "text": text,
                }),
                &[],
                SIDECAR_SEND_RPC_TIMEOUT,
            )
            .await?;
        Ok(parse_send_result(&result))
    }

    async fn ping(&self, bot_token: Option<&str>) -> Result<SlackSidecarPingResult, String> {
        let secrets: Vec<&str> = bot_token.into_iter().collect();
        let params = match bot_token {
            Some(tok) => json!({ "botToken": tok }),
            None => json!({}),
        };
        let result = self.call("slack.ping", params, &secrets).await?;
        Ok(SlackSidecarPingResult {
            ok: result.get("ok").and_then(Value::as_bool).unwrap_or(false),
            ready: result
                .get("ready")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            latency_ms: result.get("latencyMs").and_then(Value::as_u64).unwrap_or(0),
            team_id: result
                .get("teamId")
                .and_then(Value::as_str)
                .map(str::to_owned),
            team_name: result
                .get("teamName")
                .and_then(Value::as_str)
                .map(str::to_owned),
            bot_user_id: result
                .get("botUserId")
                .and_then(Value::as_str)
                .map(str::to_owned),
            message: redact_slack_error(
                result
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown ping outcome"),
                &secrets,
            ),
        })
    }

    async fn track_thread(&self, channel_id: &str, thread_ts: &str) -> Result<(), String> {
        let _ = self
            .call(
                "slack.track_thread",
                json!({
                    "channelId": channel_id,
                    "threadTs": thread_ts,
                }),
                &[],
            )
            .await?;
        Ok(())
    }

    async fn stop(&self, reason: &str) -> Result<(), String> {
        let _ = self
            .call_with_timeout(
                "shutdown",
                json!({ "reason": reason }),
                &[],
                SIDECAR_STOP_RPC_TIMEOUT,
            )
            .await;
        *self.stdin.lock().await = None;
        if let Some(mut child) = self.child.lock().await.take() {
            let _ = tokio::time::timeout(SIDECAR_STOP_WAIT_TIMEOUT, child.wait()).await;
            let _ = child.start_kill();
        }
        if let Some(handle) = self.reader_task.lock().await.take() {
            handle.abort();
        }
        if let Some(handle) = self.stderr_task.lock().await.take() {
            handle.abort();
        }
        Ok(())
    }
}

fn parse_send_result(value: &Value) -> SlackDeliveryResult {
    let outcome = value
        .get("outcome")
        .and_then(Value::as_str)
        .unwrap_or("retryable");
    match outcome {
        "delivered" => SlackDeliveryResult::Delivered {
            slack_message_ts: value
                .get("slackMessageTs")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        },
        "permanent" => SlackDeliveryResult::PermanentError {
            code: value
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("permanent_error")
                .to_owned(),
            message: redact_slack_error(
                value
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("permanent delivery failure"),
                &[],
            ),
        },
        "ambiguous" => {
            let delivered_timestamps = value
                .get("deliveredTimestamps")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            SlackDeliveryResult::Ambiguous {
                code: value
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("partial_unknown")
                    .to_owned(),
                message: redact_slack_error(
                    value
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("ambiguous delivery outcome"),
                    &[],
                ),
                delivered_timestamps,
            }
        }
        _ => SlackDeliveryResult::RetryableError {
            message: redact_slack_error(
                value
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("retryable delivery failure"),
                &[],
            ),
            retry_after_ms: value.get("retryAfterMs").and_then(Value::as_u64),
        },
    }
}

pub(crate) fn parse_sidecar_event(value: &Value) -> Option<SlackSidecarEvent> {
    let kind = value.get("type").and_then(Value::as_str)?;
    match kind {
        "inbound" => {
            let env = value.get("envelope")?;
            let dedup = env.get("dedup")?;
            let reply = env.get("replyAddress");
            let is_direct_message = env
                .get("isDirectMessage")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let surface = env.get("surface").and_then(Value::as_str);
            let was_direct_address = env
                .get("wasDirectAddress")
                .and_then(Value::as_bool)
                .unwrap_or(is_direct_message || matches!(surface, Some("dm" | "mention")));
            Some(SlackSidecarEvent::Inbound(SlackSidecarInbound {
                connection_id: env.get("connectionId")?.as_str()?.to_owned(),
                lease_seq: env.get("leaseSeq")?.as_u64()?,
                event_id: dedup
                    .get("eventId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                client_msg_id: dedup
                    .get("clientMsgId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                team_id: dedup.get("teamId")?.as_str()?.to_owned(),
                channel_id: dedup.get("channelId")?.as_str()?.to_owned(),
                is_direct_message,
                user_id: dedup.get("userId")?.as_str()?.to_owned(),
                thread_ts: dedup
                    .get("threadTs")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                reply_thread_ts: reply
                    .and_then(|r| r.get("threadTs"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                message_ts: dedup.get("messageTs")?.as_str()?.to_owned(),
                reply_broadcast: reply
                    .and_then(|r| r.get("replyBroadcast"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                text: env
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                from_me: env.get("fromMe").and_then(Value::as_bool).unwrap_or(false),
                is_bot_message: env
                    .get("isBotMessage")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                was_direct_address,
            }))
        }
        "interactive" => {
            let ev = value.get("event")?;
            Some(SlackSidecarEvent::Interactive(SlackSidecarInteractive {
                connection_id: ev.get("connectionId")?.as_str()?.to_owned(),
                lease_seq: ev.get("leaseSeq")?.as_u64()?,
                envelope_id: ev.get("envelopeId")?.as_str()?.to_owned(),
                interaction_type: ev
                    .get("interactionType")
                    .and_then(Value::as_str)
                    .unwrap_or("interactive")
                    .to_owned(),
                team_id: ev
                    .get("teamId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                channel_id: ev
                    .get("channelId")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                user_id: ev.get("userId")?.as_str()?.to_owned(),
                thread_ts: ev
                    .get("threadTs")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                message_ts: ev
                    .get("messageTs")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                action_id: ev
                    .get("actionId")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                action_value: ev
                    .get("actionValue")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                callback_id: ev
                    .get("callbackId")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            }))
        }
        "slash_command" => {
            let ev = value.get("event")?;
            Some(SlackSidecarEvent::SlashCommand(SlackSidecarSlashCommand {
                connection_id: ev.get("connectionId")?.as_str()?.to_owned(),
                lease_seq: ev.get("leaseSeq")?.as_u64()?,
                envelope_id: ev.get("envelopeId")?.as_str()?.to_owned(),
                team_id: ev
                    .get("teamId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                channel_id: ev.get("channelId")?.as_str()?.to_owned(),
                user_id: ev.get("userId")?.as_str()?.to_owned(),
                command: ev.get("command")?.as_str()?.to_owned(),
                text: ev
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            }))
        }
        "status" => {
            let st = value.get("status")?;
            Some(SlackSidecarEvent::Status {
                state: st.get("state")?.as_str()?.to_owned(),
                last_error: st
                    .get("lastError")
                    .and_then(Value::as_str)
                    .map(|e| redact_slack_error(e, &[])),
            })
        }
        "lease_lost" | "lease_expired" => Some(SlackSidecarEvent::LeaseLost {
            lease_seq: value.get("leaseSeq").and_then(Value::as_u64).unwrap_or(0),
            reason: redact_slack_error(
                value
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("lease_lost"),
                &[],
            ),
        }),
        "revocation" | "revoked" => Some(SlackSidecarEvent::Revoked {
            kind: value
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("tokens_revoked")
                .to_owned(),
        }),
        "error" => Some(SlackSidecarEvent::Error {
            code: value
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("sidecar_error")
                .to_owned(),
            message: redact_slack_error(
                value
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("sidecar error"),
                &[],
            ),
            retryable: value
                .get("retryable")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        }),
        _ => None,
    }
}
