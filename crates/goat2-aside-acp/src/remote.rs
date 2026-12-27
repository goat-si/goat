//! Official Aside Remote Control API client (`ASIDE_API_TOKEN` + `ASIDE_API_URL`).
//!
//! Uses only the official cloud relay endpoints:
//! - `GET /remote/hosts`
//! - `GET /billing/v2/subscription`
//! - `POST /remote/hosts/:hostId/trpc/<allowlistedProcedure>`
//! - `WS /remote/hosts/:hostId/bayside/sessions/:sessionId?token=...`

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;
use url::Url;

use crate::catalog::{
    AsideCatalog, AsideUsageSummary, EFFORT_ULTRABROWSE, MODE_FULL_ACCESS, MODE_GUARD,
    SPEED_STANDARD, SessionSelection, split_provider_model,
};
use crate::cli::tool_kind_for_name;
use crate::config::AsideAcpConfig;
use crate::errors::{AsideError, sanitize_error_text};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostInfo {
    pub id: String,
    #[serde(default)]
    pub device_name: Option<String>,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub remote_control_enabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsideProjectInfo {
    pub id: String,
    pub name: String,
    pub workspace_path: String,
}

/// Callback channel used when a Remote Control turn suspends for approval or user input.
#[derive(Debug)]
pub enum SuspensionRequest {
    Permission {
        session_id: String,
        tool_call_id: String,
        title: String,
        raw_input: Value,
        reply: oneshot::Sender<Option<String>>,
    },
    Question {
        session_id: String,
        message: String,
        questions: Vec<Value>,
        reply: oneshot::Sender<Option<Value>>,
    },
}

#[derive(Clone)]
pub struct RemoteControlClient {
    http: reqwest::Client,
    api_url: String,
    token: Arc<String>,
    preferred_host: Option<String>,
}

/// Parameters for executing a single streaming Remote Control turn.
pub struct RemoteTurnRequest<'a> {
    pub host_id: &'a str,
    pub acp_session_id: &'a str,
    pub aside_session_id: &'a str,
    pub prompt: &'a str,
    pub cancel_rx: watch::Receiver<bool>,
    pub updates_tx: mpsc::UnboundedSender<Value>,
    pub suspensions_tx: mpsc::UnboundedSender<SuspensionRequest>,
}

impl RemoteControlClient {
    pub fn from_config(cfg: &AsideAcpConfig) -> Option<Self> {
        let token = cfg.api_token.as_ref()?.trim();
        if token.is_empty() {
            return None;
        }
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .ok()?;
        Some(Self {
            http,
            api_url: cfg.api_url.trim_end_matches('/').to_owned(),
            token: Arc::new(token.to_owned()),
            preferred_host: cfg.host.clone(),
        })
    }

