//! The Slack calls behind the host's `slack.*` agent tools and its live progress message
//! (`apps/engine-helper/src/slack/toolsApi.ts`): post and delete a message, read a thread or a
//! channel, list and look up members, search with the owner's user token (taken from that one
//! request and wiped after it), and upload a file. The host checks tiers, opt-ins and allowlists
//! before it asks; this side checks shapes and talks to Slack.

use std::path::Path;
use std::sync::Arc;

use futures_util::future::join_all;
use serde_json::{Map, Value, json};
use tokio::io::AsyncReadExt;

use super::error::SlackError;
use super::token::SecretToken;
use super::validate::js_trim;
use super::web_api::{
    ApiCtx, Body, Customize, FILE_TIMEOUT, HttpMethod, net_error, require_slack_id, require_text,
    require_ts,
};

/// The tool methods (`SLACK_TOOL_METHODS`).
pub const SLACK_TOOL_METHODS: [&str; 8] = [
    "slack/tool_post",
    "slack/delete_message",
    "slack/thread_read",
    "slack/channel_history",
    "slack/members",
    "slack/user_lookup",
    "slack/search",
    "slack/upload",
];

const MAX_READ: u64 = 200;
const USER_PAGES: usize = 5;
const LOOKUP_MATCHES: usize = 20;
const UPLOAD_MAX_BYTES: u64 = 50 * 1024 * 1024;

type Params = Map<String, Value>;

/// A string param, trimmed, non-blank, at most `max` units.
fn text(params: &Params, key: &str, max: usize) -> Result<String, SlackError> {
    let Some(value) = params.get(key).and_then(Value::as_str) else {
        return Err(SlackError::validation(format!("{key} must be a string")));
    };
    require_text(key, Some(&json!(js_trim(value))), Some(max))
}

fn opt_text(params: &Params, key: &str, max: usize) -> Result<Option<String>, SlackError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => text(params, key, max).map(Some),
    }
}

/// `value ?? fallback`, a safe integer from 1 to `max`.
fn limit(params: &Params, key: &str, fallback: u64, max: u64) -> Result<u64, SlackError> {
    let value = match params.get(key) {
        None | Some(Value::Null) => return Ok(fallback),
        Some(value) => value.as_f64(),
    };
    match value {
        Some(n) if n.fract() == 0.0 && n >= 1.0 && n <= max as f64 => Ok(n as u64),
        _ => Err(SlackError::validation(format!("{key} must be 1 to {max}"))),
    }
}

fn opt_ts(params: &Params, key: &str) -> Result<Option<String>, SlackError> {
    params
        .get(key)
        .map(|v| require_ts(key, Some(v)))
        .transpose()
}

fn text_field<'a>(record: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a str> {
    record?.get(key)?.as_str().filter(|v| !v.is_empty())
}

fn records(value: Option<&Value>) -> Vec<&Map<String, Value>> {
    value
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default()
}

/// A Slack message as the agent reads it: who, when, text, file names (never file URLs).
pub fn tool_message(raw: &Map<String, Value>) -> Map<String, Value> {
    let files: Vec<&str> = records(raw.get("files"))
        .into_iter()
        .filter_map(|file| text_field(Some(file), "name"))
        .collect();
    let field = |key| text_field(Some(raw), key);
    let mut out = Body::new()
        .opt("ts", field("ts"))
        .opt("threadTs", field("thread_ts"))
        .opt("userId", field("user"))
        .opt("botId", field("bot_id"))
        .opt("username", field("username"))
        .put("text", field("text").unwrap_or_default())
        .opt(
            "replyCount",
            raw.get("reply_count").filter(|v| v.is_number()).cloned(),
        );
    if !files.is_empty() {
        out = out.put("files", files);
    }
    out.into_map()
}

/// A Slack user as the agent needs it to tag them.
pub fn tool_user(raw: &Map<String, Value>) -> Map<String, Value> {
    let profile = raw.get("profile").and_then(Value::as_object);
    let id = text_field(Some(raw), "id").unwrap_or_default();
    Body::new()
        .put("id", id)
        .put("name", text_field(Some(raw), "name").unwrap_or_default())
        .opt(
            "realName",
            text_field(Some(raw), "real_name").or_else(|| text_field(profile, "real_name")),
        )
        .opt("displayName", text_field(profile, "display_name"))
        .put("isBot", raw.get("is_bot") == Some(&Value::Bool(true)))
        .put("deleted", raw.get("deleted") == Some(&Value::Bool(true)))
        .put("mention", format!("<@{id}>"))
        .into_map()
}

fn next_cursor(record: &Map<String, Value>) -> Option<String> {
    text_field(
        record.get("response_metadata").and_then(Value::as_object),
        "next_cursor",
    )
    .map(str::trim)
    .filter(|v| !v.is_empty())
    .map(str::to_owned)
}

