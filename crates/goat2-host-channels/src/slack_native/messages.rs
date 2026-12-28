//! Message surfaces of the Slack Web API (`apps/engine-helper/src/slack/messageApi.ts`) and the
//! outbox delivery of one reply (`deliverSlackOutboundMessage` of `handoff.ts`): a Block Kit
//! `markdown` block with a classic mrkdwn fallback, chunked mrkdwn with partial-failure
//! reporting, `chat.update`, idempotent reactions and a page-capped `conversations.list`.

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use serde_json::{Map, Value, json};

use super::error::SlackError;
use super::format::{
    ChunkOptions, DEFAULT_SLACK_CHUNK_CHARS, MAX_SLACK_REPLY_CHUNKS,
    chunk_and_format_slack_message, format_slack_mrkdwn,
};
use super::outbound_text::outbound_text;
use super::routing::ReplyAddress;
use super::validate::{is_emoji_name, is_slack_id, utf16_len};
use super::web_api::{
    ApiCtx, Body, Customize, HttpMethod, optional_ts, require_slack_id, require_text, require_ts,
};

/// Slack's cumulative budget for `markdown` blocks in one message.
pub const SLACK_MARKDOWN_BLOCK_MAX_CHARS: usize = 12_000;
/// Plain `text` fallback sent next to a markdown block.
const MARKDOWN_FALLBACK_TEXT_CHARS: usize = 3_000;
pub const SLACK_LIST_CHANNELS_PAGE_LIMIT: u32 = 200;
pub const SLACK_LIST_CHANNELS_MAX_PAGES: usize = 5;

/// Slack answers to a markdown-block post after which classic mrkdwn is posted instead.
pub const MARKDOWN_FALLBACK_ERRORS: [&str; 4] = [
    "invalid_blocks",
    "invalid_blocks_format",
    "not_allowed",
    "msg_too_long",
];

fn is_markdown_fallback(error: &SlackError) -> Option<String> {
    error
        .slack_error()
        .filter(|code| MARKDOWN_FALLBACK_ERRORS.contains(code))
        .map(str::to_owned)
}

/// UTF-16 length of all `markdown` blocks in `blocks` (`countSlackMarkdownBlockChars`).
pub fn count_markdown_block_chars(blocks: Option<&[Value]>) -> usize {
    blocks
        .unwrap_or_default()
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("markdown"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .map(utf16_len)
        .sum()
}

fn without_markdown_blocks(blocks: &[Value]) -> Vec<Value> {
    blocks
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) != Some("markdown"))
        .cloned()
        .collect()
}

/// The first `max - 1` UTF-16 units of `text` plus an ellipsis, when it is longer than `max`.
fn truncate_fallback_text(text: &str) -> String {
    if utf16_len(text) <= MARKDOWN_FALLBACK_TEXT_CHARS {
        return text.to_owned();
    }
    let mut units = 0;
    let head: String = text
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units < MARKDOWN_FALLBACK_TEXT_CHARS
        })
        .collect();
    format!("{head}…")
}

/// `SlackPostMessageParams`.
#[derive(Debug, Clone)]
pub struct PostParams {
    pub channel: String,
    pub text: String,
    pub thread_ts: Option<String>,
    pub blocks: Option<Vec<Value>>,
    pub use_markdown_block: bool,
    pub format_mrkdwn: bool,
    pub reply_broadcast: Option<bool>,
    pub customize: Customize,
    /// Post classic mrkdwn after a rejected or oversized markdown block; `false` returns the error.
    pub classic_fallback: bool,
}

/// `SlackPostMessageResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct PostResult {
    pub channel: String,
    pub ts: String,
    pub format: &'static str,
    pub markdown_fallback: Option<String>,
}

