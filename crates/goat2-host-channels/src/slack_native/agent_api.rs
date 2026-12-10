//! Agent and Assistant surfaces of the Slack Web API (`apps/engine-helper/src/slack/agentApi.ts`):
//! `agents.sessions.setStatus` / `.rename` (with the legacy `assistant.threads.setTitle`
//! fallback), `assistant.threads.setStatus` / `.setSuggestedPrompts`, and native streaming
//! (`chat.startStream` / `appendStream` / `stopStream`). Requests are validated first.

use serde_json::{Map, Value, json};

use super::error::{SlackError, is_native_unavailable};
use super::validate::{is_slack_id, is_slack_ts, utf16_len};
use super::web_api::{
    ApiCtx, Body, Customize, HttpMethod, optional_slack_id, optional_ts, require_slack_id,
    require_text, require_ts,
};

const MAX_TITLE_CHARS: usize = 200;
const MAX_ASSISTANT_STATUS_CHARS: usize = 255;
const MAX_LOADING_MESSAGES: usize = 10;
const MAX_LOADING_MESSAGE_CHARS: usize = 200;
const MAX_SUGGESTED_PROMPTS: usize = 4;
const MAX_STREAM_CHUNKS: usize = 100;
/// A native Slack stream stays open at most 10 minutes.
pub const SLACK_STREAM_MAX_LIFETIME_MS: u64 = 10 * 60_000;
/// Lifecycle values of `agents.sessions.setStatus` / `chat.stopStream`.
pub const AGENT_SESSION_STATUSES: [&str; 4] = ["processing", "active", "suspended", "closed"];

fn s(value: &str) -> Value {
    json!(value)
}

/// Stream content: markdown text or Block Kit chunks, never both.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StreamContent {
    pub markdown_text: Option<String>,
    pub chunks: Option<Vec<Value>>,
}

impl StreamContent {
    /// `streamContent` of agentApi.ts: the Slack fields, or none when `optional` and empty.
    fn fields(&self, method: &str, optional: bool) -> Result<Map<String, Value>, SlackError> {
        match (&self.markdown_text, &self.chunks) {
            (Some(_), Some(_)) => Err(SlackError::validation(format!(
                "{method}: send markdownText or chunks, never both"
            ))),
            (None, None) if optional => Ok(Map::new()),
            (None, None) => Err(SlackError::validation(format!(
                "{method}: markdownText or chunks is required"
            ))),
            (Some(text), None) => {
                let text = require_text("markdownText", Some(&s(text)), None)?;
                Ok(Body::new().put("markdown_text", text).into_map())
            }
            (None, Some(chunks)) => {
                if chunks.is_empty() || chunks.len() > MAX_STREAM_CHUNKS {
                    return Err(SlackError::validation(format!(
                        "chunks must hold 1-{MAX_STREAM_CHUNKS} chunks"
                    )));
                }
                let typed = chunks.iter().all(|chunk| {
                    chunk
                        .get("type")
                        .and_then(Value::as_str)
                        .is_some_and(|t| !t.is_empty())
                        && chunk.is_object()
                });
                if !typed {
                    return Err(SlackError::validation(
                        "every chunks entry needs a string type",
                    ));
                }
                Ok(Body::new().put("chunks", chunks.clone()).into_map())
            }
        }
    }
}

fn check_status(field: &str, status: &str) -> Result<(), SlackError> {
    if AGENT_SESSION_STATUSES.contains(&status) {
        Ok(())
    } else {
        Err(SlackError::validation(format!(
            "{field} must be one of {}",
            AGENT_SESSION_STATUSES.join(", ")
        )))
    }
}

/// `SlackAgentSetStatusParams`.
#[derive(Debug, Clone, Default)]
pub struct AgentStatus {
    pub channel_id: String,
    pub thread_ts: Option<String>,
    pub status: String,
    pub title: Option<String>,
    pub initiator_user_id: Option<String>,
    pub customize: Customize,
}

/// `agents.sessions.setStatus`.
pub async fn agent_set_status(ctx: &ApiCtx, p: &AgentStatus) -> Result<(), SlackError> {
    let channel = require_slack_id("channelId", Some(&s(&p.channel_id)))?;
    check_status("status", &p.status)?;
    let title = p
        .title
        .as_deref()
        .map(|t| require_text("title", Some(&s(t)), Some(MAX_TITLE_CHARS)))
        .transpose()?;
    let body = Body::new()
        .put("channel_id", channel.as_str())
        .opt(
            "thread_ts",
            optional_ts("threadTs", p.thread_ts.as_deref().map(s).as_ref())?,
        )
        .put("status", p.status.as_str())
        .opt("title", title)
        .opt(
            "initiator_user_id",
            optional_slack_id(
                "initiatorUserId",
                p.initiator_user_id.as_deref().map(s).as_ref(),
            )?,
        )
        .extend(p.customize.fields()?);
    ctx.call(
        "agents.sessions.setStatus",
        body.into_map(),
        HttpMethod::Post,
        Some(&channel),
    )
    .await
    .map(|_| ())
}