/// Runs one tool method on the connection's lease-fenced context (`dispatchSlackTool`).
pub async fn dispatch(ctx: &ApiCtx, method: &str, mut params: Params) -> Result<Value, SlackError> {
    let out = match method {
        "slack/tool_post" => post(ctx, &params).await?,
        "slack/delete_message" => delete_message(ctx, &params).await?,
        "slack/thread_read" => read_messages(ctx, &params, false).await?,
        "slack/channel_history" => read_messages(ctx, &params, true).await?,
        "slack/members" => members(ctx, &params).await?,
        "slack/user_lookup" => user_lookup(ctx, &params).await?,
        "slack/search" => {
            let token = match params.remove("userToken") {
                Some(Value::String(token)) => Some(Arc::new(SecretToken::new(token))),
                _ => None,
            };
            search(ctx, &params, token).await?
        }
        "slack/upload" => upload(ctx, &params).await?,
        other => {
            return Err(SlackError::validation(format!(
                "unknown Slack tool method {other}"
            )));
        }
    };
    Ok(Value::Object(out))
}

async fn post(ctx: &ApiCtx, params: &Params) -> Result<Map<String, Value>, SlackError> {
    let channel = require_slack_id("channelId", params.get("channelId"))?;
    let thread_ts = opt_ts(params, "threadTs")?;
    let as_string = |key: &str| params.get(key).and_then(Value::as_str).map(str::to_owned);
    let customize = Customize {
        username: as_string("username"),
        icon_url: as_string("iconUrl"),
        icon_emoji: None,
    };
    let body = Body::new()
        .put("channel", channel.as_str())
        .put("text", text(params, "text", 12_000)?)
        .opt("thread_ts", thread_ts)
        .extend(customize.fields()?);
    let answer = ctx
        .call(
            "chat.postMessage",
            body.into_map(),
            HttpMethod::Post,
            Some(&channel),
        )
        .await?;
    Ok(Body::new()
        .put("channelId", channel)
        .opt("ts", text_field(Some(&answer), "ts"))
        .into_map())
}

async fn delete_message(ctx: &ApiCtx, params: &Params) -> Result<Map<String, Value>, SlackError> {
    let channel = require_slack_id("channelId", params.get("channelId"))?;
    let ts = require_ts("ts", params.get("ts"))?;
    let body = Body::new().put("channel", channel.as_str()).put("ts", ts);
    match ctx
        .call(
            "chat.delete",
            body.into_map(),
            HttpMethod::Post,
            Some(&channel),
        )
        .await
    {
        Ok(_) => Ok(Body::new().put("deleted", true).into_map()),
        Err(error) if error.slack_error() == Some("message_not_found") => {
            Ok(Body::new().put("deleted", false).into_map())
        }
        Err(error) => Err(error),
    }
}

async fn read_messages(
    ctx: &ApiCtx,
    params: &Params,
    history: bool,
) -> Result<Map<String, Value>, SlackError> {
    let channel = require_slack_id("channelId", params.get("channelId"))?;
    let count = limit(params, "limit", 50, MAX_READ)?;
    let thread_ts = if history {
        None
    } else {
        opt_ts(params, "threadTs")?
    };
    let (oldest, latest, cursor) = if history {
        (
            opt_ts(params, "oldest")?,
            opt_ts(params, "latest")?,
            opt_text(params, "cursor", 512)?,
        )
    } else {
        (None, None, None)
    };
    let method = if thread_ts.is_some() {
        "conversations.replies"
    } else {
        "conversations.history"
    };
    let body = Body::new()
        .put("channel", channel.as_str())
        .put("limit", count)
        .opt("ts", thread_ts)
        .opt("oldest", oldest)
        .opt("latest", latest)
        .opt("cursor", cursor);
    let answer = ctx
        .call(method, body.into_map(), HttpMethod::Get, Some(&channel))
        .await?;
    let mut messages: Vec<Value> = records(answer.get("messages"))
        .into_iter()
        .map(|m| Value::Object(tool_message(m)))
        .collect();
    // conversations.history is newest first; the agent reads oldest first, like a thread.
    if method == "conversations.history" {
        messages.reverse();
    }
    let out = Body::new()
        .put("channelId", channel)
        .put("messages", messages)
        .put(
            "hasMore",
            answer.get("has_more") == Some(&Value::Bool(true)),
        );
    let out = if method == "conversations.history" {
        out.opt("nextCursor", next_cursor(&answer))
    } else {
        out
    };
    Ok(out.into_map())
}