fn answer_ts(record: &Map<String, Value>) -> String {
    record
        .get("ts")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// `callSlackPostMessage`: one message, as a markdown block when asked and it fits, else
/// classic mrkdwn.
pub async fn post_message(ctx: &ApiCtx, params: &PostParams) -> Result<PostResult, SlackError> {
    let channel = require_slack_id("channel", Some(&json!(params.channel)))?;
    let text = require_text("text", Some(&json!(params.text)), None)?;
    let thread_ts = optional_ts(
        "threadTs",
        params.thread_ts.as_ref().map(|t| json!(t)).as_ref(),
    )?;
    let formatted = if params.format_mrkdwn {
        format_slack_mrkdwn(&text)
    } else {
        text.clone()
    };
    let common = Body::new()
        .put("channel", channel.as_str())
        .opt("thread_ts", thread_ts)
        .opt("reply_broadcast", params.reply_broadcast)
        .put("unfurl_links", false)
        .put("unfurl_media", false)
        .extend(params.customize.fields()?);
    let extra = params.blocks.clone().unwrap_or_default();
    let mut markdown_fallback = None;
    if params.use_markdown_block {
        let chars = utf16_len(&text) + count_markdown_block_chars(Some(&extra));
        if chars <= SLACK_MARKDOWN_BLOCK_MAX_CHARS {
            let mut blocks = vec![json!({ "type": "markdown", "text": text })];
            blocks.extend(extra.iter().cloned());
            let body = common
                .clone()
                .put("text", truncate_fallback_text(&formatted))
                .put("blocks", blocks);
            match ctx
                .call(
                    "chat.postMessage",
                    body.into_map(),
                    HttpMethod::Post,
                    Some(&channel),
                )
                .await
            {
                Ok(record) => {
                    return Ok(PostResult {
                        ts: answer_ts(&record),
                        channel,
                        format: "markdown_block",
                        markdown_fallback: None,
                    });
                }
                Err(error) => match is_markdown_fallback(&error) {
                    Some(code) if params.classic_fallback => markdown_fallback = Some(code),
                    _ => return Err(error),
                },
            }
        } else if !params.classic_fallback {
            return Err(SlackError::api(
                "chat.postMessage",
                "markdown_too_long",
                &format!(
                    "markdown blocks hold {chars} characters (max {SLACK_MARKDOWN_BLOCK_MAX_CHARS})"
                ),
                None,
            ));
        } else {
            markdown_fallback = Some("markdown_too_long".to_owned());
        }
    }
    let classic = if markdown_fallback.is_some() {
        without_markdown_blocks(&extra)
    } else {
        extra
    };
    let mut body = common.put("text", formatted);
    if !classic.is_empty() {
        body = body.put("blocks", classic);
    }
    let record = ctx
        .call(
            "chat.postMessage",
            body.into_map(),
            HttpMethod::Post,
            Some(&channel),
        )
        .await?;
    Ok(PostResult {
        ts: answer_ts(&record),
        channel,
        format: "mrkdwn",
        markdown_fallback,
    })
}

/// One outbox reply (`SlackOutboundMessage` as the IPC fills it).
#[derive(Debug, Clone)]
pub struct OutboundMessage {
    pub reply_address: ReplyAddress,
    pub text: String,
    pub blocks: Option<Vec<Value>>,
    pub use_markdown_block: bool,
    pub customize: Customize,
}

/// `SlackOutboundResult`.
#[derive(Debug, Clone, PartialEq)]
pub enum OutboundResult {
    Delivered {
        timestamps: Vec<String>,
        format: &'static str,
        markdown_fallback: Option<String>,
    },
    /// Chunk `k > 0` failed after earlier chunks landed: never retried.
    Partial { chunks_sent: usize, error: String },
}

impl OutboundResult {
    /// `outcomeOfResult` of ipc.ts: the `slack/post` answer.
    pub fn to_outcome(&self) -> Value {
        match self {
            Self::Delivered {
                timestamps,
                format,
                markdown_fallback,
            } => {
                let mut out = json!({
                    "outcome": "delivered",
                    "ts": timestamps.first().cloned().unwrap_or_default(),
                });
                // Plain posts answer as before; the format shows only when a block was asked for.
                if *format == "markdown_block" || markdown_fallback.is_some() {
                    out["format"] = json!(format);
                }
                if let Some(code) = markdown_fallback {
                    out["markdownFallback"] = json!(code);
                }
                out
            }
            Self::Partial { chunks_sent, error } => json!({
                "outcome": "ambiguous",
                "message": format!("only {chunks_sent} of the message chunks reached Slack: {error}"),
            }),
        }
    }
}

/// `deliverSlackOutboundMessage`: a markdown block when asked and accepted, else chunked mrkdwn
/// (`ctx` carries the connection's limiter and lease fence; every attempt re-checks the fence).
/// Both carry the reply as [outbound_text] prepares it.
pub async fn deliver_outbound(
    ctx: &ApiCtx,
    request: &OutboundMessage,
) -> Result<OutboundResult, SlackError> {
    if let Some(fence) = &ctx.fence {
        fence()?;
    }
    let address = &request.reply_address;
    let channel = address.channel_id.clone();
    let text = outbound_text(&request.text);
    let mut markdown_fallback = None;
    if request.use_markdown_block {
        let chars = utf16_len(&text) + count_markdown_block_chars(request.blocks.as_deref());
        if chars > SLACK_MARKDOWN_BLOCK_MAX_CHARS {
            markdown_fallback = Some("markdown_too_long".to_owned());
        } else {
            let params = PostParams {
                channel: channel.clone(),
                text: text.clone(),
                thread_ts: address.thread_ts.clone(),
                blocks: request.blocks.clone(),
                use_markdown_block: true,
                format_mrkdwn: true,
                reply_broadcast: address.reply_broadcast,
                customize: request.customize.clone(),
                classic_fallback: false,
            };
            match post_message(ctx, &params).await {
                Ok(posted) => {
                    return Ok(OutboundResult::Delivered {
                        timestamps: vec![posted.ts],
                        format: "markdown_block",
                        markdown_fallback: None,
                    });
                }
                // A rejected markdown block was not posted: the chunks below deliver it once.
                Err(error) => match is_markdown_fallback(&error) {
                    Some(code) => {
                        if let Some(started) = &ctx.post_started {
                            started.store(false, Ordering::SeqCst);
                        }
                        markdown_fallback = Some(code);
                    }
                    None => return Err(error),
                },
            }
        }
    }
    let chunks = chunk_and_format_slack_message(
        &text,
        &ChunkOptions {
            max_chars: DEFAULT_SLACK_CHUNK_CHARS,
            format_mrkdwn: true,
            max_chunks: MAX_SLACK_REPLY_CHUNKS,
            first_chunk_prefix: String::new(),
        },
    );
    let customize = raw_customize(&request.customize);
    let blocks = request.blocks.clone().unwrap_or_default();
    let last_blocks = if markdown_fallback.is_some() {
        without_markdown_blocks(&blocks)
    } else {
        blocks
    };
    let mut delivered = Vec::new();
    let count = chunks.len();
    for (index, chunk) in chunks.into_iter().enumerate() {
        let mut body = Body::new()
            .put("channel", channel.as_str())
            .put("text", chunk)
            .put("unfurl_links", false)
            .put("unfurl_media", false)
            .extend(customize.clone())
            .opt("thread_ts", address.thread_ts.clone())
            .opt("reply_broadcast", address.reply_broadcast);
        if index + 1 == count && !last_blocks.is_empty() {
            body = body.put("blocks", last_blocks.clone());
        }
        let sent = async {
            if let Some(fence) = &ctx.fence {
                fence()?;
            }
            ctx.call(
                "chat.postMessage",
                body.into_map(),
                HttpMethod::Post,
                Some(&channel),
            )
            .await
        };
        match sent.await {
            Ok(record) => delivered.push(answer_ts(&record)),
            Err(error) if delivered.is_empty() => return Err(error),
            Err(error) => {
                return Ok(OutboundResult::Partial {
                    chunks_sent: delivered.len(),
                    error: error.redacted(),
                });
            }
        }
    }
    Ok(OutboundResult::Delivered {
        timestamps: delivered,
        format: "mrkdwn",
        markdown_fallback,
    })
}

/// The customize fields as given (the IPC validated them already).
fn raw_customize(customize: &Customize) -> Map<String, Value> {
    Body::new()
        .opt("username", customize.username.clone())
        .opt("icon_url", customize.icon_url.clone())
        .opt("icon_emoji", customize.icon_emoji.clone())
        .into_map()
}

/// `callSlackUpdateMessage`: replaces a message; answers the channel and ts.
pub async fn update_message(
    ctx: &ApiCtx,
    channel: &str,
    ts: &str,
    text: &str,
    blocks: Option<Vec<Value>>,
) -> Result<(String, String), SlackError> {
    let channel = require_slack_id("channel", Some(&json!(channel)))?;
    let ts = require_ts("ts", Some(&json!(ts)))?;
    let text = require_text("text", Some(&json!(text)), None)?;
    let body = Body::new()
        .put("channel", channel.as_str())
        .put("ts", ts.as_str())
        .put("text", text)
        .opt("blocks", blocks);
    let record = ctx
        .call(
            "chat.update",
            body.into_map(),
            HttpMethod::Post,
            Some(&channel),
        )
        .await?;
    let answered = record
        .get("ts")
        .and_then(Value::as_str)
        .map_or(ts, str::to_owned);
    Ok((channel, answered))
}

/// `reactions.add` / `reactions.remove`; an existing (or missing) reaction is `changed: false`.
pub async fn react(
    ctx: &ApiCtx,
    add: bool,
    channel: &str,
    timestamp: &str,
    name: &str,
) -> Result<bool, SlackError> {
    let trimmed = name.strip_prefix(':').unwrap_or(name);
    let trimmed = trimmed.strip_suffix(':').unwrap_or(trimmed);
    if !is_emoji_name(trimmed) {
        return Err(SlackError::validation("name must be an emoji name"));
    }
    let body = Body::new()
        .put(
            "channel",
            require_slack_id("channel", Some(&json!(channel)))?,
        )
        .put(
            "timestamp",
            require_ts("timestamp", Some(&json!(timestamp)))?,
        )
        .put("name", trimmed);
    let (method, unchanged) = if add {
        ("reactions.add", "already_reacted")
    } else {
        ("reactions.remove", "no_reaction")
    };
    match ctx
        .call(method, body.into_map(), HttpMethod::Post, None)
        .await
    {
        Ok(_) => Ok(true),
        Err(error) if error.slack_error() == Some(unchanged) => Ok(false),
        Err(error) => Err(error),
    }
}

/// `callSlackListChannels`: public and private channels, 200 a page, at most 5 pages.
pub async fn list_channels(ctx: &ApiCtx) -> Result<Value, SlackError> {
    let mut channels = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut seen_cursors = HashSet::new();
    let mut cursor: Option<String> = None;
    for _ in 0..SLACK_LIST_CHANNELS_MAX_PAGES {
        let body = Body::new()
            .put("types", "public_channel,private_channel")
            .put("exclude_archived", "true")
            .put("limit", SLACK_LIST_CHANNELS_PAGE_LIMIT.to_string())
            .opt("cursor", cursor.clone());
        let record = ctx
            .call("conversations.list", body.into_map(), HttpMethod::Get, None)
            .await?;
        for raw in record
            .get("channels")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(channel) = raw.as_object() else {
                continue;
            };
            let id = channel
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !is_slack_id(id) || !seen_ids.insert(id.to_owned()) {
                continue;
            }
            channels.push(json!({
                "id": id,
                "name": channel.get("name").and_then(Value::as_str).unwrap_or(id),
                "isPrivate": channel.get("is_private") == Some(&Value::Bool(true)),
                "isMember": channel.get("is_member") == Some(&Value::Bool(true)),
            }));
        }
        let next = record
            .get("response_metadata")
            .and_then(|m| m.get("next_cursor"))
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty());
        let Some(next) = next else {
            return Ok(json!({ "channels": channels, "truncated": false }));
        };
        if !seen_cursors.insert(next.to_owned()) {
            return Ok(json!({ "channels": channels, "truncated": true }));
        }
        cursor = Some(next.to_owned());
    }
    Ok(json!({ "channels": channels, "truncated": true }))
}
