//! A native fork on OpenCode 1.x: `POST /session/{id}/fork` on a server that lives as long as the call.
//!
//! What 1.19.6 does with a fork, as measured:
//! - `messageID` is the first message that is **left out**. The host names the last turn to keep, so this looks up the
//!   next user message.
//! - A `messageID` that the session does not have copies the whole session without an error. So nothing is asked for a
//!   message that is not in the history.
//! - The new session has no access rules, so it gets those of its source. GOAT writes them again with the next turn, but a
//!   terminal can be opened on it before that.
//! - The fork is in the folder of its source, whatever `x-opencode-directory` says.

use std::path::Path;
use std::time::Duration;

use goat2_engine_api::{EngineError, agent_memory_limit::MemoryLimit};
use serde_json::{Value, json};

use crate::factory::{
    ForkParams, before_fork, first_undone, new_session, nothing_forked, outcome_unknown,
};
use crate::runtime::http::{Http, HttpError, Request};

const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// OpenCode copies every message before it answers.
const FORK_TIMEOUT: Duration = Duration::from_secs(60);

/// The id of the new session. The server is closed before this returns.
pub(crate) async fn fork(params: ForkParams) -> Result<String, EngineError> {
    let open = super::server::open(
        params.cwd.clone(),
        params.launch.clone(),
        params.external.clone(),
        &[],
        MemoryLimit::None,
    );
    let opened = before_fork(params.ready_by, open).await?;
    let result = fork_on(&opened.http, &params).await;
    opened.server.close().await;
    result
}

async fn fork_on(http: &Http, params: &ForkParams) -> Result<String, EngineError> {
    let path = format!("/session/{}", segment(&params.source));
    let read = |path: String| before_fork(params.ready_by, http.call(Request::get(path)));
    let source = read(path.clone()).await?;
    let folder = source.get("directory").and_then(Value::as_str);
    if !is_same_folder(folder.unwrap_or_default(), &params.cwd).await {
        return Err(nothing_forked(
            "OpenCode 1.x keeps a fork in the folder of its source",
        ));
    }
    let first_left_out = match &params.last_message {
        Some(last) => first_after(&read(format!("{path}/message")).await?, last)?,
        None => first_undone(&source).map_err(nothing_forked)?,
    };
    let body = first_left_out.map_or_else(|| json!({}), |id| json!({ "messageID": id }));
    let request = Request::post(format!("{path}/fork")).json(body);
    let id = match http.call(request.timeout(FORK_TIMEOUT)).await {
        Ok(forked) => new_session(&forked, &params.source)?,
        Err(error) if is_refusal(&error) => return Err(nothing_forked(error)),
        Err(error) => return Err(outcome_unknown(error)),
    };
    let Some(rules) = source.get("permission").filter(|rules| !rules.is_null()) else {
        return Ok(id);
    };
    let mut access = json!({ "permission": rules });
    if let Some(metadata) = source.get("metadata").filter(|value| !value.is_null()) {
        access["metadata"] = metadata.clone();
    }
    let forked = format!("/session/{}", segment(&id));
    let update = Request::patch(forked.clone()).json(access);
    if http.call(update.timeout(CALL_TIMEOUT)).await.is_err() {
        // Nobody will use this one.
        let removed = http.call(Request::delete(forked).timeout(CALL_TIMEOUT));
        return Err(outcome_unknown(match removed.await {
            Ok(_) => "the fork did not take the access rules of its source, so it was removed",
            Err(_) => "the fork did not take the access rules of its source",
        }));
    }
    Ok(id)
}

/// One segment of a path in a URL.
fn segment(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

/// The user message that starts the exchange after the one with `last`. None when that is the newest one.
///
/// One that a person did not write counts as well, such as a steer or what OpenCode adds when it compacts.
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
    let (one, other) = (tokio::fs::canonicalize(one), tokio::fs::canonicalize(other));
    matches!(tokio::join!(one, other), (Ok(one), Ok(other)) if one == other)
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
