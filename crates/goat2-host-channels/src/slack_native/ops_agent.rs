//! The agent-surface `slack/*` methods of `apps/engine-helper/src/slack/ipc.ts`: status (with
//! the reaction fallback), suggested prompts, session rename, reactions, native streams with their
//! 10-minute and content-mode checks, and `chat.update`. They take a ready Web API context, so a Socket Mode
//! connection and a one-click one answer them alike.

use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};

use super::agent_api::{
    AgentStatus, AssistantStatus, StartStream, StopStream, agent_set_status, append_stream,
    assistant_set_status, rename_session, set_suggested_prompts, start_stream, stop_stream,
};
use super::error::{IpcCode, IpcError, is_native_unavailable};
use super::messages::{react, update_message};
use super::params::{Params, customize, opt_records, opt_str, req_str, stream_content, strings};
use super::sidecar::now_ms;
use super::streams::{StreamCheck, StreamMode, StreamRegistry};
use super::web_api::ApiCtx;

/// The methods [dispatch_agent] answers.
pub(crate) const AGENT_METHODS: [&str; 8] = [
    "slack/set_status",
    "slack/set_suggested_prompts",
    "slack/rename_session",
    "slack/react",
    "slack/stream_start",
    "slack/stream_append",
    "slack/stream_stop",
    "slack/update_message",
];

/// A connection's Web API context, under its lease, and its open streams.
pub(crate) type Leased = (ApiCtx, Arc<Mutex<StreamRegistry>>);

/// One of [AGENT_METHODS]. `lease` is asked once the params are read, so a wrong call is told so whatever the
/// connection's state.
pub(crate) async fn dispatch_agent(
    lease: &(dyn Fn() -> Result<Leased, IpcError> + Sync),
    method: &str,
    params: &Params,
) -> Result<Value, IpcError> {
    let agent = Agent { lease };
    match method {
        "slack/set_status" => agent.set_status(params).await,
        "slack/set_suggested_prompts" => agent.set_suggested_prompts(params).await,
        "slack/rename_session" => agent.rename_session(params).await,
        "slack/react" => dispatch_reaction(&lease()?.0, params).await,
        "slack/stream_start" => agent.stream_start(params).await,
        "slack/stream_append" => agent.stream_append(params).await,
        "slack/stream_stop" => agent.stream_stop(params).await,
        "slack/update_message" => agent.update_message(params).await,
        other => Err(IpcError::bad_request(format!(
            "unknown Slack method {other}"
        ))),
    }
}

fn lock(streams: &Mutex<StreamRegistry>) -> MutexGuard<'_, StreamRegistry> {
    streams.lock().unwrap_or_else(|p| p.into_inner())
}

struct Agent<'a> {
    lease: &'a (dyn Fn() -> Result<Leased, IpcError> + Sync),
}

