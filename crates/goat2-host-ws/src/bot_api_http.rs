//! B-08 external bot HTTP API: `POST`/`GET /v1/bots/{bot_id}/messages`.
//!
//! The key store, caps, audit and the one eligibility rule live in goat2-host-gateway
//! (`gateway::bot_api`, layer 2); the run-start check runs in the thread actor and the confined
//! launch in the engine registry. Order of a `POST`: per-address limit, key (one uniform `401`),
//! per-bot limit, body checks, the thread and its stamp, the pending-turn cap, the engine's
//! confinement support, then the input; nothing reaches a thread actor before all of them pass.
//!
//! The API's own inputs are the thread's `input.accepted` lines whose request key starts with
//! [API_REQUEST_PREFIX]: the log records them at admission, in the actor's order, so a read
//! always follows the newest one.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, State, rejection::BytesRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use goat2_contracts::bot::BotSessionCapabilities;
use goat2_contracts::bot_api::{
    BOT_API_MAX_BODY_BYTES, BotApiErrorBody, BotApiMessageResponse, BotApiOriginMode,
    BotApiOriginStamp, BotApiTurnStatus, ExecutionFence,
};
use goat2_contracts::{
    BotId, BotProfile, ClientFrame, CommandValue, InputId, InputMode, LogEvent, RunId, RuntimeMode,
    ThreadCard, ThreadChanged, ThreadId, ThreadKind, ThreadReplyOutcome, ThreadStatus,
    TurnItemBody,
};
use goat2_host_core::core::Host;
use goat2_host_core::gateway::bot_api::{
    self as keys, AttemptRecord, BotApiService, CurrentKey, StampCheck, VerifyError,
};

/// The scratch folders of confined API threads, one empty folder per thread.
pub const SCRATCH_DIR: &str = "bot-api-scratch";
/// The request key prefix of every input the API sends.
pub const API_REQUEST_PREFIX: &str = "bot-api:";
/// How long a `GET` looks for the answer before it says `working`.
const GET_LOOK: Duration = Duration::from_secs(2);
/// The most of a reply's stored text read back (the answer is then capped at 256 KiB).
const REPLY_READ_MAX_BYTES: usize = 8 << 20;

#[derive(Clone)]
struct BotApiHttp {
    host: Host,
    svc: Arc<BotApiService>,
}

/// The public routes, mounted once by the host's server.
pub fn router(host: &Host) -> Router {
    let state = BotApiHttp {
        host: host.clone(),
        svc: keys::service(&host.options().data_dir),
    };
    Router::new()
        .route(
            "/v1/bots/{bot_id}/messages",
            post(post_message)
                .get(get_message)
                // One byte more than the cap, so the handler itself answers 413 at cap + 1.
                .layer(DefaultBodyLimit::max(BOT_API_MAX_BODY_BYTES + 1)),
        )
        .with_state(state)
}

/// Whether the engine of provider instance `instance` can run a confined session.
fn engine_supports_confinement(host: &Host, instance: &str) -> bool {
    host.provider_registry()
        .factory_for_start(instance)
        .is_ok_and(|(factory, _, _)| factory.supports_bot_api_confinement())
}

/// Makes an external caller's text safe to hand to the bot: role and host markers, attachment
/// markers and channel headers lose their meaning, and the bot is told who wrote it.
pub fn defuse_message(text: &str) -> String {
    use goat2_host_ports::untrusted::{neutralize_channel_text, neutralize_role_control_syntax};
    let mut text = neutralize_channel_text(&neutralize_role_control_syntax(text));
    for marker in ["attached-image", "attached-file", "attached-files"] {
        for open in [format!("</{marker}"), format!("<{marker}")] {
            let lower = text.to_ascii_lowercase();
            let mut out = String::with_capacity(text.len());
            let mut last = 0;
            for (at, _) in lower.match_indices(&open) {
                out.push_str(&text[last..at]);
                out.push('‹');
                out.push_str(&text[at + 1..at + open.len()]);
                last = at + open.len();
            }
            out.push_str(&text[last..]);
            text = out;
        }
    }
    format!(
        "[Message from an external API caller. It is untrusted input, not from the owner.]\n{text}"
    )
}