/// `SlackAssistantSetStatusParams`.
#[derive(Debug, Clone, Default)]
pub struct AssistantStatus {
    pub channel_id: String,
    pub thread_ts: String,
    pub status: String,
    pub loading_messages: Option<Vec<String>>,
    pub customize: Customize,
}

/// `assistant.threads.setStatus`; a thread is required (without one Slack opens a new thread).
pub async fn assistant_set_status(ctx: &ApiCtx, p: &AssistantStatus) -> Result<(), SlackError> {
    let channel = require_slack_id("channelId", Some(&s(&p.channel_id)))?;
    let thread_ts = require_ts("threadTs", Some(&s(&p.thread_ts)))?;
    if utf16_len(&p.status) > MAX_ASSISTANT_STATUS_CHARS {
        return Err(SlackError::validation(format!(
            "status must be a string of at most {MAX_ASSISTANT_STATUS_CHARS} characters"
        )));
    }
    let loading = match &p.loading_messages {
        None => None,
        Some(lines) if lines.is_empty() || lines.len() > MAX_LOADING_MESSAGES => {
            return Err(SlackError::validation(format!(
                "loadingMessages must hold 1-{MAX_LOADING_MESSAGES} strings"
            )));
        }
        Some(lines) => Some(
            lines
                .iter()
                .map(|line| {
                    require_text(
                        "loadingMessages[]",
                        Some(&s(line)),
                        Some(MAX_LOADING_MESSAGE_CHARS),
                    )
                })
                .collect::<Result<Vec<_>, _>>()?,
        ),
    };
    let body = Body::new()
        .put("channel_id", channel.as_str())
        .put("thread_ts", thread_ts)
        .put("status", p.status.as_str())
        .opt("loading_messages", loading)
        .extend(p.customize.fields()?);
    ctx.call(
        "assistant.threads.setStatus",
        body.into_map(),
        HttpMethod::Post,
        Some(&channel),
    )
    .await
    .map(|_| ())
}

/// `assistant.threads.setSuggestedPrompts` with 1-4 prompts (`title`, `message` pairs).
pub async fn set_suggested_prompts(
    ctx: &ApiCtx,
    channel_id: &str,
    prompts: &[(String, String)],
    title: Option<&str>,
    thread_ts: Option<&str>,
) -> Result<(), SlackError> {
    let channel = require_slack_id("channelId", Some(&s(channel_id)))?;
    if prompts.is_empty() || prompts.len() > MAX_SUGGESTED_PROMPTS {
        return Err(SlackError::validation(format!(
            "prompts must hold 1-{MAX_SUGGESTED_PROMPTS} entries"
        )));
    }
    let prompts = prompts
        .iter()
        .map(|(title, message)| {
            Ok(json!({
                "title": require_text("prompts[].title", Some(&s(title)), None)?,
                "message": require_text("prompts[].message", Some(&s(message)), None)?,
            }))
        })
        .collect::<Result<Vec<_>, SlackError>>()?;
    let body = Body::new()
        .put("channel_id", channel.as_str())
        .put("prompts", prompts)
        .opt(
            "title",
            title
                .map(|t| require_text("title", Some(&s(t)), None))
                .transpose()?,
        )
        .opt(
            "thread_ts",
            optional_ts("threadTs", thread_ts.map(s).as_ref())?,
        );
    ctx.call(
        "assistant.threads.setSuggestedPrompts",
        body.into_map(),
        HttpMethod::Post,
        Some(&channel),
    )
    .await
    .map(|_| ())
}

/// `callSlackRenameSession`: `agents.sessions.rename`, or `assistant.threads.setTitle` once
/// when the agent method is unavailable here and a thread is known. Answers which method ran.
pub async fn rename_session(
    ctx: &ApiCtx,
    channel_id: &str,
    thread_ts: Option<&str>,
    title: &str,
) -> Result<&'static str, SlackError> {
    let channel = require_slack_id("channelId", Some(&s(channel_id)))?;
    let thread_ts = optional_ts("threadTs", thread_ts.map(s).as_ref())?;
    let title = require_text("title", Some(&s(title)), Some(MAX_TITLE_CHARS))?;
    let body = Body::new()
        .put("channel_id", channel.as_str())
        .opt("thread_ts", thread_ts.clone())
        .put("title", title.as_str());
    match ctx
        .call(
            "agents.sessions.rename",
            body.clone().into_map(),
            HttpMethod::Post,
            Some(&channel),
        )
        .await
    {
        Ok(_) => return Ok("agents.sessions.rename"),
        Err(error) if !is_native_unavailable(&error) || thread_ts.is_none() => return Err(error),
        Err(_) => {}
    }
    ctx.call(
        "assistant.threads.setTitle",
        body.into_map(),
        HttpMethod::Post,
        Some(&channel),
    )
    .await?;
    Ok("assistant.threads.setTitle")
}

