//! A native fork on OpenCode 2.x: `POST /api/session/{id}/fork` on a server that lives as long as the call.
//!
//! As measured with 2.0.28 and 2.6.7, the boundary is `before`, the first message that is **left out**. A `messageID`, as 1.x
//! has it, is ignored and copies the whole session. The host names the last turn to keep, so this looks up the next user
//! message. The fork is in the folder of its source until it is moved.

use std::time::Duration;

use goat2_engine_api::EngineError;
use serde_json::Value;

use super::runtime::{self, Options};
use super::session::api::{Api, ApiError};
use crate::factory::{
    ForkParams, before_fork, first_undone, new_session, nothing_forked, outcome_unknown,
};

const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// OpenCode copies every message before it answers.
const FORK_TIMEOUT: Duration = Duration::from_secs(60);
const UNREADABLE: &str = "the source session could not be read";
const PAGE: u32 = 50;
/// The most pages of a history that are looked through.
const MOST_PAGES: usize = 1000;

/// The id of the new session. The server is closed before this returns.
pub(crate) async fn fork(params: ForkParams) -> Result<String, EngineError> {
    let options = Options {
        cwd: params.cwd.clone(),
        launch: params.launch.clone(),
        external: params.external.clone(),
        skill_dirs: Vec::new(),
        session: false,
    };
    let connect = runtime::connect(options, runtime::classify);
    let mut runtime = before_fork(params.ready_by, connect).await?;
    let result = fork_on(&Api::new(runtime.http.clone()), &params).await;
    runtime.close().await;
    result
}

async fn fork_on(api: &Api, params: &ForkParams) -> Result<String, EngineError> {
    let source = async { (api.session_get(&params.source).await).map_err(|_| UNREADABLE) };
    let source = before_fork(params.ready_by, source).await?;
    let first_left_out = match &params.last_message {
        Some(last) => before_fork(params.ready_by, first_after(api, &params.source, last)).await?,
        None => first_undone(&source).map_err(nothing_forked)?,
    };
    let forked = within(
        FORK_TIMEOUT,
        api.session_fork(&params.source, first_left_out.as_deref()),
    )
    .await;
    let forked = forked.map_err(|error| match error {
        ApiError::Declared { .. }
        | ApiError::Unexpected {
            status: 403 | 405 | 501,
        } => nothing_forked("OpenCode refused to fork the session"),
        _ => outcome_unknown("OpenCode did not confirm the fork"),
    })?;
    let id = new_session(&forked, &params.source)?;
    let folder = source
        .pointer("/location/directory")
        .and_then(Value::as_str);
    let cwd = params.cwd.to_string_lossy();
    if folder != Some(&*cwd) {
        let moved = within(CALL_TIMEOUT, api.session_move(&id, &cwd)).await;
        if moved.is_err() {
            // Nobody will use this one.
            let removed = within(CALL_TIMEOUT, api.session_remove(&id)).await;
            return Err(outcome_unknown(match removed {
                Ok(()) => "OpenCode could not move the fork to its folder, so it was removed",
                Err(_) => "OpenCode could not move the fork to its folder",
            }));
        }
    }
    Ok(id)
}

async fn within<T>(
    limit: Duration,
    call: impl Future<Output = Result<T, ApiError>>,
) -> Result<T, ApiError> {
    (tokio::time::timeout(limit, call).await).unwrap_or(Err(ApiError::Cancelled))
}

/// The user message that starts the exchange after the one with `last`. None when that is the newest one. An error is why
/// that cannot be said.
///
/// One that a person did not write counts as well, such as a steer.
async fn first_after(api: &Api, source: &str, last: &str) -> Result<Option<String>, &'static str> {
    let mut next = None;
    let mut cursor: Option<String> = None;
    for _ in 0..MOST_PAGES {
        let page = api.message_list(source, PAGE, cursor.as_deref()).await;
        let page = page.map_err(|_| UNREADABLE)?;
        // Newest first.
        for message in page
            .get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let id = message.get("id").and_then(Value::as_str);
            if id == Some(last) {
                return Ok(next);
            }
            if message.get("type").and_then(Value::as_str) == Some("user") {
                next = Some(id.ok_or(UNREADABLE)?.to_owned());
            }
        }
        let older = page.pointer("/cursor/next").and_then(Value::as_str);
        match older.filter(|older| !older.is_empty() && cursor.as_deref() != Some(older)) {
            Some(older) => cursor = Some(older.to_owned()),
            None => break,
        }
    }
    Err("the source session has no such message")
}