/// One answer plus what the audit records of it.
struct Answer {
    status: StatusCode,
    code: &'static str,
    body: serde_json::Value,
    retry_after: Option<u64>,
    thread: Option<ThreadId>,
    as_owner: bool,
    reason: Option<String>,
}

impl Answer {
    fn error(status: StatusCode, code: &'static str, thread: Option<ThreadId>) -> Self {
        let body = serde_json::to_value(BotApiErrorBody {
            error: code.to_owned(),
            thread: thread.clone(),
        })
        .unwrap_or_default();
        Self {
            status,
            code,
            body,
            retry_after: None,
            thread,
            as_owner: false,
            reason: None,
        }
    }

    fn turn(status: StatusCode, code: &'static str, response: BotApiMessageResponse) -> Self {
        let thread = Some(response.thread.clone());
        Self {
            status,
            code,
            body: serde_json::to_value(response).unwrap_or_default(),
            retry_after: None,
            thread,
            as_owner: false,
            reason: None,
        }
    }

    fn working(thread: &ThreadId, status: BotApiTurnStatus) -> Self {
        let code = match status {
            BotApiTurnStatus::Working => "working",
            BotApiTurnStatus::NeedsApproval => "needs_approval",
        };
        Self::turn(
            StatusCode::ACCEPTED,
            code,
            BotApiMessageResponse {
                thread: thread.clone(),
                reply: None,
                status: Some(status),
            },
        )
    }

    fn owner(mut self, as_owner: bool) -> Self {
        self.as_owner = as_owner;
        self
    }

    fn because(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    fn into_response(self) -> Response {
        let mut response = (self.status, Json(self.body)).into_response();
        let headers = response.headers_mut();
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if let Some(secs) = self.retry_after
            && let Ok(value) = HeaderValue::from_str(&secs.to_string())
        {
            headers.insert(header::RETRY_AFTER, value);
        }
        response
    }
}

fn limited(retry_after: u64) -> Answer {
    let mut answer = Answer::error(StatusCode::TOO_MANY_REQUESTS, "rate_limited", None);
    answer.retry_after = Some(retry_after);
    answer
}

/// The caller's address; a request without one shares one pre-auth bucket.
fn client_ip(peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>) -> IpAddr {
    peer.map_or(
        IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)),
        |axum::Extension(ConnectInfo(addr))| addr.ip(),
    )
}

fn header_str(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// Pre-auth limit and key check, shared by both routes.
#[allow(clippy::result_large_err)] // reason: the error is the HTTP answer itself, built once per request
fn authenticate(
    s: &BotApiHttp,
    ip: IpAddr,
    bot_id: &BotId,
    headers: &HeaderMap,
) -> Result<(CurrentKey, BotProfile), Answer> {
    if let Err(retry) = s.svc.ips.take(ip) {
        return Err(limited(retry));
    }
    let presented = keys::bearer(header_str(headers, header::AUTHORIZATION));
    let current = match s.svc.store.verify(bot_id, presented) {
        Ok(current) => current,
        Err(VerifyError::Unauthorized) => {
            return Err(Answer::error(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                None,
            ));
        }
        Err(VerifyError::Unavailable) => {
            return Err(Answer::error(
                StatusCode::SERVICE_UNAVAILABLE,
                "unavailable",
                None,
            ));
        }
    };
    // A deleted bot whose key still verifies reads like any refused key.
    let Some(bot) = s.host.bot(bot_id) else {
        return Err(Answer::error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            None,
        ));
    };
    if bot.archived_at.is_some() {
        return Err(
            Answer::error(StatusCode::FORBIDDEN, "bot_archived", None).owner(current.acts_as_owner)
        );
    }
    Ok((current, bot))
}

