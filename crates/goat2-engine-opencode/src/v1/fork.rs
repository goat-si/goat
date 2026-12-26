//! A native fork on OpenCode 1.x: `POST /session/{id}/fork` on a server that lives as long as the call.
//!
//! What 1.19.6 does with a fork, as measured:
//! - `messageID` is the first message that is **left out**. The host names the last turn to keep, so this looks up the
//!   next user message.
//! - A `messageID` that the session does not have copies the whole session without an error. So nothing is asked for a
//!   message that is not in the history.
//! - The fork is in the folder of its source, whatever `x-opencode-directory` says.

use std::path::Path;
use std::time::Duration;

use goat2_engine_api::{EngineError, agent_memory_limit::MemoryLimit};
use serde_json::{Value, json};

use crate::factory::{ForkParams, new_session, nothing_forked, outcome_unknown};
use crate::runtime::http::{Http, HttpError, Request};

const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// OpenCode copies every message before it answers.
const FORK_TIMEOUT: Duration = Duration::from_secs(60);

/// The id of the new session. The server is closed before this returns.
pub(crate) async fn fork(params: ForkParams) -> Result<String, EngineError> {
    let opened = super::server::open(
        params.cwd.clone(),
        params.launch.clone(),
        params.external.clone(),
        &[],
        MemoryLimit::None,
    )
    .await
    .map_err(nothing_forked)?;
    let result = fork_on(&opened.http, &params).await;
    opened.server.close().await;
    result
}

async fn fork_on(http: &Http, params: &ForkParams) -> Result<String, EngineError> {
    let session = format!("/session/{}", segment(&params.source));
    let read = |path: String| http.call(Request::get(path).timeout(READ_TIMEOUT));
    let source = read(session.clone()).await.map_err(nothing_forked)?;
    let folder = source.get("directory").and_then(Value::as_str);
    if !is_same_folder(folder.unwrap_or_default(), &params.cwd).await {
        return Err(nothing_forked(
            "OpenCode 1.x keeps a fork in the folder of its source",
        ));
    }
    let mut body = json!({});
    if let Some(last) = &params.last_message {
        let history = read(format!("{session}/message"))
            .await
            .map_err(nothing_forked)?;
        if let Some(next) = first_after(&history, last)? {
            body["messageID"] = json!(next);
        }
    }
    let request = Request::post(format!("{session}/fork")).json(body);
    match http.call(request.timeout(FORK_TIMEOUT)).await {
        Ok(forked) => new_session(&forked, &params.source),
        Err(error) if is_refusal(&error) => Err(nothing_forked(error)),
        Err(error) => Err(outcome_unknown(error)),
    }
}

/// One segment of a path in a URL.
fn segment(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

/// The user message that starts the exchange after the one with `last`. None when that is the newest one.
fn first_after(history: &Value, last: &str) -> Result<Option<String>, EngineError> {
    let id = |message: &Value| {
        let id = message.pointer("/info/id").and_then(Value::as_str);
        id.map(str::to_owned)
    };
    let mut messages = history.as_array().into_iter().flatten();
    if !messages.any(|message| id(message).as_deref() == Some(last)) {
        return Err(nothing_forked("the source session has no such message"));
    }
    let next = messages
        .find(|message| message.pointer("/info/role").and_then(Value::as_str) == Some("user"));
    next.map(|message| id(message).ok_or_else(|| nothing_forked("a message has no id")))
        .transpose()
}

async fn is_same_folder(one: &str, other: &Path) -> bool {
    if Path::new(one) == other {
        return true;
    }
    let real =
        (tokio::fs::canonicalize(one).await).and_then(|one| Ok((one, other.canonicalize()?)));
    real.is_ok_and(|(one, other)| one == other)
}

/// The server did not take the request, or it was never sent.
fn is_refusal(error: &HttpError) -> bool {
    matches!(
        error,
        HttpError::Status {
            status: 400 | 401 | 403 | 404 | 405 | 501,
            ..
        } | HttpError::Connect
            | HttpError::InvalidUrl
            | HttpError::InsecureCredentials
    )
}