async fn user_info(ctx: &ApiCtx, user: &str) -> Result<Option<Map<String, Value>>, SlackError> {
    let body = Body::new().put("user", user);
    match ctx
        .call("users.info", body.into_map(), HttpMethod::Get, None)
        .await
    {
        Ok(answer) => Ok(answer.get("user").and_then(Value::as_object).map(tool_user)),
        Err(error) if error.slack_error() == Some("user_not_found") => Ok(None),
        Err(error) => Err(error),
    }
}

async fn members(ctx: &ApiCtx, params: &Params) -> Result<Map<String, Value>, SlackError> {
    let channel = require_slack_id("channelId", params.get("channelId"))?;
    let cursor = opt_text(params, "cursor", 512)?;
    let body = Body::new()
        .put("channel", channel.as_str())
        .put("limit", limit(params, "limit", 100, MAX_READ)?)
        .opt("cursor", cursor);
    let answer = ctx
        .call(
            "conversations.members",
            body.into_map(),
            HttpMethod::Get,
            Some(&channel),
        )
        .await?;
    let ids: Vec<&str> = answer
        .get("members")
        .and_then(Value::as_array)
        .map(|ids| ids.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let users = join_all(ids.iter().map(|id| user_info(ctx, id))).await;
    let mut out = Vec::new();
    for (id, user) in ids.iter().zip(users) {
        out.push(match user? {
            Some(user) => Value::Object(user),
            None => json!({ "id": id, "mention": format!("<@{id}>") }),
        });
    }
    Ok(Body::new()
        .put("channelId", channel)
        .put("members", out)
        .opt("nextCursor", next_cursor(&answer))
        .into_map())
}

async fn user_lookup(ctx: &ApiCtx, params: &Params) -> Result<Map<String, Value>, SlackError> {
    let user_id = params
        .get("userId")
        .map(|v| require_slack_id("userId", Some(v)))
        .transpose()?;
    let email = opt_text(params, "email", 254)?;
    let query = opt_text(params, "query", 100)?;
    let given = [user_id.is_some(), email.is_some(), query.is_some()];
    if given.iter().filter(|g| **g).count() != 1 {
        return Err(SlackError::validation(
            "pass exactly one of userId, email or query",
        ));
    }
    if let Some(user_id) = user_id {
        let found: Vec<Value> = user_info(ctx, &user_id)
            .await?
            .into_iter()
            .map(Value::Object)
            .collect();
        return Ok(Body::new().put("users", found).into_map());
    }
    if let Some(email) = email {
        let body = Body::new().put("email", email);
        return match ctx
            .call(
                "users.lookupByEmail",
                body.into_map(),
                HttpMethod::Get,
                None,
            )
            .await
        {
            Ok(answer) => {
                let users: Vec<Value> = answer
                    .get("user")
                    .and_then(Value::as_object)
                    .map(|u| Value::Object(tool_user(u)))
                    .into_iter()
                    .collect();
                Ok(Body::new().put("users", users).into_map())
            }
            Err(error) if error.slack_error() == Some("users_not_found") => {
                Ok(Body::new().put("users", Vec::<Value>::new()).into_map())
            }
            Err(error) => Err(error),
        };
    }
    let needle = query.unwrap_or_default().to_lowercase();
    let mut found = Vec::new();
    let mut cursor: Option<String> = None;
    let mut truncated = false;
    for page in 0..USER_PAGES {
        if found.len() >= LOOKUP_MATCHES {
            break;
        }
        let body = Body::new().put("limit", 200).opt("cursor", cursor.clone());
        let answer = ctx
            .call("users.list", body.into_map(), HttpMethod::Get, None)
            .await?;
        for raw in records(answer.get("members")) {
            let user = tool_user(raw);
            if user.get("deleted") == Some(&Value::Bool(true)) {
                continue;
            }
            let hit = ["name", "realName", "displayName"].iter().any(|key| {
                user.get(*key)
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.to_lowercase().contains(&needle))
            });
            if hit {
                found.push(Value::Object(user));
                if found.len() >= LOOKUP_MATCHES {
                    break;
                }
            }
        }
        cursor = next_cursor(&answer);
        if cursor.is_none() {
            break;
        }
        truncated = page == USER_PAGES - 1;
    }
    let mut out = Body::new().put("users", found);
    if truncated {
        out = out.put("truncated", true);
    }
    Ok(out.into_map())
}