    /// Fetch official Aside plan and weekly credit remaining percent.
    pub async fn fetch_usage(&self) -> Option<AsideUsageSummary> {
        let url = format!("{}/billing/v2/subscription", self.api_url);
        let resp = self
            .http
            .get(&url)
            .bearer_auth(self.token.as_str())
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let body: Value = resp.json().await.ok()?;
        let plan = body.pointer("/subscription/plan");
        let credit = body.get("credit");
        Some(AsideUsageSummary {
            plan_slug: plan
                .and_then(|p| p.get("slug"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            plan_name: plan
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            remaining_percent: credit
                .and_then(|c| c.get("remaining_percent"))
                .and_then(Value::as_u64)
                .map(|v| v.min(100) as u8),
            resets_at: credit
                .and_then(|c| c.get("refresh_at"))
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }

    /// Discover the target online Remote Control host ID.
    pub async fn discover_host_id(&self) -> Result<String, AsideError> {
        let url = format!("{}/remote/hosts", self.api_url);
        let resp = self
            .http
            .get(&url)
            .bearer_auth(self.token.as_str())
            .send()
            .await
            .map_err(|e| AsideError::remote_unavailable("NETWORK", e.to_string()))?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let code =
                body.get("code")
                    .and_then(Value::as_str)
                    .unwrap_or(if status.as_u16() == 401 {
                        "UNAUTHORIZED"
                    } else {
                        "HTTP_ERROR"
                    });
            let msg = body
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Failed to list Aside remote hosts");
            return Err(AsideError::remote_unavailable(code, msg));
        }
        let hosts: Vec<RemoteHostInfo> = body
            .get("hosts")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();

        if let Some(pref) = self.preferred_host.as_deref()
            && pref != "local"
            && pref != "remote"
        {
            if let Some(found) = hosts.iter().find(|h| {
                h.id == pref
                    || h.device_name
                        .as_deref()
                        .is_some_and(|n| n.eq_ignore_ascii_case(pref))
            }) {
                if !found.remote_control_enabled {
                    return Err(AsideError::remote_unavailable(
                        "HOST_DISABLED",
                        "Remote Control is disabled on the configured Aside host.",
                    ));
                }
                if !found.online {
                    return Err(AsideError::remote_unavailable(
                        "HOST_OFFLINE",
                        "The configured Aside host is currently offline.",
                    ));
                }
                return Ok(found.id.clone());
            }
            return Err(AsideError::remote_unavailable(
                "HOST_FORBIDDEN",
                format!("Configured Aside host '{pref}' was not found."),
            ));
        }

        let online: Vec<&RemoteHostInfo> = hosts
            .iter()
            .filter(|h| h.online && h.remote_control_enabled)
            .collect();
        if let Some(first) = online.first() {
            return Ok(first.id.clone());
        }
        Err(AsideError::remote_unavailable(
            "NO_ONLINE_HOST",
            "No online Aside host with Remote Control enabled was found.",
        ))
    }

    /// Invoke an allowlisted Remote Control tRPC procedure.
    pub async fn trpc_call(
        &self,
        host_id: &str,
        procedure: &str,
        input: Value,
    ) -> Result<Value, AsideError> {
        let url = format!("{}/remote/hosts/{host_id}/trpc/{procedure}", self.api_url);
        let resp = self
            .http
            .post(&url)
            .bearer_auth(self.token.as_str())
            .json(&input)
            .send()
            .await
            .map_err(|e| AsideError::remote_unavailable("NETWORK", e.to_string()))?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let code = body
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("TRPC_ERROR");
            let msg = body
                .get("error")
                .or_else(|| body.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Remote Control RPC error");
            if matches!(
                code,
                "PAYMENT_REQUIRED"
                    | "HOST_DISABLED"
                    | "HOST_OFFLINE"
                    | "HOST_FORBIDDEN"
                    | "UNAUTHORIZED"
            ) {
                return Err(AsideError::remote_unavailable(code, msg));
            }
            return Err(AsideError::classify(msg));
        }
        Ok(body.get("result").cloned().unwrap_or(body))
    }

    /// Probe live dynamic models and billing usage over official Remote Control.
    pub async fn probe_catalog(&self) -> Result<(String, AsideCatalog), AsideError> {
        let host_id = self.discover_host_id().await?;
        let (models_res, usage) = tokio::join!(
            self.trpc_call(&host_id, "models.listAvailable", json!({})),
            self.fetch_usage()
        );
        let models_val = models_res?;
        let models_slice = models_val.as_array().map(Vec::as_slice).unwrap_or(&[]);
        let catalog = AsideCatalog::from_remote_models(models_slice, usage);
        Ok((host_id, catalog))
    }

    /// Resolve a thread `cwd` against Aside's registered projects (`projects.list`),
    /// returning `(matched_project_id, working_dirs)` for `sessions.create`.
    pub async fn resolve_cwd_binding(
        &self,
        host_id: &str,
        cwd: &str,
    ) -> (Option<String>, Vec<String>) {
        let trimmed = cwd.trim();
        if trimmed.is_empty() {
            return (None, Vec::new());
        }
        let working_dirs = vec![trimmed.to_owned()];
        let Ok(raw) = self.trpc_call(host_id, "projects.list", json!({})).await else {
            return (None, working_dirs);
        };
        let projects: Vec<AsideProjectInfo> = serde_json::from_value(raw).unwrap_or_default();
        let target_canon = canonical_or_plain(trimmed);
        let matched = projects
            .into_iter()
            .find(|p| canonical_or_plain(&p.workspace_path) == target_canon)
            .map(|p| p.id);
        (matched, working_dirs)
    }

    /// Create an Aside session bound to `projectId` (when matched) and `runtimeConfig.workingDirs`.
    pub async fn create_session(
        &self,
        host_id: &str,
        project_id: Option<&str>,
        working_dirs: &[String],
        selection: &SessionSelection,
    ) -> Result<String, AsideError> {
        let mut input = Map::new();
        if let Some(pid) = project_id {
            input.insert("projectId".to_owned(), json!(pid));
        }
        input.insert(
            "permissionMode".to_owned(),
            json!(if selection.mode == MODE_GUARD {
                MODE_GUARD
            } else {
                MODE_FULL_ACCESS
            }),
        );
        if let Some(model_obj) = build_remote_model_selection(selection) {
            input.insert("model".to_owned(), model_obj);
        }
        let mut runtime_cfg = Map::new();
        if !working_dirs.is_empty() {
            runtime_cfg.insert("workingDirs".to_owned(), json!(working_dirs));
        }
        if selection.effort == EFFORT_ULTRABROWSE {
            runtime_cfg.insert("proactiveMode".to_owned(), json!(true));
        }
        if !runtime_cfg.is_empty() {
            input.insert("runtimeConfig".to_owned(), Value::Object(runtime_cfg));
        }
        let session = self
            .trpc_call(host_id, "sessions.create", Value::Object(input))
            .await?;
        session
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| AsideError::internal("sessions.create response omitted session id"))
    }

    /// Update an existing Aside session in-place between turns (model, effort, speed, mode, workingDirs).
    pub async fn update_session(
        &self,
        host_id: &str,
        session_id: &str,
        selection: &SessionSelection,
        working_dirs: Option<&[String]>,
    ) -> Result<(), AsideError> {
        let mut input = Map::new();
        input.insert("sessionId".to_owned(), json!(session_id));
        input.insert(
            "permissionMode".to_owned(),
            json!(if selection.mode == MODE_GUARD {
                MODE_GUARD
            } else {
                MODE_FULL_ACCESS
            }),
        );
        if let Some(model_obj) = build_remote_model_selection(selection) {
            input.insert("model".to_owned(), model_obj);
        }
        let mut runtime_cfg = Map::new();
        runtime_cfg.insert(
            "proactiveMode".to_owned(),
            json!(selection.effort == EFFORT_ULTRABROWSE),
        );
        if let Some(dirs) = working_dirs
            && !dirs.is_empty()
        {
            runtime_cfg.insert("workingDirs".to_owned(), json!(dirs));
        }
        input.insert("runtimeConfig".to_owned(), Value::Object(runtime_cfg));
        self.trpc_call(host_id, "sessions.update", Value::Object(input))
            .await
            .map(|_| ())
    }

    pub async fn get_session(&self, host_id: &str, session_id: &str) -> Result<Value, AsideError> {
        self.trpc_call(host_id, "sessions.get", json!({ "sessionId": session_id }))
            .await
    }

    pub async fn interrupt_session(
        &self,
        host_id: &str,
        session_id: &str,
    ) -> Result<(), AsideError> {
        self.trpc_call(
            host_id,
            "sessions.interrupt",
            json!({ "sessionId": session_id }),
        )
        .await
        .map(|_| ())
    }

    pub async fn archive_session(&self, host_id: &str, session_id: &str) -> Result<(), AsideError> {
        self.trpc_call(
            host_id,
            "sessions.archive",
            json!({ "sessionId": session_id }),
        )
        .await
        .map(|_| ())
    }

    pub async fn resolve_suspension(
        &self,
        host_id: &str,
        session_id: &str,
        tool_call_id: &str,
        suspension_id: Option<&str>,
        request_id: Option<&str>,
        response: Value,
    ) -> Result<(), AsideError> {
        let mut body = Map::new();
        body.insert("sessionId".to_owned(), json!(session_id));
        body.insert("toolCallId".to_owned(), json!(tool_call_id));
        if let Some(sid) = suspension_id {
            body.insert("suspensionId".to_owned(), json!(sid));
        }
        if let Some(rid) = request_id {
            body.insert("requestId".to_owned(), json!(rid));
        }
        body.insert("response".to_owned(), response);
        self.trpc_call(host_id, "sessions.resolveSuspension", Value::Object(body))
            .await
            .map(|_| ())
    }

    pub async fn reject_suspension(
        &self,
        host_id: &str,
        session_id: &str,
        tool_call_id: &str,
        suspension_id: Option<&str>,
        request_id: Option<&str>,
        error: &str,
    ) -> Result<(), AsideError> {
        let mut body = Map::new();
        body.insert("sessionId".to_owned(), json!(session_id));
        body.insert("toolCallId".to_owned(), json!(tool_call_id));
        if let Some(sid) = suspension_id {
            body.insert("suspensionId".to_owned(), json!(sid));
        }
        if let Some(rid) = request_id {
            body.insert("requestId".to_owned(), json!(rid));
        }
        body.insert("error".to_owned(), json!(error));
        self.trpc_call(host_id, "sessions.rejectSuspension", Value::Object(body))
            .await
            .map(|_| ())
    }

    fn bayside_ws_url(&self, host_id: &str, session_id: &str) -> Result<String, AsideError> {
        let mut parsed = Url::parse(&self.api_url)
            .map_err(|e| AsideError::internal(format!("invalid ASIDE_API_URL: {e}")))?;
        let ws_scheme = match parsed.scheme() {
            "https" => "wss",
            "http" => "ws",
            other => other,
        }
        .to_owned();
        parsed
            .set_scheme(&ws_scheme)
            .map_err(|_| AsideError::internal("failed converting ASIDE_API_URL scheme to ws"))?;
        parsed.set_path(&format!(
            "/remote/hosts/{host_id}/bayside/sessions/{session_id}"
        ));
        parsed
            .query_pairs_mut()
            .append_pair("token", self.token.as_str());
        Ok(parsed.to_string())
    }

    /// Stream one turn over `/bayside/sessions/:sessionId` with structured text/thinking/tool deltas
    /// and interactive suspension handling.
    pub async fn run_streaming_turn(
        &self,
        req: RemoteTurnRequest<'_>,
    ) -> Result<(String, String), AsideError> {
        let RemoteTurnRequest {
            host_id,
            acp_session_id,
            aside_session_id,
            prompt,
            mut cancel_rx,
            updates_tx,
            suspensions_tx,
        } = req;
        let ws_url = self.bayside_ws_url(host_id, aside_session_id)?;
        let (ws_stream, _) = tokio_tungstenite::connect_async(&ws_url)
            .await
            .map_err(|e| AsideError::offline(sanitize_error_text(&e.to_string())))?;
        let (mut sink, mut stream) = ws_stream.split();

        let send_json = |val: Value| Message::Text(val.to_string().into());
        sink.send(send_json(json!({ "op": "open" })))
            .await
            .map_err(|e| AsideError::offline(sanitize_error_text(&e.to_string())))?;

        let submit_id = uuid::Uuid::new_v4().to_string();
        let ts = crate::state::now_epoch_ms();
        sink.send(send_json(json!({
            "op": "submit",
            "requestId": submit_id,
            "mode": "prompt",
            "message": {
                "role": "user",
                "content": [{ "type": "text", "text": prompt }],
                "timestamp": ts
            }
        })))
        .await
        .map_err(|e| AsideError::offline(sanitize_error_text(&e.to_string())))?;

        let mut assistant_text = String::new();
        let mut tool_calls: HashMap<String, (String, String)> = HashMap::new();
        let mut active_suspension_key: Option<String> = None;

        loop {
            tokio::select! {
                _ = wait_cancel(&mut cancel_rx) => {
                    let _ = sink.send(send_json(json!({
                        "op": "stop",
                        "requestId": uuid::Uuid::new_v4().to_string()
                    }))).await;
                    let _ = self.interrupt_session(host_id, aside_session_id).await;
                    return Ok((assistant_text, "cancelled".to_owned()));
                }
                next_msg = stream.next() => {
                    let Some(frame_res) = next_msg else {
                        break;
                    };
                    let msg = frame_res.map_err(|e| AsideError::offline(sanitize_error_text(&e.to_string())))?;
                    let Message::Text(raw_text) = msg else {
                        if matches!(msg, Message::Close(_)) {
                            break;
                        }
                        continue;
                    };
                    let Ok(frame) = serde_json::from_str::<Value>(&raw_text) else {
                        continue;
                    };
                    let frame_type = frame.get("t").and_then(Value::as_str).unwrap_or_default();
                    match frame_type {
                        "ack" => {
                            if frame.get("requestId").and_then(Value::as_str) == Some(submit_id.as_str())
                                && let Some(err) = frame.get("error").and_then(Value::as_str)
                            {
                                return Err(AsideError::classify(err));
                            }
                        }
                        "draft" => {
                            handle_draft_frame(&frame, &mut assistant_text, &mut tool_calls, &updates_tx);
                        }
                        "event" => {
                            if let Some(ev) = frame.get("event") {
                                let kind = ev.get("kind").and_then(Value::as_str).unwrap_or_default();
                                match kind {
                                    "message" => {
                                        handle_committed_message(ev, &mut assistant_text, &updates_tx);
                                    }
                                    "park" => {
                                        self.handle_suspension_event(
                                            host_id,
                                            acp_session_id,
                                            aside_session_id,
                                            &mut active_suspension_key,
                                            &suspensions_tx,
                                        ).await;
                                    }
                                    "wake" => {
                                        active_suspension_key = None;
                                    }
                                    "turnEnd" => {
                                        let status = ev.get("status").and_then(Value::as_str).unwrap_or("completed");
                                        if status == "failed" {
                                            let reason = ev
                                                .get("reason")
                                                .and_then(Value::as_str)
                                                .unwrap_or("Aside turn failed");
                                            return Err(AsideError::classify(reason));
                                        }
                                        let stop_reason = if status == "stopped" {
                                            "cancelled"
                                        } else {
                                            "end_turn"
                                        };
                                        return Ok((assistant_text, stop_reason.to_owned()));
                                    }
                                    _ => {}
                                }
                            }
                        }
                        "session"
                            if frame.pointer("/session/status").and_then(Value::as_str)
                                == Some("suspended") =>
                        {
                            self.handle_suspension_event(
                                host_id,
                                acp_session_id,
                                aside_session_id,
                                &mut active_suspension_key,
                                &suspensions_tx,
                            )
                            .await;
                        }
                        _ => {}
                    }
                }
            }
        }

        Ok((assistant_text, "end_turn".to_owned()))
    }

    async fn handle_suspension_event(
        &self,
        host_id: &str,
        acp_session_id: &str,
        aside_session_id: &str,
        active_key: &mut Option<String>,
        suspensions_tx: &mpsc::UnboundedSender<SuspensionRequest>,
    ) {
        let Ok(session) = self.get_session(host_id, aside_session_id).await else {
            return;
        };
        let Some(susp) = session.get("suspension").filter(|v| v.is_object()) else {
            return;
        };
        let tool_call_id = susp
            .get("toolCallId")
            .and_then(Value::as_str)
            .unwrap_or("suspension")
            .to_owned();
        let suspension_id = susp
            .get("suspensionId")
            .or_else(|| susp.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let request_id = susp
            .get("requestId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let dedup_key = format!(
            "{}:{}",
            tool_call_id,
            suspension_id.as_deref().unwrap_or("")
        );
        if active_key.as_deref() == Some(dedup_key.as_str()) {
            return;
        }
        *active_key = Some(dedup_key);

        let kind = susp
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("approval");
        match kind {
            "ask-user-question" => {
                let questions = susp
                    .get("questions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let message = susp
                    .get("message")
                    .or_else(|| susp.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("Aside needs your input")
                    .to_owned();
                let (reply_tx, reply_rx) = oneshot::channel();
                if suspensions_tx
                    .send(SuspensionRequest::Question {
                        session_id: acp_session_id.to_owned(),
                        message,
                        questions,
                        reply: reply_tx,
                    })
                    .is_err()
                {
                    return;
                }
                if let Ok(Some(answers)) = reply_rx.await {
                    let _ = self
                        .resolve_suspension(
                            host_id,
                            aside_session_id,
                            &tool_call_id,
                            suspension_id.as_deref(),
                            request_id.as_deref(),
                            json!({ "answers": answers }),
                        )
                        .await;
                } else {
                    let _ = self
                        .reject_suspension(
                            host_id,
                            aside_session_id,
                            &tool_call_id,
                            suspension_id.as_deref(),
                            request_id.as_deref(),
                            "User declined input prompt",
                        )
                        .await;
                }
            }
            "action-confirmation" => {
                let title = susp
                    .get("title")
                    .or_else(|| susp.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Confirm Aside action")
                    .to_owned();
                let (reply_tx, reply_rx) = oneshot::channel();
                if suspensions_tx
                    .send(SuspensionRequest::Permission {
                        session_id: acp_session_id.to_owned(),
                        tool_call_id: tool_call_id.clone(),
                        title,
                        raw_input: susp.clone(),
                        reply: reply_tx,
                    })
                    .is_err()
                {
                    return;
                }
                let decision = reply_rx.await.ok().flatten();
                let confirmed = decision
                    .as_deref()
                    .is_some_and(|id| id == "allow_once" || id == "allow_always");
                let _ = self
                    .resolve_suspension(
                        host_id,
                        aside_session_id,
                        &tool_call_id,
                        suspension_id.as_deref(),
                        request_id.as_deref(),
                        json!({ "verdict": if confirmed { "confirm" } else { "cancel" } }),
                    )
                    .await;
            }
            _ => {
                let title = susp
                    .get("title")
                    .or_else(|| susp.get("toolName"))
                    .or_else(|| susp.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Allow Aside tool action")
                    .to_owned();
                let (reply_tx, reply_rx) = oneshot::channel();
                if suspensions_tx
                    .send(SuspensionRequest::Permission {
                        session_id: acp_session_id.to_owned(),
                        tool_call_id: tool_call_id.clone(),
                        title,
                        raw_input: susp.clone(),
                        reply: reply_tx,
                    })
                    .is_err()
                {
                    return;
                }
                let decision = reply_rx.await.ok().flatten();
                let (verdict, always) = match decision.as_deref() {
                    Some("allow_always") => ("allow", true),
                    Some("allow_once") => ("allow", false),
                    _ => ("deny", false),
                };
                // Keep `account: false` so native suspensions remain permitted over Remote Control.
                let _ = self
                    .resolve_suspension(
                        host_id,
                        aside_session_id,
                        &tool_call_id,
                        suspension_id.as_deref(),
                        request_id.as_deref(),
                        json!({ "verdict": verdict, "always": always, "account": false }),
                    )
                    .await;
            }
        }
    }
}

fn handle_draft_frame(
    frame: &Value,
    assistant_text: &mut String,
    tool_calls: &mut HashMap<String, (String, String)>,
    updates_tx: &mpsc::UnboundedSender<Value>,
) {
    let channel = frame
        .get("channel")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let op = frame.get("op").and_then(Value::as_str).unwrap_or_default();
    if channel.ends_with(":text") && op == "append" {
        if let Some(chunk) = frame.get("chunk").and_then(Value::as_str) {
            assistant_text.push_str(chunk);
            let _ = updates_tx.send(json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": chunk }
            }));
        }
    } else if channel.ends_with(":thinking") && op == "append" {
        if let Some(chunk) = frame.get("chunk").and_then(Value::as_str) {
            let _ = updates_tx.send(json!({
                "sessionUpdate": "agent_thought_chunk",
                "content": { "type": "text", "text": chunk }
            }));
        }
    } else if channel.ends_with(":toolCall") && op == "replace" {
        if let Some(val) = frame.get("value")
            && let Some(id) = val.get("id").and_then(Value::as_str)
        {
            let name = val
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_owned();
            tool_calls.insert(channel.to_owned(), (id.to_owned(), name.clone()));
            let _ = updates_tx.send(json!({
                "sessionUpdate": "tool_call",
                "toolCallId": id,
                "title": name,
                "kind": tool_kind_for_name(&name),
                "status": "in_progress"
            }));
        }
    } else if let Some(key) = frame.get("key").and_then(Value::as_str)
        && let Some(tool_id) = key.strip_prefix("call:")
        && let Some(val) = frame.get("value")
    {
        let text = extract_tool_content_text(val);
        if !text.is_empty() {
            let _ = updates_tx.send(json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": tool_id,
                "status": "in_progress",
                "content": [{
                    "type": "content",
                    "content": { "type": "text", "text": text }
                }]
            }));
        }
    }
}

fn handle_committed_message(
    ev: &Value,
    assistant_text: &mut String,
    updates_tx: &mpsc::UnboundedSender<Value>,
) {
    let Some(msg) = ev.get("message") else {
        return;
    };
    let role = msg.get("role").and_then(Value::as_str).unwrap_or_default();
    if role == "toolResult" {
        if let Some(id) = msg.get("toolCallId").and_then(Value::as_str) {
            let is_err = msg.get("isError").and_then(Value::as_bool).unwrap_or(false);
            let text = extract_tool_content_text(msg);
            let _ = updates_tx.send(json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": id,
                "status": if is_err { "failed" } else { "completed" },
                "content": [{
                    "type": "content",
                    "content": { "type": "text", "text": text }
                }]
            }));
        }
    } else if role == "assistant" && assistant_text.is_empty() {
        // If the server sent only committed content without draft deltas, emit it now.
        if let Some(blocks) = msg.get("content").and_then(Value::as_array) {
            for block in blocks {
                if block.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(t) = block.get("text").and_then(Value::as_str)
                {
                    assistant_text.push_str(t);
                    let _ = updates_tx.send(json!({
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": t }
                    }));
                }
            }
        }
    }
}

fn extract_tool_content_text(value: &Value) -> String {
    if let Some(s) = value.as_str() {
        return s.to_owned();
    }
    if let Some(arr) = value.get("content").and_then(Value::as_array) {
        let parts: Vec<&str> = arr
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect();
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    value
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_default()
}

pub fn build_remote_model_selection(selection: &SessionSelection) -> Option<Value> {
    let (provider, model_id) = split_provider_model(&selection.model)?;
    let thinking_level = if selection.effort == EFFORT_ULTRABROWSE {
        "max"
    } else {
        selection.effort.as_str()
    };
    let speed = if selection.speed.eq_ignore_ascii_case("default") || selection.speed.is_empty() {
        SPEED_STANDARD
    } else {
        selection.speed.as_str()
    };
    Some(json!({
        "provider": provider,
        "modelId": model_id,
        "thinkingLevel": thinking_level,
        "speed": speed
    }))
}

fn canonical_or_plain(path: &str) -> String {
    std::fs::canonicalize(Path::new(path))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.trim_end_matches('/').to_owned())
}

async fn wait_cancel(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_ultrabrowse_and_speed_to_remote_model_selection() {
        let sel = SessionSelection {
            model: "opencodex/gpt-6.1-terra".to_owned(),
            effort: "ultrabrowse".to_owned(),
            speed: "ultrafast".to_owned(),
            mode: "full-access".to_owned(),
        };
        let wire = build_remote_model_selection(&sel).expect("wire model");
        assert_eq!(wire["provider"], "opencodex");
        assert_eq!(wire["modelId"], "gpt-6.1-terra");
        assert_eq!(wire["thinkingLevel"], "max");
        assert_eq!(wire["speed"], "ultrafast");
    }
}