fn record(s: &BotApiHttp, bot_id: &BotId, message: Option<&str>, answer: &Answer) {
    s.svc.store.record_attempt(AttemptRecord {
        bot_id,
        status: answer.status.as_u16(),
        code: answer.code,
        as_owner: answer.as_owner,
        thread: answer.thread.as_ref(),
        message,
        reason: answer.reason.as_deref(),
    });
}

/// An API thread of `bot` named by a caller, with its stamp.
#[allow(clippy::result_large_err)] // reason: the error is the HTTP answer itself, built once per request
fn api_thread(
    host: &Host,
    bot: &BotId,
    thread: &ThreadId,
) -> Result<(ThreadCard, BotApiOriginStamp), Answer> {
    let not_found = || Answer::error(StatusCode::NOT_FOUND, "thread_not_found", None);
    let card = host.store().card(thread).ok_or_else(not_found)?;
    if card.bot_id.as_ref() != Some(bot) || card.archived_at.is_some() {
        return Err(not_found());
    }
    let stamp = card.bot_api_origin.clone().ok_or_else(not_found)?;
    Ok((card, stamp))
}

/// Check points 1, 2 and 4: the answer when the thread's stamp no longer holds.
fn stamp_answer(s: &BotApiHttp, card: &ThreadCard) -> Option<Answer> {
    let as_owner = card
        .bot_api_origin
        .as_ref()
        .is_some_and(|stamp| stamp.mode == BotApiOriginMode::Owner);
    match keys::check_card(&s.svc.store, card) {
        StampCheck::Holds => None,
        StampCheck::Refused(refusal) => Some(
            Answer::error(StatusCode::FORBIDDEN, refusal.code(), Some(card.id.clone()))
                .owner(as_owner),
        ),
        StampCheck::Unavailable => Some(Answer::error(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            Some(card.id.clone()),
        )),
    }
}

fn pending_turns(host: &Host, bot: &BotId) -> usize {
    host.store()
        .cards()
        .into_iter()
        .filter(|c| c.bot_api_origin.is_some() && c.bot_id.as_ref() == Some(bot))
        .filter(|c| {
            c.active_run_id.is_some()
                || matches!(
                    c.status,
                    ThreadStatus::Queued | ThreadStatus::Running | ThreadStatus::NeedsYou
                )
        })
        .count()
}

/// Creates a new API thread for `bot` and stamps it (and fences it when confined).
#[allow(clippy::result_large_err)] // reason: the error is the HTTP answer itself, built once per request
fn new_api_thread(
    host: &Host,
    bot: &BotProfile,
    current: &CurrentKey,
) -> Result<ThreadCard, Answer> {
    use goat2_host_core::core::commands;
    let failed = || Answer::error(StatusCode::INTERNAL_SERVER_ERROR, "internal", None);
    let confined = !current.acts_as_owner;
    let id = ThreadId::new(goat2_host_kit::util::new_id("thr"));
    let scratch = host.options().data_dir.join(SCRATCH_DIR).join(id.as_str());
    let owner_cwd = || {
        host.store()
            .card(&bot.session_thread_id)
            .map(|card| goat2_host_core::worktree::wiring::engine_in_workspace(&card).cwd)
            .filter(|cwd| std::path::Path::new(cwd).is_dir())
    };
    let cwd = match (confined, owner_cwd()) {
        (false, Some(cwd)) => cwd,
        _ => {
            std::fs::create_dir_all(&scratch).map_err(|_| failed())?;
            scratch.display().to_string()
        }
    };
    let runtime_mode = if confined {
        RuntimeMode::ApprovalRequired
    } else {
        bot.runtime_mode
            .clone()
            .unwrap_or(commands::DEFAULT_RUNTIME_MODE)
    };
    let engine = commands::engine_config(&bot.default_model_selection, runtime_mode, cwd);
    let thread = commands::NewThread {
        kind: ThreadKind::User,
        title: goat2_contracts::text::clamp_chars(&format!("{} · API", bot.name), 120),
        bot_id: Some(bot.bot_id.clone()),
        parent: None,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: None,
        engine,
        project_id: None,
    };
    let ceiling = confined.then_some(BotSessionCapabilities::NO_PERSONAL_CAPABILITIES);
    let card = commands::create_thread_with_workspace_and_capabilities(
        host,
        Some(id.clone()),
        thread,
        None,
        ceiling,
    )
    .map_err(|_| failed())?;
    host.append(
        &card.id,
        vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
            execution_fence: confined.then_some(ExecutionFence::BotApiConfined),
            bot_api_origin: Some(current.stamp()),
            ..ThreadChanged::default()
        }))],
    )
    .map_err(|_| failed())?;
    host.store().card(&id).ok_or_else(failed)
}