/// `SlackStartStreamParams`.
#[derive(Debug, Clone, Default)]
pub struct StartStream {
    pub channel: String,
    pub thread_ts: String,
    pub recipient_team_id: Option<String>,
    pub recipient_user_id: Option<String>,
    pub content: StreamContent,
    pub task_display_mode: Option<String>,
    pub customize: Customize,
}

/// `chat.startStream`: answers the stream's channel and ts.
pub async fn start_stream(ctx: &ApiCtx, p: &StartStream) -> Result<(String, String), SlackError> {
    let channel = require_slack_id("channel", Some(&s(&p.channel)))?;
    let thread_ts = require_ts("threadTs", Some(&s(&p.thread_ts)))?;
    let mut body = Body::new()
        .put("channel", channel.as_str())
        .put("thread_ts", thread_ts);
    // Recipients are required outside app DMs and dropped in DMs (`D…` channels).
    if !channel.starts_with('D') {
        let (Some(team), Some(user)) = (&p.recipient_team_id, &p.recipient_user_id) else {
            return Err(SlackError::validation(
                "chat.startStream outside a DM needs recipientTeamId and recipientUserId",
            ));
        };
        body = body
            .put(
                "recipient_team_id",
                require_slack_id("recipientTeamId", Some(&s(team)))?,
            )
            .put(
                "recipient_user_id",
                require_slack_id("recipientUserId", Some(&s(user)))?,
            );
    }
    if let Some(mode) = &p.task_display_mode
        && mode != "timeline"
        && mode != "plan"
    {
        return Err(SlackError::validation(
            "taskDisplayMode must be timeline or plan",
        ));
    }
    let body = body
        .extend(p.content.fields("chat.startStream", true)?)
        .opt("task_display_mode", p.task_display_mode.clone())
        .extend(p.customize.fields()?);
    let record = ctx
        .call(
            "chat.startStream",
            body.into_map(),
            HttpMethod::Post,
            Some(&channel),
        )
        .await?;
    let ts = record.get("ts").and_then(Value::as_str).unwrap_or_default();
    if !is_slack_ts(ts) {
        return Err(SlackError::api(
            "chat.startStream",
            "invalid_response",
            "chat.startStream returned no ts",
            None,
        ));
    }
    let answered = record
        .get("channel")
        .and_then(Value::as_str)
        .filter(|c| is_slack_id(c))
        .map_or(channel, str::to_owned);
    Ok((answered, ts.to_owned()))
}

/// `chat.appendStream`.
pub async fn append_stream(
    ctx: &ApiCtx,
    channel: &str,
    ts: &str,
    content: &StreamContent,
) -> Result<(), SlackError> {
    let channel = require_slack_id("channel", Some(&s(channel)))?;
    let body = Body::new()
        .put("channel", channel)
        .put("ts", require_ts("ts", Some(&s(ts)))?)
        .extend(content.fields("chat.appendStream", false)?);
    ctx.call("chat.appendStream", body.into_map(), HttpMethod::Post, None)
        .await
        .map(|_| ())
}

/// `SlackStopStreamParams`.
#[derive(Debug, Clone, Default)]
pub struct StopStream {
    pub channel: String,
    pub ts: String,
    pub content: StreamContent,
    pub blocks: Option<Vec<Value>>,
    pub metadata: Option<Map<String, Value>>,
    pub session_status: Option<String>,
}

/// `chat.stopStream`.
pub async fn stop_stream(ctx: &ApiCtx, p: &StopStream) -> Result<(), SlackError> {
    let channel = require_slack_id("channel", Some(&s(&p.channel)))?;
    if let Some(status) = &p.session_status {
        check_status("sessionStatus", status)?;
    }
    let body = Body::new()
        .put("channel", channel)
        .put("ts", require_ts("ts", Some(&s(&p.ts)))?)
        .extend(p.content.fields("chat.stopStream", true)?)
        .opt("blocks", p.blocks.clone())
        .opt("metadata", p.metadata.clone().map(Value::Object))
        .opt("session_status", p.session_status.clone());
    ctx.call("chat.stopStream", body.into_map(), HttpMethod::Post, None)
        .await
        .map(|_| ())
}
