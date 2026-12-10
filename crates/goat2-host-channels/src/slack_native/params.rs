//! Reading `slack/*` request params the way `apps/engine-helper/src/slack/ipc.ts` does
//! (`str`, `optStr`, `seq`, `optMs`, `strings`, `replyAddress`, `optRawText`, `optRecords`,
//! `customize`, `streamContent`): every refusal is a `bad_request`.

use serde_json::{Map, Value};

use super::agent_api::StreamContent;
use super::error::IpcError;
use super::routing::ReplyAddress;
use super::streams::StreamMode;
use super::token::SecretToken;
use super::validate::js_trim;
use super::web_api::Customize;

pub type Params = Map<String, Value>;

/// JavaScript `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// A non-blank string, trimmed.
pub fn req_str(params: &Params, key: &str) -> Result<String, IpcError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(js_trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| IpcError::bad_request(format!("{key} must be a non-empty string")))
}

/// A non-blank string, trimmed; anything else is absent.
pub fn opt_str(params: &Params, key: &str) -> Option<String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(js_trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

/// A token param: taken out of the params (so no copy stays behind) and held zeroizing.
pub fn take_token(params: &mut Params, key: &str) -> Result<SecretToken, IpcError> {
    match params.remove(key) {
        Some(Value::String(raw)) => {
            let token = SecretToken::new(raw);
            if js_trim(token.expose()).is_empty() {
                return Err(IpcError::bad_request(format!(
                    "{key} must be a non-empty string"
                )));
            }
            let trimmed = js_trim(token.expose());
            if trimmed.len() == token.expose().len() {
                Ok(token)
            } else {
                Ok(SecretToken::new(trimmed.to_owned()))
            }
        }
        _ => Err(IpcError::bad_request(format!(
            "{key} must be a non-empty string"
        ))),
    }
}

fn safe_integer(value: &Value) -> Option<u64> {
    let n = value.as_f64()?;
    (n.fract() == 0.0 && (1.0..=MAX_SAFE_INTEGER).contains(&n)).then_some(n as u64)
}

/// A positive safe integer.
pub fn seq(params: &Params, key: &str) -> Result<u64, IpcError> {
    params
        .get(key)
        .and_then(safe_integer)
        .ok_or_else(|| IpcError::bad_request(format!("{key} must be a positive safe integer")))
}

/// A positive safe integer, else absent.
pub fn opt_ms(params: &Params, key: &str) -> Option<u64> {
    params.get(key).and_then(safe_integer)
}

/// An array of strings; absent or null is empty.
pub fn strings(params: &Params, key: &str) -> Result<Vec<String>, IpcError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| IpcError::bad_request(format!("{key} must be an array of strings"))),
        Some(_) => Err(IpcError::bad_request(format!(
            "{key} must be an array of strings"
        ))),
    }
}

/// `replyAddress`: `{channelId, threadTs?, teamId?, replyBroadcast?}`.
pub fn reply_address(params: &Params) -> Result<ReplyAddress, IpcError> {
    let Some(raw) = params.get("replyAddress").and_then(Value::as_object) else {
        return Err(IpcError::bad_request("replyAddress must be an object"));
    };
    Ok(ReplyAddress {
        channel_id: req_str(raw, "channelId")?,
        thread_ts: opt_str(raw, "threadTs"),
        team_id: opt_str(raw, "teamId"),
        reply_broadcast: (raw.get("replyBroadcast") == Some(&Value::Bool(true))).then_some(true),
    })
}

/// A string kept exactly as sent; absent or null is `None`.
pub fn opt_raw_text(params: &Params, key: &str) -> Result<Option<String>, IpcError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if !text.is_empty() => Ok(Some(text.clone())),
        Some(_) => Err(IpcError::bad_request(format!(
            "{key} must be a non-empty string"
        ))),
    }
}

/// An array of objects; absent or null is `None`.
pub fn opt_records(params: &Params, key: &str) -> Result<Option<Vec<Value>>, IpcError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) if items.iter().all(Value::is_object) => Ok(Some(items.clone())),
        Some(_) => Err(IpcError::bad_request(format!(
            "{key} must be an array of objects"
        ))),
    }
}

/// `customize`: username / iconUrl / iconEmoji, validated.
pub fn customize(params: &Params) -> Result<Customize, IpcError> {
    let options = Customize {
        username: opt_str(params, "username"),
        icon_url: opt_str(params, "iconUrl"),
        icon_emoji: opt_str(params, "iconEmoji"),
    };
    options
        .fields()
        .map_err(|e| IpcError::bad_request(e.redacted()))?;
    Ok(options)
}

/// `streamContent` of ipc.ts: exactly one of markdownText / chunks when `required`, at most
/// one otherwise, with the stream mode it implies.
pub fn stream_content(
    params: &Params,
    required: bool,
) -> Result<(StreamContent, Option<StreamMode>), IpcError> {
    let markdown_text = opt_raw_text(params, "markdownText")?;
    let chunks = opt_records(params, "chunks")?;
    match (markdown_text, chunks) {
        (Some(_), Some(_)) => Err(IpcError::bad_request(
            "send markdownText or chunks, never both",
        )),
        (Some(text), None) => Ok((
            StreamContent {
                markdown_text: Some(text),
                chunks: None,
            },
            Some(StreamMode::Markdown),
        )),
        (None, Some(chunks)) => Ok((
            StreamContent {
                markdown_text: None,
                chunks: Some(chunks),
            },
            Some(StreamMode::Chunks),
        )),
        (None, None) if required => {
            Err(IpcError::bad_request("markdownText or chunks is required"))
        }
        (None, None) => Ok((StreamContent::default(), None)),
    }
}