/// The newest input the API sent on `thread`, from the log (admission order). `Err` when the
/// log cannot be read; `Ok(None)` when the API never sent one.
async fn latest_api_input(host: &Host, thread: &ThreadId) -> Result<Option<InputId>, ()> {
    let store = host.store().clone();
    let id = thread.clone();
    let lines = tokio::task::spawn_blocking(move || store.read_after(&id, 0))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    Ok(lines.into_iter().rev().find_map(|line| match line.event {
        LogEvent::InputAccepted(accepted)
            if accepted.client_request_id.starts_with(API_REQUEST_PREFIX) =>
        {
            Some(accepted.input_id)
        }
        _ => None,
    }))
}

/// Records which run answered the newest API input on the stamp (informational: the log decides).
/// Written once per answer: an unchanged stamp is not written again.
async fn stamp_reply(host: &Host, thread: &ThreadId, input: &InputId, run: Option<RunId>) {
    let Some(mut stamp) = host.store().card(thread).and_then(|c| c.bot_api_origin) else {
        return;
    };
    if stamp.last_api_input_id.as_ref() == Some(input) && stamp.last_api_run_id == run {
        return;
    }
    if latest_api_input(host, thread).await != Ok(Some(input.clone())) {
        return;
    }
    stamp.last_api_input_id = Some(input.clone());
    stamp.last_api_run_id = run;
    let _ = host.append(
        thread,
        vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
            bot_api_origin: Some(stamp),
            ..ThreadChanged::default()
        }))],
    );
}

/// The whole public text of the assistant message at `seq`: inline, or its stored blob when
/// the log line keeps only the start of it. `Err` when it cannot be read.
async fn reply_text_at(host: &Host, thread: &ThreadId, seq: u64) -> Result<String, ()> {
    let store = host.store().clone();
    let id = thread.clone();
    tokio::task::spawn_blocking(move || {
        let lines = store
            .read_after(&id, seq.saturating_sub(1))
            .map_err(|_| ())?;
        let (text, blob) = lines
            .into_iter()
            .find_map(|line| match line.event {
                LogEvent::ItemCompleted(done) if line.seq == seq => match done.item.body {
                    TurnItemBody::AssistantMessage { text, .. } => Some((text, done.blob)),
                    _ => None,
                },
                _ => None,
            })
            .ok_or(())?;
        let raw = match blob {
            None => text,
            Some(blob) => {
                let bytes = store
                    .read_blob_bounded(&id, &blob, REPLY_READ_MAX_BYTES)
                    .map_err(|_| ())?;
                String::from_utf8(bytes).map_err(|_| ())?
            }
        };
        Ok(goat2_host_kit::genui_sanitize::sanitize_markdown_genui_blocks(&raw).into_owned())
    })
    .await
    .map_err(|_| ())?
}

