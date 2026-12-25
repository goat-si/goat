//! The Slack calls behind the host's `slack.*` agent tools and its live progress message
//! (`apps/engine-helper/src/slack/toolsApi.ts`): post and delete a message, read a thread or a
//! channel, list and look up members, search with the owner's user token (taken from that one
//! request and wiped after it), and upload a file. The host checks tiers, opt-ins and allowlists
//! before it asks; this side checks shapes and talks to Slack.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use tokio::io::AsyncReadExt;

use super::error::SlackError;
use super::token::SecretToken;
use super::validate::{is_slack_id, js_trim};
use super::web_api::{
    ApiCtx, Body, Customize, FILE_TIMEOUT, HttpMethod, net_error, require_slack_id, require_text,
    require_ts,
};

/// The tool methods (`SLACK_TOOL_METHODS`).
pub const SLACK_TOOL_METHODS: [&str; 13] = [
    "slack/channels_list",
    "slack/open_dm",
    "slack/join",
    "slack/channel_info",
    "slack/member_ids",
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
const USER_PAGES: usize = 3;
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
        "slack/channels_list" => channels_list(ctx, &params).await?,
        "slack/open_dm" | "slack/join" | "slack/channel_info" => {
            channel_action(ctx, method, &params).await?
        }
        "slack/member_ids" => member_ids(ctx, &params).await?,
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
        .opt(
            "blocks",
            params.get("blocks").filter(|b| b.is_array()).cloned(),
        )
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

fn cached_users(ctx: &ApiCtx) -> Vec<Map<String, Value>> {
    let mut cache = ctx.user_cache.lock().unwrap_or_else(|p| p.into_inner());
    cache.retain(|_, (at, _)| at.elapsed() < std::time::Duration::from_secs(600));
    cache.values().map(|(_, user)| user.clone()).collect()
}

fn cache_user(ctx: &ApiCtx, user: Map<String, Value>) {
    let Some(id) = user.get("id").and_then(Value::as_str).map(str::to_owned) else {
        return;
    };
    let mut cache = ctx.user_cache.lock().unwrap_or_else(|p| p.into_inner());
    if cache.len() >= 5000
        && !cache.contains_key(&id)
        && let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, (at, _))| *at)
            .map(|(id, _)| id.clone())
    {
        cache.remove(&oldest);
    }
    cache.insert(id, (std::time::Instant::now(), user));
}

async fn load_users(ctx: &ApiCtx) -> Result<bool, SlackError> {
    let mut cursor = None;
    let mut seen = std::collections::HashSet::new();
    for _ in 0..USER_PAGES {
        let answer = ctx
            .call(
                "users.list",
                Body::new()
                    .put("limit", 200)
                    .opt("cursor", cursor.clone())
                    .into_map(),
                HttpMethod::Get,
                None,
            )
            .await?;
        for user in records(answer.get("members")) {
            cache_user(ctx, tool_user(user));
        }
        cursor = next_cursor(&answer);
        let Some(next) = &cursor else {
            return Ok(false);
        };
        if !seen.insert(next.clone()) {
            return Ok(true);
        }
    }
    Ok(cursor.is_some())
}