async fn search(
    ctx: &ApiCtx,
    params: &Params,
    user_token: Option<Arc<SecretToken>>,
) -> Result<Map<String, Value>, SlackError> {
    let Some(token) = user_token.filter(|t| t.expose().starts_with("xoxp-")) else {
        return Err(SlackError::validation("search needs a user token"));
    };
    let body = Body::new()
        .put("query", text(params, "query", 500)?)
        .put("count", limit(params, "count", 20, 50)?)
        .put("sort", "score");
    let answer = ctx
        .with_token(token)
        .call("search.messages", body.into_map(), HttpMethod::Get, None)
        .await?;
    let messages = answer.get("messages").and_then(Value::as_object);
    let matches: Vec<Value> = records(messages.and_then(|m| m.get("matches")))
        .into_iter()
        .map(|item| {
            let channel = item.get("channel").and_then(Value::as_object);
            let mut out = tool_message(item);
            out.extend(
                Body::new()
                    .opt("channelId", text_field(channel, "id"))
                    .opt("channelName", text_field(channel, "name"))
                    .opt("permalink", text_field(Some(item), "permalink"))
                    .into_map(),
            );
            Value::Object(out)
        })
        .collect();
    let total = messages
        .and_then(|m| m.get("total"))
        .filter(|t| t.is_number())
        .cloned()
        .unwrap_or_else(|| json!(matches.len()));
    Ok(Body::new()
        .put("matches", matches)
        .put("total", total)
        .into_map())
}

fn is_slack_upload_url(raw: &str) -> bool {
    url::Url::parse(raw).is_ok_and(|url| {
        url.scheme() == "https"
            && url.username().is_empty()
            && url
                .host_str()
                .is_some_and(|h| h == "slack.com" || h.ends_with(".slack.com"))
    })
}

/// One open file, its size checked on that handle, read in full and never past the cap.
async fn read_bounded(path: &str) -> Result<Vec<u8>, SlackError> {
    let too_big = || {
        SlackError::validation(format!(
            "the file must exist and hold 1 to {UPLOAD_MAX_BYTES} bytes"
        ))
    };
    let mut file = tokio::fs::File::open(path).await.map_err(|_| too_big())?;
    let info = file.metadata().await.map_err(|_| too_big())?;
    if !info.is_file() || info.len() == 0 || info.len() > UPLOAD_MAX_BYTES {
        return Err(too_big());
    }
    let size = usize::try_from(info.len()).map_err(|_| too_big())?;
    let mut bytes = vec![0u8; size];
    let read = file.read_exact(&mut bytes).await;
    let mut extra = [0u8; 1];
    let more = file.read(&mut extra).await.unwrap_or(1);
    if read.is_err() || more != 0 {
        return Err(SlackError::validation("the file changed while it was read"));
    }
    Ok(bytes)
}

async fn upload(ctx: &ApiCtx, params: &Params) -> Result<Map<String, Value>, SlackError> {
    let channel = require_slack_id("channelId", params.get("channelId"))?;
    let thread_ts = opt_ts(params, "threadTs")?;
    let path = text(params, "path", 4096)?;
    if !Path::new(&path).is_absolute() {
        return Err(SlackError::validation("path must be absolute"));
    }
    let bytes = read_bounded(&path).await?;
    let filename = Path::new(&path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let title = opt_text(params, "title", 250)?.unwrap_or_else(|| filename.clone());
    let comment = opt_text(params, "comment", 4000)?;
    // Slack documents this method as form-encoded only.
    let ticket = ctx
        .call(
            "files.getUploadURLExternal",
            Body::new()
                .put("filename", filename)
                .put("length", bytes.len())
                .into_map(),
            HttpMethod::Form,
            None,
        )
        .await?;
    let upload_url = text_field(Some(&ticket), "upload_url");
    let file_id = text_field(Some(&ticket), "file_id");
    let (Some(upload_url), Some(file_id)) =
        (upload_url.filter(|u| is_slack_upload_url(u)), file_id)
    else {
        return Err(SlackError::api(
            "files.getUploadURLExternal",
            "invalid_upload_ticket",
            "Slack returned no usable upload URL",
            None,
        ));
    };
    let size = bytes.len();
    let sent = ctx
        .http
        .files_client()
        .post(ctx.http.route(upload_url, false))
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .timeout(FILE_TIMEOUT)
        .body(bytes)
        .send()
        .await
        .map_err(|err| {
            ctx.network_failure(SlackError::other(format!(
                "the upload failed: {}",
                net_error(err)
            )))
        })?;
    if !sent.status().is_success() {
        let status = sent.status().as_u16();
        return Err(SlackError::api(
            "files.upload",
            &format!("http_{status}"),
            &format!("the upload answered HTTP {status}"),
            Some(status),
        ));
    }
    let body = Body::new()
        .put("files", json!([{ "id": file_id, "title": title }]))
        .put("channel_id", channel.as_str())
        .opt("thread_ts", thread_ts)
        .opt("initial_comment", comment);
    ctx.call(
        "files.completeUploadExternal",
        body.into_map(),
        HttpMethod::Post,
        Some(&channel),
    )
    .await?;
    Ok(Body::new()
        .put("fileId", file_id)
        .put("bytes", size)
        .into_map())
}