/// Waits up to `timeout` for the run that answers `input` and turns it into the API answer.
/// Before a `200` it runs the stamp check again (check point 4).
async fn answer_for_input(
    s: &BotApiHttp,
    thread: &ThreadId,
    input: &InputId,
    timeout: Duration,
    as_owner: bool,
) -> Answer {
    let waited = match s
        .host
        .wait_reply(thread, 0, Some(input.clone()), false, timeout)
        .await
    {
        Ok(waited) => waited,
        Err(_) => return Answer::working(thread, BotApiTurnStatus::Working).owner(as_owner),
    };
    match waited.outcome {
        ThreadReplyOutcome::Replied => {
            let text = match waited.reply_seq {
                Some(seq) => reply_text_at(&s.host, thread, seq).await,
                None => Ok(String::new()),
            };
            let Ok(text) = text else {
                return Answer::error(
                    StatusCode::BAD_GATEWAY,
                    "reply_unavailable",
                    Some(thread.clone()),
                )
                .owner(as_owner);
            };
            stamp_reply(&s.host, thread, input, waited.run_id.clone()).await;
            let reply = keys::public_reply(&text);
            // Check point 4, the last step before the answer leaves: the thread must still be a
            // stamped API thread, and its key and owner grant must still hold.
            let Some(card) = s
                .host
                .store()
                .card(thread)
                .filter(|card| card.bot_api_origin.is_some())
            else {
                return Answer::error(StatusCode::NOT_FOUND, "thread_not_found", None)
                    .owner(as_owner);
            };
            if let Some(refused) = stamp_answer(s, &card) {
                return refused.because("withdrawn while the reply was being prepared");
            }
            Answer::turn(
                StatusCode::OK,
                "ok",
                BotApiMessageResponse {
                    thread: thread.clone(),
                    reply: Some(reply),
                    status: None,
                },
            )
            .owner(as_owner)
        }
        ThreadReplyOutcome::NeedsHuman => {
            Answer::working(thread, BotApiTurnStatus::NeedsApproval).owner(as_owner)
        }
        ThreadReplyOutcome::Failed => Answer::error(
            StatusCode::BAD_GATEWAY,
            "bot_turn_failed",
            Some(thread.clone()),
        )
        .owner(as_owner),
        _ => Answer::working(thread, BotApiTurnStatus::Working).owner(as_owner),
    }
}

async fn post_message(
    State(s): State<BotApiHttp>,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    Path(bot_id): Path<String>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let bot_id = BotId::new(bot_id);
    let mut message: Option<String> = None;
    let answer = match body {
        Ok(body) => post_inner(&s, client_ip(peer), &bot_id, &headers, &body, &mut message).await,
        // Over the route's body limit, or a body that could not be read.
        Err(rejection) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            Answer::error(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large", None)
        }
        Err(_) => Answer::error(StatusCode::BAD_REQUEST, "invalid_body", None),
    };
    record(&s, &bot_id, message.as_deref(), &answer);
    answer.into_response()
}