async fn resolve_users(ctx: &ApiCtx, ids: &[&str]) -> Result<(Vec<Value>, bool), SlackError> {
    let mut users = cached_users(ctx);
    if ids.iter().any(|id| {
        !users
            .iter()
            .any(|u| u.get("id").and_then(Value::as_str) == Some(id))
    }) {
        load_users(ctx).await?;
        users = cached_users(ctx);
    }
    let mut calls = 0;
    let mut partial = false;
    let mut out = Vec::new();
    for id in ids {
        let cached = users
            .iter()
            .find(|u| u.get("id").and_then(Value::as_str) == Some(id))
            .cloned();
        let user = if cached.is_some() {
            cached
        } else if calls < 25 {
            calls += 1;
            let found = user_info(ctx, id).await?;
            if let Some(user) = &found {
                cache_user(ctx, user.clone());
                users.push(user.clone());
            }
            found
        } else {
            None
        };
        out.push(match user {
            Some(user) => Value::Object(user),
            None => {
                partial = true;
                json!({"id": id, "mention": format!("<@{id}>")})
            }
        });
    }
    Ok((out, partial))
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
    let (out, partial) = resolve_users(ctx, &ids).await?;
    Ok(Body::new()
        .put("channelId", channel)
        .put("members", out)
        .opt("nextCursor", next_cursor(&answer))
        .put("partial", partial)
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
    let truncated = load_users(ctx).await?;
    let include_bots = params.get("includeBots") == Some(&Value::Bool(true));
    let include_deleted = params.get("includeDeleted") == Some(&Value::Bool(true));
    let mut found: Vec<_> = cached_users(ctx)
        .into_iter()
        .filter(|user| {
            (include_bots || user.get("isBot") != Some(&Value::Bool(true)))
                && (include_deleted || user.get("deleted") != Some(&Value::Bool(true)))
                && ["name", "realName", "displayName"].iter().any(|key| {
                    user.get(*key)
                        .and_then(Value::as_str)
                        .is_some_and(|name| name.to_lowercase().contains(&needle))
                })
        })
        .collect();
    found.sort_by(|a, b| {
        a.get("id")
            .and_then(Value::as_str)
            .cmp(&b.get("id").and_then(Value::as_str))
    });
    let truncated = truncated || found.len() > LOOKUP_MATCHES;
    found.truncate(LOOKUP_MATCHES);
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
    let expected = require_slack_id("teamId", params.get("teamId"))?;
    let user = ctx.with_token(token);
    let identity = user
        .call("auth.test", Map::new(), HttpMethod::Post, None)
        .await?;
    if identity.get("team_id").and_then(Value::as_str) != Some(expected.as_str()) {
        return Err(SlackError::validation(
            "Search token belongs to a different workspace. Replace it in Settings > Channels > Slack.",
        ));
    }
    let answer = user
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

/// One open file, its size checked on that handle, read in full and never past the cap. held is the id of a file that
/// was opened already, for an agent behind the Vault fence. Then the path is not opened.
async fn read_bounded(path: &Path, held: Option<&str>) -> Result<Vec<u8>, SlackError> {
    let too_big = || {
        SlackError::validation(format!(
            "the file must exist and hold 1 to {UPLOAD_MAX_BYTES} bytes"
        ))
    };
    let file = match held {
        Some(id) => crate::fenced_upload::take(id).ok_or_else(too_big)?,
        None => crate::attachments::open_channel_file(path).map_err(|_| too_big())?,
    };
    let mut file = tokio::fs::File::from_std(file);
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
    goat2_host_secrets::check_outbound_upload_path(Path::new(&path))
        .map_err(|err| SlackError::validation(err.to_string()))?;
    let held = match params.get(crate::fenced_upload::HELD_FILE) {
        None => None,
        Some(id) => Some(
            id.as_str()
                .ok_or_else(|| SlackError::validation("the id of an open file must be a string"))?,
        ),
    };
    let bytes = if held.is_some() {
        read_bounded(Path::new(&path), held).await?
    } else {
        // The file a link leads to is checked too, and it is that one which is read.
        let real = tokio::fs::canonicalize(&path)
            .await
            .map_err(|_| SlackError::validation("the file does not exist"))?;
        goat2_host_secrets::check_outbound_upload_path(&real)
            .map_err(|err| SlackError::validation(err.to_string()))?;
        read_bounded(&real, None).await?
    };
    let filename = Path::new(&path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // TOCTOU-proof guard on the exact buffer read from disk before requesting an upload ticket.
    goat2_host_secrets::check_outbound_upload_bytes(Some(&filename), &bytes)
        .map_err(|err| SlackError::validation(err.to_string()))?;
    let title = opt_text(params, "title", 250)?.unwrap_or_else(|| filename.clone());
    let comment = opt_text(params, "comment", 4000)?;
    goat2_host_secrets::check_outbound_upload_text(&title)
        .map_err(|err| SlackError::validation(err.to_string()))?;
    if let Some(ref c) = comment {
        goat2_host_secrets::check_outbound_upload_text(c)
            .map_err(|err| SlackError::validation(err.to_string()))?;
    }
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
    ctx.check_fence()?;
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

async fn channel_action(
    ctx: &ApiCtx,
    method: &str,
    params: &Params,
) -> Result<Map<String, Value>, SlackError> {
    let (api, key, field) = match method {
        "slack/open_dm" => ("conversations.open", "userId", "users"),
        "slack/join" => ("conversations.join", "channelId", "channel"),
        _ => ("conversations.info", "channelId", "channel"),
    };
    let id = require_slack_id(key, params.get(key))?;
    let answer = ctx
        .call(
            api,
            Body::new().put(field, id.as_str()).into_map(),
            if method == "slack/channel_info" {
                HttpMethod::Get
            } else {
                HttpMethod::Post
            },
            Some(&id),
        )
        .await?;
    let channel = answer.get("channel").and_then(Value::as_object);
    if method == "slack/open_dm" {
        let channel_id = text_field(channel, "id")
            .ok_or_else(|| SlackError::other("conversations.open response missing channel id"))?;
        return Ok(Body::new().put("channelId", channel_id).into_map());
    }
    if method == "slack/join" {
        return Ok(Body::new()
            .put("channelId", id)
            .put("joined", true)
            .into_map());
    }
    let channel =
        channel.ok_or_else(|| SlackError::other("conversations.info response missing channel"))?;
    let flag = |key| channel.get(key) == Some(&Value::Bool(true));
    Ok(Body::new()
        .put("id", text_field(Some(channel), "id").unwrap_or(&id))
        .put(
            "name",
            text_field(Some(channel), "name").unwrap_or_default(),
        )
        .put("isPrivate", flag("is_private"))
        .put("isIm", flag("is_im"))
        .put("isMpim", flag("is_mpim"))
        .put("isMember", flag("is_member"))
        .put("isArchived", flag("is_archived"))
        .into_map())
}

async fn member_ids(ctx: &ApiCtx, params: &Params) -> Result<Map<String, Value>, SlackError> {
    let channel = require_slack_id("channelId", params.get("channelId"))?;
    let pages = limit(params, "maxPages", 10, 10)?;
    let mut cursor = None;
    let mut seen = std::collections::HashSet::new();
    let mut ids = Vec::new();
    let mut truncated = false;
    // A page with no member array or a non-id entry cannot prove the list complete.
    let mut malformed = false;
    for _ in 0..pages {
        let answer = ctx
            .call(
                "conversations.members",
                Body::new()
                    .put("channel", channel.as_str())
                    .put("limit", 1000)
                    .opt("cursor", cursor.clone())
                    .into_map(),
                HttpMethod::Get,
                Some(&channel),
            )
            .await?;
        match answer.get("members").and_then(Value::as_array) {
            Some(members) => {
                for member in members {
                    match member.as_str().filter(|id| is_slack_id(id)) {
                        Some(id) => ids.push(id.to_owned()),
                        None => malformed = true,
                    }
                }
            }
            None => malformed = true,
        }
        cursor = next_cursor(&answer);
        let Some(next) = &cursor else { break };
        truncated = true;
        if !seen.insert(next.clone()) {
            break;
        }
    }
    if cursor.is_none() {
        truncated = false;
    }
    truncated |= malformed;
    Ok(Body::new()
        .put("channelId", channel)
        .put("memberIds", ids)
        .put("truncated", truncated)
        .into_map())
}

async fn channels_list(ctx: &ApiCtx, params: &Params) -> Result<Map<String, Value>, SlackError> {
    let types = opt_text(params, "types", 100)?
        .unwrap_or_else(|| "public_channel,private_channel,mpim,im".into());
    if types
        .split(',')
        .any(|t| !["public_channel", "private_channel", "mpim", "im"].contains(&t.trim()))
    {
        return Err(SlackError::validation(
            "types contains an invalid conversation type",
        ));
    }
    let query = opt_text(params, "query", 100)?.map(|s| s.to_lowercase());
    let max = limit(params, "limit", 200, 1000)? as usize;
    // Slack lists only the bot's own conversations here, without saying so on each of them.
    let joined = params.get("joinedOnly") == Some(&Value::Bool(true));
    let api = if joined {
        "users.conversations"
    } else {
        "conversations.list"
    };
    let mut cursor = None;
    let mut seen = std::collections::HashSet::new();
    let mut raw = Vec::new();
    for _ in 0..5 {
        let answer = ctx
            .call(
                api,
                Body::new()
                    .put("types", types.as_str())
                    .put("exclude_archived", true)
                    .put("limit", 200)
                    .opt("cursor", cursor.clone())
                    .into_map(),
                HttpMethod::Get,
                None,
            )
            .await?;
        raw.extend(records(answer.get("channels")).into_iter().cloned());
        cursor = next_cursor(&answer);
        let Some(next) = &cursor else { break };
        if !seen.insert(next.clone()) {
            break;
        }
    }
    let dm_ids: Vec<&str> = raw
        .iter()
        .filter(|c| c.get("is_im") == Some(&Value::Bool(true)))
        .filter_map(|c| text_field(Some(c), "user"))
        .collect();
    let (users, partial) = if dm_ids.is_empty() {
        (Vec::new(), false)
    } else {
        resolve_users(ctx, &dm_ids).await?
    };
    let mut channels = Vec::new();
    let mut truncated = cursor.is_some();
    for c in &raw {
        let flag = |key| c.get(key) == Some(&Value::Bool(true));
        let kind = if flag("is_im") {
            "dm"
        } else if flag("is_mpim") {
            "group_dm"
        } else if flag("is_private") {
            "private"
        } else {
            "public"
        };
        let name = text_field(Some(c), "name").unwrap_or_default();
        let topic = c
            .get("topic")
            .and_then(Value::as_object)
            .and_then(|v| text_field(Some(v), "value"));
        let purpose = c
            .get("purpose")
            .and_then(Value::as_object)
            .and_then(|v| text_field(Some(v), "value"));
        let user_id = text_field(Some(c), "user");
        let user_name = user_id
            .and_then(|id| {
                users
                    .iter()
                    .find(|u| u.get("id").and_then(Value::as_str) == Some(id))
            })
            .and_then(|u| {
                u.get("displayName")
                    .or_else(|| u.get("realName"))
                    .or_else(|| u.get("name"))
            })
            .and_then(Value::as_str);
        // A direct message whose partner's name did not resolve stays in a filtered list (marked
        // unresolved) rather than vanishing from it.
        let unresolved = kind == "dm" && user_name.is_none();
        if !unresolved
            && query.as_ref().is_some_and(|q| {
                ![Some(name), topic, purpose, user_name]
                    .into_iter()
                    .flatten()
                    .any(|s| s.to_lowercase().contains(q))
            })
        {
            continue;
        }
        if channels.len() == max {
            truncated = true;
            break;
        }
        channels.push(Value::Object(
            Body::new()
                .put("id", text_field(Some(c), "id").unwrap_or_default())
                .put("name", name)
                .put("kind", kind)
                .put("isMember", joined || flag("is_member"))
                .opt("isArchived", c.get("is_archived").and_then(Value::as_bool))
                .opt("topic", topic)
                .opt("purpose", purpose)
                .opt("userId", user_id)
                .opt("userName", user_name)
                .opt("numMembers", c.get("num_members").and_then(Value::as_u64))
                .opt("userNameUnresolved", unresolved.then_some(true))
                .into_map(),
        ));
    }
    let mut out = Body::new()
        .put("channels", channels)
        .put("truncated", truncated);
    if partial {
        out = out.put("partial", true);
    }
    Ok(out.into_map())
}