impl Agent<'_> {
    /// `mode: "agent"` -> `agents.sessions.setStatus`; `mode: "assistant"` ->
    /// `assistant.threads.setStatus` (needs `threadTs`). With `fallbackReaction`, a workspace
    /// without the native method gets that reaction (default `eyes`) instead.
    async fn set_status(&self, params: &Params) -> Result<Value, IpcError> {
        let mode = match params.get("mode").and_then(Value::as_str) {
            Some(mode @ ("agent" | "assistant")) => mode,
            _ => return Err(IpcError::bad_request("mode must be agent or assistant")),
        };
        let channel_id = req_str(params, "channelId")?;
        let thread_ts = opt_str(params, "threadTs");
        let Some(status) = params.get("status").and_then(Value::as_str) else {
            return Err(IpcError::bad_request("status must be a string"));
        };
        let loading = if params.contains_key("loadingMessages") {
            Some(strings(params, "loadingMessages")?)
        } else {
            None
        };
        let title = opt_str(params, "title");
        let initiator = opt_str(params, "initiatorUserId");
        let fallback = match params.get("fallbackReaction").and_then(Value::as_object) {
            Some(raw) => Some((
                req_str(raw, "timestamp")?,
                opt_str(raw, "name").unwrap_or_else(|| "eyes".into()),
            )),
            None => None,
        };
        let looks = customize(params)?;
        let (ctx, _) = (self.lease)()?;
        let native = if mode == "agent" {
            let request = AgentStatus {
                channel_id: channel_id.clone(),
                thread_ts,
                status: status.to_owned(),
                title,
                initiator_user_id: initiator,
                customize: looks,
            };
            agent_set_status(&ctx, &request)
                .await
                .map(|()| "agents.sessions.setStatus")
        } else {
            let Some(thread_ts) = thread_ts else {
                return Err(IpcError::bad_request(
                    "assistant status needs threadTs (without one Slack would open a new thread)",
                ));
            };
            let request = AssistantStatus {
                channel_id: channel_id.clone(),
                thread_ts,
                status: status.to_owned(),
                loading_messages: loading,
                customize: looks,
            };
            assistant_set_status(&ctx, &request)
                .await
                .map(|()| "assistant.threads.setStatus")
        };
        let error = match native {
            Ok(via) => return Ok(json!({ "via": via })),
            Err(error) => error,
        };
        let Some((timestamp, name)) = fallback.filter(|_| is_native_unavailable(&error)) else {
            return Err(error.into());
        };
        let changed = react(&ctx, true, &channel_id, &timestamp, &name).await?;
        Ok(json!({
            "via": "reactions.add",
            "changed": changed,
            "nativeError": error.slack_error().unwrap_or_default(),
        }))
    }

    async fn set_suggested_prompts(&self, params: &Params) -> Result<Value, IpcError> {
        let channel_id = req_str(params, "channelId")?;
        let Some(prompts) = opt_records(params, "prompts")? else {
            return Err(IpcError::bad_request("prompts is required"));
        };
        let title = opt_str(params, "title");
        let thread_ts = opt_str(params, "threadTs");
        let text = |prompt: &Value, key: &str| {
            prompt
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let pairs: Vec<(String, String)> = prompts
            .iter()
            .map(|p| (text(p, "title"), text(p, "message")))
            .collect();
        let (ctx, _) = (self.lease)()?;
        set_suggested_prompts(
            &ctx,
            &channel_id,
            &pairs,
            title.as_deref(),
            thread_ts.as_deref(),
        )
        .await?;
        Ok(json!({ "ok": true }))
    }

    async fn rename_session(&self, params: &Params) -> Result<Value, IpcError> {
        let channel_id = req_str(params, "channelId")?;
        let title = req_str(params, "title")?;
        let thread_ts = opt_str(params, "threadTs");
        let (ctx, _) = (self.lease)()?;
        let via = rename_session(&ctx, &channel_id, thread_ts.as_deref(), &title).await?;
        Ok(json!({ "via": via }))
    }

    async fn stream_start(&self, params: &Params) -> Result<Value, IpcError> {
        let channel = req_str(params, "channelId")?;
        let thread_ts = req_str(params, "threadTs")?;
        let recipient_team_id = opt_str(params, "recipientTeamId");
        let recipient_user_id = opt_str(params, "recipientUserId");
        let (content, mode) = stream_content(params, false)?;
        let task_display_mode = match params.get("taskDisplayMode") {
            None => None,
            Some(Value::String(mode)) if mode == "timeline" || mode == "plan" => Some(mode.clone()),
            Some(_) => {
                return Err(IpcError::bad_request(
                    "taskDisplayMode must be timeline or plan",
                ));
            }
        };
        let looks = customize(params)?;
        let (ctx, streams) = (self.lease)()?;
        let request = StartStream {
            channel,
            thread_ts,
            recipient_team_id,
            recipient_user_id,
            content,
            task_display_mode,
            customize: looks,
        };
        let (channel, ts) = start_stream(&ctx, &request).await?;
        let expires_at_ms = lock(&streams).open(&channel, &ts, mode, now_ms());
        Ok(json!({ "channelId": channel, "ts": ts, "expiresAtMs": expires_at_ms }))
    }

    async fn stream_append(&self, params: &Params) -> Result<Value, IpcError> {
        let channel = req_str(params, "channelId")?;
        let ts = req_str(params, "ts")?;
        let (content, mode) = stream_content(params, true)?;
        let mode = mode.unwrap_or(StreamMode::Markdown);
        let (ctx, streams) = (self.lease)()?;
        let check = lock(&streams).check(&channel, &ts, mode, now_ms());
        match check {
            StreamCheck::Expired { .. } => {
                return Err(IpcError::new(
                    IpcCode::SlackError,
                    "the Slack stream passed its 10-minute limit; start a new message",
                )
                .with_slack_error("stream_expired"));
            }
            StreamCheck::ModeMismatch { mode } => {
                let kind = if mode == StreamMode::Markdown {
                    "markdownText"
                } else {
                    "chunks"
                };
                return Err(IpcError::bad_request(format!(
                    "this stream carries {kind} only"
                )));
            }
            StreamCheck::Unknown | StreamCheck::Open { .. } => {}
        }
        append_stream(&ctx, &channel, &ts, &content).await?;
        // Only an append Slack accepted fixes the stream's mode; a refused one leaves it open.
        lock(&streams).commit_mode(&channel, &ts, mode);
        Ok(match check {
            StreamCheck::Open { expires_at_ms } => {
                json!({ "ok": true, "expiresAtMs": expires_at_ms })
            }
            _ => json!({ "ok": true }),
        })
    }

    async fn stream_stop(&self, params: &Params) -> Result<Value, IpcError> {
        let channel = req_str(params, "channelId")?;
        let ts = req_str(params, "ts")?;
        let (content, _) = stream_content(params, false)?;
        let blocks = opt_records(params, "blocks")?;
        let metadata = match params.get("metadata") {
            None => None,
            Some(Value::Object(map)) => Some(map.clone()),
            Some(_) => return Err(IpcError::bad_request("metadata must be an object")),
        };
        let session_status = opt_str(params, "sessionStatus");
        let (ctx, streams) = (self.lease)()?;
        let expired = lock(&streams).is_expired(&channel, &ts, now_ms());
        let request = StopStream {
            channel: channel.clone(),
            ts: ts.clone(),
            content,
            blocks,
            metadata,
            session_status,
        };
        stop_stream(&ctx, &request).await?;
        // Forget the stream only after Slack stopped it: a failed stop keeps the checks.
        lock(&streams).close(&channel, &ts);
        Ok(json!({ "ok": true, "expired": expired }))
    }

    async fn update_message(&self, params: &Params) -> Result<Value, IpcError> {
        let channel = req_str(params, "channelId")?;
        let ts = req_str(params, "ts")?;
        let text = req_str(params, "text")?;
        let blocks = opt_records(params, "blocks")?;
        let (ctx, _) = (self.lease)()?;
        let (channel, ts) = update_message(&ctx, &channel, &ts, &text, blocks).await?;
        Ok(json!({ "channelId": channel, "ts": ts }))
    }
}

/// Reactions use the same payload and Web API for socket and managed connections.
async fn dispatch_reaction(ctx: &ApiCtx, params: &Params) -> Result<Value, IpcError> {
    let add = match params.get("action").and_then(Value::as_str) {
        Some("add") => true,
        Some("remove") => false,
        _ => return Err(IpcError::bad_request("action must be add or remove")),
    };
    let channel = req_str(params, "channelId")?;
    let timestamp = req_str(params, "timestamp")?;
    let name = req_str(params, "name")?;
    let changed = react(ctx, add, &channel, &timestamp, &name).await?;
    Ok(json!({ "changed": changed }))
}