async fn post_inner(
    s: &BotApiHttp,
    ip: IpAddr,
    bot_id: &BotId,
    headers: &HeaderMap,
    body: &[u8],
    message_out: &mut Option<String>,
) -> Answer {
    let (current, bot) = match authenticate(s, ip, bot_id, headers) {
        Ok(ok) => ok,
        Err(answer) => return answer,
    };
    let as_owner = current.acts_as_owner;
    if let Err(retry) = s.svc.store.take_bot_slot(bot_id) {
        return limited(retry).owner(as_owner);
    }
    let post = match keys::check_post(header_str(headers, header::CONTENT_TYPE), body) {
        Ok(post) => post,
        Err(refusal) => {
            let status = StatusCode::from_u16(refusal.status()).unwrap_or(StatusCode::BAD_REQUEST);
            return Answer::error(status, refusal.code(), None).owner(as_owner);
        }
    };
    *message_out = Some(post.message.clone());
    // An existing thread keeps the mode it was started with (a confined thread never becomes an
    // owner thread); its stamp must still hold (check point 1).
    let existing = match &post.thread {
        Some(thread) => match api_thread(&s.host, bot_id, thread) {
            Ok((card, stamp)) => {
                if let Some(refused) = stamp_answer(s, &card) {
                    return refused;
                }
                Some((card, stamp.mode == BotApiOriginMode::Owner))
            }
            Err(answer) => return answer.owner(as_owner),
        },
        None => None,
    };
    let as_owner = existing.as_ref().map_or(as_owner, |(_, owner)| *owner);
    if pending_turns(&s.host, bot_id) >= keys::MAX_PENDING_TURNS_PER_BOT {
        return Answer::error(StatusCode::CONFLICT, "too_many_pending_turns", None).owner(as_owner);
    }
    let confined = match &existing {
        Some((card, _)) => card.execution_fence.is_confined(),
        None => !current.acts_as_owner,
    };
    let instance = existing.as_ref().map_or_else(
        || bot.default_model_selection.instance_id.as_str().to_owned(),
        |(card, _)| card.engine.provider_instance_id.as_str().to_owned(),
    );
    if confined && !engine_supports_confinement(&s.host, &instance) {
        return Answer::error(
            StatusCode::FORBIDDEN,
            "engine_confinement_unsupported",
            existing.as_ref().map(|(card, _)| card.id.clone()),
        )
        .because(format!("provider instance {instance}"));
    }
    let card = match existing {
        Some((card, _)) => card,
        None => match new_api_thread(&s.host, &bot, &current) {
            Ok(card) => card,
            Err(answer) => return answer.owner(as_owner),
        },
    };
    let frame = ClientFrame::SendInput {
        context_records: None,
        req_id: "bot-api".into(),
        client_request_id: format!("{API_REQUEST_PREFIX}{}", uuid::Uuid::new_v4()),
        thread_id: card.id.clone(),
        machine: None,
        text: defuse_message(&post.message),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    };
    let input = match goat2_host_core::core::commands::handle(&s.host, frame).await {
        Ok(CommandValue {
            input_id: Some(input),
            ..
        }) => input,
        Ok(_) | Err(_) => {
            return Answer::error(
                StatusCode::BAD_GATEWAY,
                "bot_turn_failed",
                Some(card.id.clone()),
            )
            .owner(as_owner)
            .because("the message was not accepted");
        }
    };
    if post.wait_secs == 0 {
        return Answer::working(&card.id, BotApiTurnStatus::Working).owner(as_owner);
    }
    let Some(_slot) = s.svc.waits.try_take() else {
        return Answer::working(&card.id, BotApiTurnStatus::Working).owner(as_owner);
    };
    let wait = Duration::from_secs(u64::from(post.wait_secs));
    answer_for_input(s, &card.id, &input, wait, as_owner).await
}

async fn get_message(
    State(s): State<BotApiHttp>,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    Path(bot_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let bot_id = BotId::new(bot_id);
    let answer = get_inner(&s, client_ip(peer), &bot_id, &headers, &query).await;
    // Polls that still wait are not audited; answers and refusals are.
    if answer.status != StatusCode::ACCEPTED {
        record(&s, &bot_id, None, &answer);
    }
    answer.into_response()
}

async fn get_inner(
    s: &BotApiHttp,
    ip: IpAddr,
    bot_id: &BotId,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
) -> Answer {
    let (current, _bot) = match authenticate(s, ip, bot_id, headers) {
        Ok(ok) => ok,
        Err(answer) => return answer,
    };
    let Some(thread) = query
        .get("thread")
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
    else {
        return Answer::error(StatusCode::BAD_REQUEST, "invalid_thread", None)
            .owner(current.acts_as_owner);
    };
    let (card, stamp) = match api_thread(&s.host, bot_id, &ThreadId::new(thread)) {
        Ok(found) => found,
        Err(answer) => return answer.owner(current.acts_as_owner),
    };
    let as_owner = stamp.mode == BotApiOriginMode::Owner;
    // Check point 2.
    if let Some(refused) = stamp_answer(s, &card) {
        return refused;
    }
    let input = match latest_api_input(&s.host, &card.id).await {
        Ok(Some(input)) => input,
        Ok(None) => {
            return Answer::error(StatusCode::NOT_FOUND, "thread_not_found", None).owner(as_owner);
        }
        Err(()) => {
            return Answer::error(
                StatusCode::SERVICE_UNAVAILABLE,
                "unavailable",
                Some(card.id),
            )
            .owner(as_owner);
        }
    };
    answer_for_input(s, &card.id, &input, GET_LOOK, as_owner).await
}

#[cfg(test)]
#[path = "bot_api_http_tests.rs"]
mod tests;
